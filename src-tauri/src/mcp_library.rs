//! 工单 #24「MCP 资源库与导入」核心逻辑：扫描合并、分类（密钥/本机路径/可分享）、
//! 资源库存储（一服务一文件）、本机专属数据与机密存储写入。
//!
//! 密钥真实值只进 `SecretStore`（隔离模式 = 隔离根 secrets/secrets.json）；
//! 本机路径真实值只进 `<数据目录>/library-mcp-local.json`（资源库目录之外）；
//! 资源库文件内只有 `<secret:...>` 与 `<local:...>` 占位符。

use crate::{
    error::{AppError, AppResult},
    models::{AgentType, McpServerConfig, McpTransport},
    service::AppService,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
};

pub const UNINITIALIZED_HINT: &str =
    "新版资源库尚未初始化：请先运行 migration-preview，再用 migration-confirm 完成迁移";

// ── 分类规则 ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Plain,
    Secret,
    Local,
}

const SECRET_KEYWORDS: &[&str] = &[
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "PASS",
    "KEY",
    "AUTH",
    "CREDENTIAL",
    "COOKIE",
    "SESSION",
    "BEARER",
    "PRIVATE",
    "SIGNATURE",
    "CERT",
    "DSN",
    "CONNECTION",
];

const KNOWN_PLAIN_ENV: &[&str] = &[
    "NODE_ENV",
    "LOG_LEVEL",
    "DEBUG",
    "VERBOSE",
    "PORT",
    "HOST",
    "HOSTNAME",
    "TZ",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "REGION",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
    "ENV",
    "ENVIRONMENT",
    "MODE",
    "TIMEOUT",
    "NO_COLOR",
    "FORCE_COLOR",
    "CI",
    "PYTHONUNBUFFERED",
    "PYTHONIOENCODING",
];

const KNOWN_PLAIN_ENV_SUFFIXES: &[&str] = &[
    "_LEVEL",
    "_PORT",
    "_HOST",
    "_REGION",
    "_MODE",
    "_TIMEOUT",
    "_DEBUG",
    "_VERBOSE",
    "_ENABLED",
    "_DISABLED",
    "_URL",
    "_ENDPOINT",
];

const KNOWN_PLAIN_HEADERS: &[&str] = &[
    "accept",
    "accept-language",
    "content-type",
    "user-agent",
    "mcp-protocol-version",
];

fn name_hits_secret_keyword(name_upper: &str) -> bool {
    SECRET_KEYWORDS.iter().any(|kw| name_upper.contains(kw))
}

/// 值整体是否环境变量引用：`${NAME}`、`$NAME`、`${env:NAME}`、`{env:NAME}`、`%NAME%`。
fn is_env_reference(value: &str) -> bool {
    fn valid_name(s: &str) -> bool {
        !s.is_empty()
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && s.chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    }
    fn strip_env_prefix(inner: &str) -> &str {
        inner.strip_prefix("env:").unwrap_or(inner)
    }
    if let Some(inner) = value.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        return valid_name(strip_env_prefix(inner));
    }
    if let Some(inner) = value
        .strip_prefix("{env:")
        .and_then(|s| s.strip_suffix('}'))
    {
        return valid_name(inner);
    }
    if let Some(inner) = value.strip_prefix('$') {
        if !inner.is_empty() && !inner.contains(['/', '\\', '{', ' ']) && valid_name(inner) {
            return true;
        }
    }
    if let Some(inner) = value.strip_prefix('%').and_then(|s| s.strip_suffix('%')) {
        return valid_name(inner);
    }
    false
}

fn is_url_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || b"+-.".contains(&bytes[i])) {
        i += 1;
    }
    value[i..].starts_with("://")
}

fn url_has_userinfo(value: &str) -> bool {
    if !is_url_like(value) {
        return false;
    }
    let Some(pos) = value.find("://") else {
        return false;
    };
    let rest = &value[pos + 3..];
    let authority = rest.split('/').next().unwrap_or("");
    authority.contains('@')
}

fn url_has_query(value: &str) -> bool {
    is_url_like(value) && value.contains('?')
}

/// 「像本机路径」判定，见 DESIGN.md 分类规则。
pub fn looks_like_local_path(value: &str) -> bool {
    if value.starts_with("file://") {
        return true;
    }
    if value.starts_with("\\\\") {
        return true;
    }
    if value.starts_with('/') && !value.starts_with("//") {
        return true;
    }
    if value == "~" || value.starts_with("~/") || value.starts_with("~\\") {
        return true;
    }
    if value.starts_with("./")
        || value.starts_with("../")
        || value.starts_with(".\\")
        || value.starts_with("..\\")
    {
        return true;
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    // `$NAME/`、`$NAME\`、`${NAME}/`、`${NAME}\`、`%NAME%\`、`%NAME%/`
    if let Some(rest) = value.strip_prefix("${") {
        if let Some(end) = rest.find('}') {
            let after = &rest[end + 1..];
            if after.starts_with('/') || after.starts_with('\\') {
                return true;
            }
        }
    } else if let Some(rest) = value.strip_prefix('$') {
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if name_len > 0 {
            let after = &rest[name_len..];
            if after.starts_with('/') || after.starts_with('\\') {
                return true;
            }
        }
    } else if let Some(rest) = value.strip_prefix('%') {
        if let Some(end) = rest.find('%') {
            if end > 0 {
                let after = &rest[end + 1..];
                if after.starts_with('/') || after.starts_with('\\') {
                    return true;
                }
            }
        }
    }
    false
}

fn is_bool_word(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off"
    )
}

fn is_decimal_number(value: &str) -> bool {
    // 纯十进制数字：^-?[0-9]+(\.[0-9]+)?$
    let body = value.strip_prefix('-').unwrap_or(value);
    if body.is_empty() {
        return false;
    }
    let mut parts = body.split('.');
    let int_part = parts.next().unwrap();
    let valid = !int_part.is_empty()
        && int_part.chars().all(|c| c.is_ascii_digit())
        && match (parts.next(), parts.next()) {
            (None, None) => true,
            (Some(frac), None) => !frac.is_empty() && frac.chars().all(|c| c.is_ascii_digit()),
            _ => false,
        };
    valid
}

fn is_log_level_word(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "trace" | "debug" | "info" | "warn" | "warning" | "error" | "fatal" | "silent"
    )
}

/// env / headers 单键值分类：按 DESIGN.md 顺序第一条命中即定。
pub fn classify_env_or_header(name: &str, value: &str, is_header: bool) -> Class {
    // 1. 空字符串 → plain
    if value.is_empty() {
        return Class::Plain;
    }
    // 2. 整体为环境变量引用 → plain
    if is_env_reference(value) {
        return Class::Plain;
    }
    // 3. 名称命中密钥关键词 → secret
    if name_hits_secret_keyword(&name.to_uppercase()) {
        return Class::Secret;
    }
    // 4. 带 userinfo 或查询串的 URL → secret
    if url_has_userinfo(value) || url_has_query(value) {
        return Class::Secret;
    }
    // 5. 像本机路径 → localPath
    if looks_like_local_path(value) {
        return Class::Local;
    }
    // 6. 已知非敏感名称 → plain
    if is_header {
        if KNOWN_PLAIN_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            return Class::Plain;
        }
    } else {
        let upper = name.to_uppercase();
        if KNOWN_PLAIN_ENV.contains(&upper.as_str())
            || KNOWN_PLAIN_ENV_SUFFIXES.iter().any(|s| upper.ends_with(s))
        {
            return Class::Plain;
        }
    }
    // 7. 布尔 / 数字 / 日志级别词 / 干净 http(s) URL → plain
    if is_bool_word(value) || is_decimal_number(value) || is_log_level_word(value) {
        return Class::Plain;
    }
    if (value.starts_with("http://") || value.starts_with("https://"))
        && !url_has_userinfo(value)
        && !url_has_query(value)
    {
        return Class::Plain;
    }
    // 8. 无法判断一律按密钥（AC7）
    Class::Secret
}

fn option_name_hit_secret(option: &str) -> bool {
    let stripped = option.trim_start_matches('-');
    !stripped.is_empty() && name_hits_secret_keyword(&stripped.to_uppercase())
}

/// command 分类：像本机路径 → localPath，否则 plain。
pub fn classify_command(command: &str) -> Class {
    if looks_like_local_path(command) {
        Class::Local
    } else {
        Class::Plain
    }
}

/// url 分类：带 userinfo 或查询串 → secret；file:// → localPath；否则 plain。
pub fn classify_url(url: &str) -> Class {
    if url_has_userinfo(url) || url_has_query(url) {
        Class::Secret
    } else if url.starts_with("file://") {
        Class::Local
    } else {
        Class::Plain
    }
}

/// args 逐个分类（下标从 0；不套用「默认按密钥」）。
pub fn classify_args(args: &[String]) -> Vec<Class> {
    let mut out = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        // 参数为 -x=值 / --x=值 且选项名命中密钥名 → secret
        if arg.starts_with('-') {
            if let Some(eq) = arg.find('=') {
                let option = &arg[..eq];
                if option_name_hit_secret(option) {
                    out.push(Class::Secret);
                    continue;
                }
                // --x=值 的值部分像本机路径 → localPath（整个参数）
                if looks_like_local_path(&arg[eq + 1..]) {
                    out.push(Class::Local);
                    continue;
                }
                out.push(Class::Plain);
                continue;
            }
        }
        // 前一个参数是不含 = 的选项且选项名命中密钥名 → secret
        if i > 0 {
            let prev = &args[i - 1];
            if prev.starts_with('-') && !prev.contains('=') && option_name_hit_secret(prev) {
                out.push(Class::Secret);
                continue;
            }
        }
        // 参数本身像本机路径 → localPath
        if looks_like_local_path(arg) {
            out.push(Class::Local);
            continue;
        }
        out.push(Class::Plain);
    }
    out
}

// ── 可分享表示的准备 ──────────────────────────────────────────────────

/// 分类完成后的服务：渲染值（占位符或原文）+ 各类真实值表。
#[derive(Debug, Clone)]
pub struct PreparedServer {
    pub name: String,
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub secrets: Vec<String>,
    pub local_paths: Vec<String>,
    /// (字段路径, 真实值)
    pub secret_values: BTreeMap<String, String>,
    pub local_values: BTreeMap<String, String>,
}

impl PreparedServer {
    /// 写入前检查原始值：混有遮盖后的占位就拒绝。
    pub(crate) fn refuse_masked(&self) -> AppResult<()> {
        let table = |name: &'static str,
                     values: &BTreeMap<String, String>|
         -> Vec<(String, String)> {
            let field = |(key, value): (&String, &String)| (format!("{name}.{key}"), value.clone());
            values.iter().map(field).collect()
        };
        let mut fields = table("env", &self.env);
        fields.extend(table("headers", &self.headers));
        fields.extend(
            self.command
                .iter()
                .map(|value| ("command".into(), value.clone())),
        );
        fields.extend(self.url.iter().map(|value| ("url".into(), value.clone())));
        let args = self.args.iter().enumerate();
        fields.extend(args.map(|(index, value)| (format!("args[{index}]"), value.clone())));
        // 分类后密钥与本机路径已换成本程序自己的占位，要看的是换之前的值。
        for (field, value) in &mut fields {
            let raw = self
                .secret_values
                .get(field)
                .or(self.local_values.get(field));
            if let Some(raw) = raw {
                value.clone_from(raw);
            }
        }
        refuse_masked(
            &self.name,
            fields.iter().map(|(field, value)| (field, value)),
        )
    }
}

fn render(class: Class, path: &str, raw: &str, prepared: &mut PreparedServer) -> String {
    match class {
        Class::Plain => raw.to_string(),
        Class::Secret => {
            prepared.secrets.push(path.to_string());
            prepared
                .secret_values
                .insert(path.to_string(), raw.to_string());
            format!("<secret:{path}>")
        }
        Class::Local => {
            prepared.local_paths.push(path.to_string());
            prepared
                .local_values
                .insert(path.to_string(), raw.to_string());
            format!("<local:{path}>")
        }
    }
}

/// 对原始配置逐字段分类，产出可分享表示与真实值表。
pub fn prepare_server(
    name: &str,
    transport: &str,
    command: Option<&str>,
    args: &[String],
    env: &HashMap<String, String>,
    url: Option<&str>,
    headers: &HashMap<String, String>,
) -> PreparedServer {
    let mut prepared = PreparedServer {
        name: name.to_string(),
        transport: transport.to_string(),
        command: None,
        args: Vec::new(),
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        secrets: Vec::new(),
        local_paths: Vec::new(),
        secret_values: BTreeMap::new(),
        local_values: BTreeMap::new(),
    };
    if let Some(command) = command {
        let class = classify_command(command);
        prepared.command = Some(render(class, "command", command, &mut prepared));
    }
    for (index, class) in classify_args(args).into_iter().enumerate() {
        let path = format!("args[{index}]");
        let rendered = render(class, &path, &args[index], &mut prepared);
        prepared.args.push(rendered);
    }
    let mut env_sorted: Vec<_> = env.iter().collect();
    env_sorted.sort_by(|a, b| a.0.cmp(b.0));
    for (key, value) in env_sorted {
        let path = format!("env.{key}");
        let class = classify_env_or_header(key, value, false);
        let rendered = render(class, &path, value, &mut prepared);
        prepared.env.insert(key.clone(), rendered);
    }
    if let Some(url) = url {
        let class = classify_url(url);
        prepared.url = Some(render(class, "url", url, &mut prepared));
    }
    let mut headers_sorted: Vec<_> = headers.iter().collect();
    headers_sorted.sort_by(|a, b| a.0.cmp(b.0));
    for (key, value) in headers_sorted {
        let path = format!("headers.{key}");
        let class = classify_env_or_header(key, value, true);
        let rendered = render(class, &path, value, &mut prepared);
        prepared.headers.insert(key.clone(), rendered);
    }
    prepared.secrets.sort();
    prepared.local_paths.sort();
    prepared
}

/// 可分享部分是否完全一致（占位符渲染层面）。
fn shareable_eq(a: &PreparedServer, b: &PreparedServer) -> bool {
    a.transport == b.transport
        && a.command == b.command
        && a.args == b.args
        && a.env == b.env
        && a.url == b.url
        && a.headers == b.headers
        && a.secrets == b.secrets
        && a.local_paths == b.local_paths
}

// ── 资源库存储 ────────────────────────────────────────────────────────

/// 文件名编码：服务名转小写后，`[a-z0-9_-]` 以外每个 UTF-8 字节写成 %XX（大写十六进制）。
pub fn encode_filename(name: &str) -> String {
    let mut out = String::new();
    for byte in name.to_lowercase().as_bytes() {
        if byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_' || *byte == b'-' {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

fn servers_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("library").join("mcp").join("servers")
}

pub fn local_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("library-mcp-local.json")
}

/// 同目录临时文件 + rename 的原子写。
pub fn atomic_write_str(path: &Path, text: &str) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let temp_name = format!(".{}.{}.tmp", file_name, uuid::Uuid::new_v4().simple());
    let temp_path = path.with_file_name(temp_name);
    fs::write(&temp_path, text)?;
    if let Err(err) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(err.into());
    }
    Ok(())
}

/// 资源库服务文件：字段声明顺序即 DESIGN.md 固定键顺序
///（serde derive 按声明顺序序列化，与 preserve_order 无关）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredServer {
    pub format_version: u32,
    pub name: String,
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub secrets: Vec<String>,
    pub local_paths: Vec<String>,
    pub origin: String,
    pub added_at: String,
}

impl StoredServer {
    fn to_prepared(&self) -> PreparedServer {
        PreparedServer {
            name: self.name.clone(),
            transport: self.transport.clone(),
            command: self.command.clone(),
            args: self.args.clone(),
            env: self.env.clone(),
            url: self.url.clone(),
            headers: self.headers.clone(),
            secrets: self.secrets.clone(),
            local_paths: self.local_paths.clone(),
            secret_values: BTreeMap::new(),
            local_values: BTreeMap::new(),
        }
    }
}

pub fn library_initialized_data(data_dir: &Path) -> bool {
    data_dir.join("library").is_dir()
}

pub fn require_library(service: &AppService) -> AppResult<()> {
    if library_initialized_data(&service.data_dir()) {
        Ok(())
    } else {
        Err(AppError::Message(UNINITIALIZED_HINT.into()))
    }
}

/// 读取资源库中全部服务（按名称排序）。
pub fn list_stored_servers(data_dir: &Path) -> AppResult<Vec<StoredServer>> {
    let dir = servers_dir(data_dir);
    let mut out = Vec::new();
    if dir.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
            .collect();
        entries.sort();
        for path in entries {
            let text = fs::read_to_string(&path)?;
            let server: StoredServer = serde_json::from_str(&text).map_err(|e| {
                AppError::Message(format!(
                    "资源库 MCP 服务文件损坏（{}）：{e}",
                    path.display()
                ))
            })?;
            out.push(server);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub(crate) fn find_stored<'a>(stored: &'a [StoredServer], name: &str) -> Option<&'a StoredServer> {
    stored
        .iter()
        .find(|s| s.name.to_lowercase() == name.to_lowercase())
}

// ── 本机专属数据 ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct LocalFile {
    /// 服务名 → (字段路径 → 真实值)
    pub servers: BTreeMap<String, BTreeMap<String, String>>,
    /// 服务名 → 来源列表
    pub origins: BTreeMap<String, Vec<serde_json::Value>>,
    /// 服务名 → 最近一次本机填写时间（RFC3339 毫秒 UTC）
    pub filled_at: BTreeMap<String, String>,
}

pub fn read_local_file(data_dir: &Path) -> AppResult<LocalFile> {
    let path = local_file_path(data_dir);
    let mut out = LocalFile::default();
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    let value: serde_json::Value = serde_json::from_str(&text)?;
    if let Some(servers) = value["servers"].as_object() {
        for (name, entry) in servers {
            let mut paths = BTreeMap::new();
            if let Some(map) = entry["localPaths"].as_object() {
                for (k, v) in map {
                    if let Some(s) = v.as_str() {
                        paths.insert(k.clone(), s.to_string());
                    }
                }
            }
            out.servers.insert(name.clone(), paths);
            if let Some(origins) = entry["origins"].as_array() {
                out.origins.insert(name.clone(), origins.clone());
            }
            if let Some(filled_at) = entry["filledAt"].as_str() {
                out.filled_at.insert(name.clone(), filled_at.to_string());
            }
        }
    }
    Ok(out)
}

pub fn write_local_file(data_dir: &Path, local: &LocalFile) -> AppResult<()> {
    let mut servers = serde_json::Map::new();
    let names: BTreeSet<&String> = local
        .servers
        .keys()
        .chain(local.filled_at.keys())
        .chain(local.origins.keys())
        .collect();
    for name in names {
        let mut lp = serde_json::Map::new();
        if let Some(paths) = local.servers.get(name) {
            for (k, v) in paths {
                lp.insert(k.clone(), serde_json::Value::String(v.clone()));
            }
        }
        let origins = local.origins.get(name).cloned().unwrap_or_default();
        let mut entry = serde_json::Map::new();
        entry.insert("localPaths".into(), serde_json::Value::Object(lp));
        entry.insert("origins".into(), serde_json::Value::Array(origins));
        if let Some(filled_at) = local.filled_at.get(name) {
            entry.insert(
                "filledAt".into(),
                serde_json::Value::String(filled_at.clone()),
            );
        }
        servers.insert(name.clone(), serde_json::Value::Object(entry));
    }
    let mut root = serde_json::Map::new();
    root.insert("formatVersion".into(), serde_json::json!(1));
    root.insert("servers".into(), serde_json::Value::Object(servers));
    atomic_write_str(
        &local_file_path(data_dir),
        &serde_json::to_string_pretty(&serde_json::Value::Object(root))?,
    )
}

// ── 写入 ──────────────────────────────────────────────────────────────

/// 写入顺序：机密 → 本机文件 → 资源库服务文件（最后一步即提交）。
/// 后两步失败时尽力删除本次写入的机密键。
pub fn write_server(
    service: &AppService,
    prepared: &PreparedServer,
    origin: &str,
    origins: &[serde_json::Value],
) -> AppResult<()> {
    let data_dir = service.data_dir();
    let secrets = service.secrets.clone();
    let mut written_keys = Vec::new();
    for (path, value) in &prepared.secret_values {
        let key = format!("mcp:{}:{}", prepared.name, path);
        secrets.set(&key, value)?;
        written_keys.push(key);
    }
    let result = (|| -> AppResult<()> {
        if !prepared.local_values.is_empty() || !origins.is_empty() {
            let mut local = read_local_file(&data_dir)?;
            let entry = local.servers.entry(prepared.name.clone()).or_default();
            for (path, value) in &prepared.local_values {
                entry.insert(path.clone(), value.clone());
            }
            if !origins.is_empty() {
                local
                    .origins
                    .insert(prepared.name.clone(), origins.to_vec());
            }
            write_local_file(&data_dir, &local)?;
        }
        let record = StoredServer {
            format_version: 1,
            name: prepared.name.clone(),
            transport: prepared.transport.clone(),
            command: prepared.command.clone(),
            args: prepared.args.clone(),
            env: prepared.env.clone(),
            url: prepared.url.clone(),
            headers: prepared.headers.clone(),
            secrets: prepared.secrets.clone(),
            local_paths: prepared.local_paths.clone(),
            origin: origin.to_string(),
            added_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        };
        let file = servers_dir(&data_dir).join(format!("{}.json", encode_filename(&prepared.name)));
        atomic_write_str(
            &file,
            &format!("{}\n", serde_json::to_string_pretty(&record)?),
        )?;
        Ok(())
    })();
    if let Err(err) = result {
        for key in &written_keys {
            let _ = service.secrets.delete(key);
        }
        return Err(err);
    }
    crate::library_history::capture(&data_dir);
    Ok(())
}

// ── 扫描 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSource {
    pub harness_id: String,
    pub harness_name: String,
    pub config_path: String,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone)]
pub struct ScanCandidate {
    pub id: String,
    pub name: String,
    pub prepared: PreparedServer,
    pub sources: Vec<ScanSource>,
    /// absent / same / conflict
    pub library: String,
    /// 条目里有、但导入资源库后不会保留的字段名（各副本并集，按文件顺序）。
    pub dropped: Vec<String>,
}

fn transport_name(transport: &McpTransport) -> &'static str {
    match transport {
        McpTransport::Stdio => "stdio",
        McpTransport::Http => "http",
        McpTransport::Sse => "sse",
    }
}

/// 服务身份比较：transport、command、args（有序）、env、url、headers 全部相同（原始值）。
fn config_identity_eq(a: &McpServerConfig, b: &McpServerConfig) -> bool {
    a.transport == b.transport
        && a.command == b.command
        && a.args == b.args
        && a.env == b.env
        && a.url == b.url
        && a.headers == b.headers
}

pub fn scan_candidates(service: &AppService) -> AppResult<(Vec<ScanCandidate>, Vec<String>)> {
    let agents = service.list_agents()?;
    let (grouped, mut warnings) = service.mcp().scan_mcp_servers(&agents)?;
    // 按名称（区分大小写）收集全部副本
    let mut by_name: BTreeMap<String, Vec<crate::models::AgentMcpServer>> = BTreeMap::new();
    for group in grouped {
        for copy in group.copies {
            by_name
                .entry(copy.config.name.clone())
                .or_default()
                .push(copy);
        }
    }
    for agent in agents
        .iter()
        .filter(|agent| agent.agent_type == AgentType::ClaudeCode)
    {
        match crate::mcp_claude::scan_project_mcp_servers(agent) {
            Ok((copies, project_warnings)) => {
                warnings.extend(project_warnings);
                for copy in copies {
                    by_name
                        .entry(copy.config.name.clone())
                        .or_default()
                        .push(copy);
                }
            }
            Err(error) => warnings.push(format!(
                "扫描 {} 的 Claude Code 项目 MCP 配置失败: {}",
                agent.name, error
            )),
        }
    }
    let stored = list_stored_servers(&service.data_dir())?;
    let secrets = service.secrets.clone();
    let local = read_local_file(&service.data_dir())?;

    let mut candidates = Vec::new();
    for (name, copies) in by_name {
        // 按配置身份分组
        let mut identities: Vec<Vec<crate::models::AgentMcpServer>> = Vec::new();
        for copy in copies {
            if let Some(group) = identities
                .iter_mut()
                .find(|g| config_identity_eq(&g[0].config, &copy.config))
            {
                group.push(copy);
            } else {
                identities.push(vec![copy]);
            }
        }
        let multi = identities.len() > 1;
        for group in identities {
            let mut sources: Vec<ScanSource> = group
                .iter()
                .map(|copy| ScanSource {
                    harness_id: copy.agent_id.clone(),
                    harness_name: copy.agent_name.clone(),
                    config_path: copy.config_path.clone(),
                    disabled: copy.config.disabled,
                })
                .collect();
            sources.sort_by(|a, b| a.harness_id.cmp(&b.harness_id));
            sources.dedup_by(|a, b| a.harness_id == b.harness_id);
            let id = if multi {
                format!("{}@{}", name, sources[0].harness_id)
            } else {
                name.clone()
            };
            let config = &group[0].config;
            let prepared = prepare_server(
                &config.name,
                transport_name(&config.transport),
                config.command.as_deref(),
                &config.args,
                &config.env,
                config.url.as_deref(),
                &config.headers,
            );
            let library = library_status(&stored, &prepared, &secrets, &local)
                .as_str()
                .to_string();
            let mut dropped = Vec::new();
            for copy in &group {
                for field in &copy.dropped {
                    if !dropped.contains(field) {
                        dropped.push(field.clone());
                    }
                }
            }
            candidates.push(ScanCandidate {
                id,
                name: name.clone(),
                prepared,
                sources,
                library,
                dropped,
            });
        }
    }
    candidates.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok((candidates, warnings))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryStatus {
    Absent,
    Same,
    Conflict,
}

impl LibraryStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            LibraryStatus::Absent => "absent",
            LibraryStatus::Same => "same",
            LibraryStatus::Conflict => "conflict",
        }
    }
}

/// 与资源库同名服务比较：可分享部分 + 密钥真实值 + 本机路径真实值都相同 → Same。
/// `prepared.name` 必须已是目标名称。
fn library_status(
    stored: &[StoredServer],
    prepared: &PreparedServer,
    secrets: &std::sync::Arc<dyn crate::sync::secrets::SecretStore>,
    local: &LocalFile,
) -> LibraryStatus {
    let Some(existing) = find_stored(stored, &prepared.name) else {
        return LibraryStatus::Absent;
    };
    let existing_prepared = existing.to_prepared();
    if !shareable_eq(&existing_prepared, prepared) {
        return LibraryStatus::Conflict;
    }
    // 密钥真实值比较
    for (path, value) in &prepared.secret_values {
        let key = format!("mcp:{}:{}", existing.name, path);
        match secrets.get(&key) {
            Ok(Some(stored_value)) if &stored_value == value => {}
            _ => return LibraryStatus::Conflict,
        }
    }
    // 本机路径真实值比较
    let stored_local = local.servers.get(&existing.name);
    for (path, value) in &prepared.local_values {
        match stored_local.and_then(|m| m.get(path)) {
            Some(stored_value) if stored_value == value => {}
            _ => return LibraryStatus::Conflict,
        }
    }
    LibraryStatus::Same
}

/// 候选的序列化视图：CLI `scan-mcp --json` 与 Tauri 命令共用同一形状。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateView {
    pub id: String,
    pub name: String,
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub secrets: Vec<String>,
    pub local_paths: Vec<String>,
    pub sources: Vec<ScanSource>,
    pub library: String,
    #[serde(default)]
    pub dropped: Vec<String>,
}

impl From<&ScanCandidate> for CandidateView {
    fn from(candidate: &ScanCandidate) -> Self {
        Self {
            id: candidate.id.clone(),
            name: candidate.name.clone(),
            transport: candidate.prepared.transport.clone(),
            command: candidate.prepared.command.clone(),
            args: candidate.prepared.args.clone(),
            env: candidate.prepared.env.clone(),
            url: candidate.prepared.url.clone(),
            headers: candidate.prepared.headers.clone(),
            secrets: candidate.prepared.secrets.clone(),
            local_paths: candidate.prepared.local_paths.clone(),
            sources: candidate.sources.clone(),
            library: candidate.library.clone(),
            dropped: candidate.dropped.clone(),
        }
    }
}

/// 扫描结果：候选 + 警告。CLI 与 Tauri 命令共用。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpScanResult {
    pub candidates: Vec<CandidateView>,
    pub warnings: Vec<String>,
}

/// 导入选择：Tauri 命令入参（CLI 在参数解析后转成同一结构）。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpImportSelection {
    pub id: String,
    pub rename: Option<String>,
}

// ── 导入 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
pub struct ImportOutcome {
    pub imported: Vec<String>,
    pub unchanged: Vec<String>,
}

/// 导入扫描候选。`selections` = (候选 id, 可选新名称)。全部校验通过才写入。
pub fn import_candidates(
    service: &AppService,
    selections: &[(String, Option<String>)],
) -> AppResult<ImportOutcome> {
    let (candidates, _) = scan_candidates(service)?;
    let stored = list_stored_servers(&service.data_dir())?;
    let secrets = service.secrets.clone();
    let local = read_local_file(&service.data_dir())?;

    if selections.is_empty() {
        let ids: Vec<String> = candidates.iter().map(|c| c.id.clone()).collect();
        return Err(AppError::Message(format!(
            "缺少 --select：请从扫描候选中选择（候选 id：{}）",
            if ids.is_empty() {
                "（无）".into()
            } else {
                ids.join(", ")
            }
        )));
    }

    // 第一阶段：全部校验，任一失败则零写入。
    struct Plan {
        candidate: ScanCandidate,
        target_name: String,
    }
    let mut plans = Vec::new();
    let mut seen_targets: Vec<String> = Vec::new();
    for (id, rename) in selections {
        let Some(candidate) = candidates.iter().find(|c| &c.id == id) else {
            return Err(AppError::Message(format!("候选 id 不存在：{id}")));
        };
        candidate.prepared.refuse_masked()?;
        let target_name = rename.clone().unwrap_or_else(|| candidate.name.clone());
        if target_name.trim().is_empty() {
            return Err(AppError::Message("目标名称不能为空".into()));
        }
        let lower = target_name.to_lowercase();
        if seen_targets.contains(&lower) {
            return Err(AppError::Message(format!(
                "本次选择中两个目标名相同：{target_name}"
            )));
        }
        seen_targets.push(lower);
        if find_stored(&stored, &target_name).is_some() {
            // 资源库已有同名：Same → unchanged；Conflict → 整条拒绝
            let mut probe = candidate.prepared.clone();
            probe.name = target_name.clone();
            if library_status(&stored, &probe, &secrets, &local) == LibraryStatus::Conflict {
                return Err(AppError::Message(format!(
                    "资源库中已有名为 {target_name} 的 MCP 服务且配置不同"
                )));
            }
        }
        plans.push(Plan {
            candidate: candidate.clone(),
            target_name,
        });
    }

    // 第二阶段：写入。
    let mut outcome = ImportOutcome {
        imported: Vec::new(),
        unchanged: Vec::new(),
    };
    for plan in plans {
        let mut prepared = plan.candidate.prepared.clone();
        prepared.name = plan.target_name.clone();
        if find_stored(&stored, &plan.target_name).is_some() {
            // 校验阶段已排除 conflict，同名必然是 same：不写入
            outcome.unchanged.push(plan.target_name.clone());
            continue;
        }
        let origins: Vec<serde_json::Value> = plan
            .candidate
            .sources
            .iter()
            .map(|s| {
                serde_json::json!({
                    "harnessId": s.harness_id,
                    "harnessName": s.harness_name,
                    "configPath": s.config_path,
                })
            })
            .collect();
        write_server(service, &prepared, "scan", &origins)?;
        outcome.imported.push(plan.target_name.clone());
    }
    outcome.imported.sort();
    outcome.unchanged.sort();
    Ok(outcome)
}

// ── 手填 JSON 解析 ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ManualServerInput {
    pub name: String,
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub url: Option<String>,
    pub headers: HashMap<String, String>,
}

fn semantic_error(position: &str, reason: &str) -> AppError {
    AppError::Message(format!("MCP 配置无效（{position}）：{reason}"))
}

fn string_map_field(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    prefix: &str,
) -> Result<HashMap<String, String>, AppError> {
    let mut out = HashMap::new();
    let Some(value) = obj.get(key) else {
        return Ok(out);
    };
    let Some(map) = value.as_object() else {
        return Err(semantic_error(
            &format!("{prefix}.{key}"),
            "应为字符串键值对象",
        ));
    };
    for (k, v) in map {
        let Some(s) = v.as_str() else {
            return Err(semantic_error(&format!("{prefix}.{key}.{k}"), "应为字符串"));
        };
        out.insert(k.clone(), s.to_string());
    }
    Ok(out)
}

fn parse_server_object(
    name: &str,
    obj: &serde_json::Map<String, serde_json::Value>,
    prefix: &str,
) -> Result<ManualServerInput, AppError> {
    if name.trim().is_empty() {
        return Err(semantic_error(prefix, "服务名不能为空"));
    }
    // type / transport 归一化
    let raw_type = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let normalized = raw_type.as_deref().map(|t| match t {
        "streamable-http" | "streamableHttp" | "streamable_http" => "http",
        other => other,
    });
    let transport = match normalized {
        Some("stdio") | Some("http") | Some("sse") => normalized.unwrap().to_string(),
        Some(other) => {
            return Err(semantic_error(
                &format!("{prefix}.type"),
                &format!("不支持的传输类型 '{other}'（可选 stdio、http、sse）"),
            ));
        }
        None => {
            if obj.get("command").is_some() {
                "stdio".to_string()
            } else if obj.get("url").is_some() {
                "http".to_string()
            } else {
                return Err(semantic_error(
                    prefix,
                    "缺少 command（stdio）或 url（http、sse）",
                ));
            }
        }
    };
    let command = match obj.get("command") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or_else(|| semantic_error(&format!("{prefix}.command"), "应为字符串"))?
                .to_string(),
        ),
    };
    let url = match obj.get("url") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .ok_or_else(|| semantic_error(&format!("{prefix}.url"), "应为字符串"))?
                .to_string(),
        ),
    };
    let mut args = Vec::new();
    if let Some(value) = obj.get("args") {
        let Some(arr) = value.as_array() else {
            return Err(semantic_error(&format!("{prefix}.args"), "应为字符串数组"));
        };
        for (i, item) in arr.iter().enumerate() {
            let Some(s) = item.as_str() else {
                return Err(semantic_error(
                    &format!("{prefix}.args[{i}]"),
                    "应为字符串数组",
                ));
            };
            args.push(s.to_string());
        }
    }
    let env = string_map_field(obj, "env", prefix)?;
    let headers = string_map_field(obj, "headers", prefix)?;

    match transport.as_str() {
        "stdio" => match command.as_deref() {
            Some(c) if !c.is_empty() => {}
            _ => {
                return Err(semantic_error(
                    &format!("{prefix}.command"),
                    "stdio 服务的 command 必须是非空字符串",
                ));
            }
        },
        _ => {
            let valid = url
                .as_deref()
                .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"));
            if !valid {
                return Err(semantic_error(
                    &format!("{prefix}.url"),
                    "必须是以 http:// 或 https:// 开头的字符串",
                ));
            }
        }
    }
    Ok(ManualServerInput {
        name: name.to_string(),
        transport,
        command,
        args,
        env,
        url,
        headers,
    })
}

/// 解析手填 JSON：顶层对象带 mcpServers 或单个带 name 的服务对象。只报第一个错误。
pub fn parse_manual_json(text: &str) -> Result<Vec<ManualServerInput>, AppError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        AppError::Message(format!(
            "JSON 格式错误（第 {} 行第 {} 列）：{e}",
            e.line(),
            e.column()
        ))
    })?;
    let Some(obj) = value.as_object() else {
        return Err(semantic_error(
            "$",
            "应包含 mcpServers 对象，或带 name 字段的单个服务",
        ));
    };
    if let Some(servers) = obj.get("mcpServers") {
        let Some(map) = servers.as_object() else {
            return Err(semantic_error("mcpServers", "应为对象，每个键为服务名"));
        };
        if map.is_empty() {
            return Err(semantic_error("mcpServers", "未包含任何 MCP 服务"));
        }
        let mut out = Vec::new();
        for (name, server) in map {
            let Some(server_obj) = server.as_object() else {
                return Err(semantic_error(
                    &format!("mcpServers.{name}"),
                    "应为服务对象",
                ));
            };
            out.push(parse_server_object(
                name,
                server_obj,
                &format!("mcpServers.{name}"),
            )?);
        }
        return Ok(out);
    }
    if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
        return Ok(vec![parse_server_object(name, obj, "$")?]);
    }
    Err(semantic_error(
        "$",
        "应包含 mcpServers 对象，或带 name 字段的单个服务",
    ))
}

/// 手填添加：全部合法才写入，任一非法零写入。同名完全相同 → unchanged；不同 → 拒绝。
pub fn add_manual_servers(
    service: &AppService,
    inputs: &[ManualServerInput],
) -> AppResult<ImportOutcome> {
    let stored = list_stored_servers(&service.data_dir())?;
    let secrets = service.secrets.clone();
    let local = read_local_file(&service.data_dir())?;

    // 校验阶段：同名冲突或本次重复 → 整条拒绝。
    let mut prepared_list = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for input in inputs {
        let lower = input.name.to_lowercase();
        if seen.contains(&lower) {
            return Err(AppError::Message(format!(
                "本次输入中两个目标名相同：{}",
                input.name
            )));
        }
        seen.push(lower);
        let prepared = prepare_server(
            &input.name,
            &input.transport,
            input.command.as_deref(),
            &input.args,
            &input.env,
            input.url.as_deref(),
            &input.headers,
        );
        prepared.refuse_masked()?;
        if find_stored(&stored, &input.name).is_some()
            && library_status(&stored, &prepared, &secrets, &local) == LibraryStatus::Conflict
        {
            return Err(AppError::Message(format!(
                "资源库中已有名为 {} 的 MCP 服务且配置不同",
                input.name
            )));
        }
        prepared_list.push(prepared);
    }

    let mut outcome = ImportOutcome {
        imported: Vec::new(),
        unchanged: Vec::new(),
    };
    for prepared in prepared_list {
        if find_stored(&stored, &prepared.name).is_some() {
            outcome.unchanged.push(prepared.name.clone());
            continue;
        }
        write_server(service, &prepared, "manual", &[])?;
        outcome.imported.push(prepared.name.clone());
    }
    outcome.imported.sort();
    outcome.unchanged.sort();
    Ok(outcome)
}

// ── 本机填写与可写入判定 ──────────────────────────────────────────────

fn secret_key(server_name: &str, field: &str) -> String {
    format!("mcp:{server_name}:{field}")
}

pub(crate) fn missing_fields(
    server: &StoredServer,
    secrets: &dyn crate::sync::secrets::SecretStore,
    local: &LocalFile,
) -> AppResult<(Vec<String>, Vec<String>)> {
    let mut missing_secrets = Vec::new();
    for field in &server.secrets {
        if secrets.get(&secret_key(&server.name, field))?.is_none() {
            missing_secrets.push(field.clone());
        }
    }
    let local_values = local.servers.get(&server.name);
    let mut missing_local_paths = Vec::new();
    for field in &server.local_paths {
        if local_values.and_then(|values| values.get(field)).is_none() {
            missing_local_paths.push(field.clone());
        }
    }
    Ok((missing_secrets, missing_local_paths))
}

/// 资源库列表视图：StoredServer 原字段在前，追加本机填写状态。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredServerView {
    #[serde(flatten)]
    pub server: StoredServer,
    pub missing_secrets: Vec<String>,
    pub missing_local_paths: Vec<String>,
    pub writable: bool,
}

fn server_view(
    server: StoredServer,
    secrets: &dyn crate::sync::secrets::SecretStore,
    local: &LocalFile,
) -> AppResult<StoredServerView> {
    let (missing_secrets, missing_local_paths) = missing_fields(&server, secrets, local)?;
    let writable = missing_secrets.is_empty() && missing_local_paths.is_empty();
    Ok(StoredServerView {
        server,
        missing_secrets,
        missing_local_paths,
        writable,
    })
}

/// 列出资源库中的全部 MCP 服务（要求资源库已初始化；损坏的服务文件视为错误）。
pub fn list_library_servers(service: &AppService) -> AppResult<Vec<StoredServerView>> {
    require_library(service)?;
    let local = read_local_file(&service.data_dir())?;
    list_stored_servers(&service.data_dir())?
        .into_iter()
        .map(|server| server_view(server, service.secrets.as_ref(), &local))
        .collect()
}

/// 桌面界面用的视图：另带本机已填写的路径。只经桌面命令给出；命令行、MCP 和可同步的
/// 资源库文件里都只有占位。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopServerView {
    #[serde(flatten)]
    pub view: StoredServerView,
    pub local_path_values: BTreeMap<String, String>,
}

pub fn list_library_servers_for_desktop(service: &AppService) -> AppResult<Vec<DesktopServerView>> {
    let views = list_library_servers(service)?;
    let local = read_local_file(&service.data_dir())?;
    Ok(views
        .into_iter()
        .map(|view| {
            let filled = local.servers.get(&view.server.name);
            let local_path_values = view
                .server
                .local_paths
                .iter()
                .filter_map(|field| {
                    let value = filled?.get(field)?;
                    // 路径里误填了密钥也不回显。
                    let shown =
                        crate::library_sync_scan::mask_secrets(value, &format!("<hidden:{field}>"));
                    Some((field.clone(), shown))
                })
                .collect();
            DesktopServerView {
                view,
                local_path_values,
            }
        })
        .collect())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FillOutcome {
    pub name: String,
    pub filled: Vec<String>,
    pub missing_secrets: Vec<String>,
    pub missing_local_paths: Vec<String>,
    pub writable: bool,
}

/// 填写本机密钥与本机路径。全部字段与值先校验，任一非法则零写入；不修改资源库服务文件。
pub fn fill_library_server(
    service: &AppService,
    name: &str,
    secrets: BTreeMap<String, String>,
    local_paths: BTreeMap<String, String>,
) -> AppResult<FillOutcome> {
    if secrets.is_empty() && local_paths.is_empty() {
        return Err(AppError::Message(
            "至少需要提供一个 --secret 或 --local 填写项".into(),
        ));
    }
    let stored = list_stored_servers(&service.data_dir())?;
    let Some(server) = find_stored(&stored, name).cloned() else {
        return Err(AppError::Message(format!(
            "资源库中没有名为「{name}」的 MCP 服务"
        )));
    };
    for (field, value) in &secrets {
        if !server.secrets.contains(field) {
            return Err(AppError::Message(format!(
                "MCP 服务「{}」没有密钥字段「{field}」",
                server.name
            )));
        }
        if value.is_empty() {
            return Err(AppError::Message(format!(
                "密钥字段「{field}」的值不能为空"
            )));
        }
    }
    for (field, value) in &local_paths {
        if !server.local_paths.contains(field) {
            return Err(AppError::Message(format!(
                "MCP 服务「{}」没有本机路径字段「{field}」",
                server.name
            )));
        }
        if value.is_empty() {
            return Err(AppError::Message(format!(
                "本机路径字段「{field}」的值不能为空"
            )));
        }
    }

    refuse_masked(&server.name, secrets.iter().chain(&local_paths))?;

    let mut previous = Vec::new();
    for field in secrets.keys() {
        let key = secret_key(&server.name, field);
        previous.push((key.clone(), service.secrets.get(&key)?));
    }
    let write_result = (|| -> AppResult<()> {
        for (field, value) in &secrets {
            service
                .secrets
                .set(&secret_key(&server.name, field), value)?;
        }
        let mut local = read_local_file(&service.data_dir())?;
        let entry = local.servers.entry(server.name.clone()).or_default();
        for (field, value) in &local_paths {
            entry.insert(field.clone(), value.clone());
        }
        local.filled_at.insert(
            server.name.clone(),
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        );
        write_local_file(&service.data_dir(), &local)?;
        Ok(())
    })();
    if let Err(error) = write_result {
        for (key, value) in previous.into_iter().rev() {
            match value {
                Some(value) => {
                    let _ = service.secrets.set(&key, &value);
                }
                None => {
                    let _ = service.secrets.delete(&key);
                }
            }
        }
        return Err(error);
    }

    let local = read_local_file(&service.data_dir())?;
    let (missing_secrets, missing_local_paths) =
        missing_fields(&server, service.secrets.as_ref(), &local)?;
    let mut filled: Vec<String> = secrets.keys().chain(local_paths.keys()).cloned().collect();
    filled.sort();
    Ok(FillOutcome {
        name: server.name,
        filled,
        writable: missing_secrets.is_empty() && missing_local_paths.is_empty(),
        missing_secrets,
        missing_local_paths,
    })
}

fn set_resolved_field(config: &mut McpServerConfig, field: &str, value: &str) -> AppResult<()> {
    if field == "command" {
        config.command = Some(value.to_string());
        return Ok(());
    }
    if field == "url" {
        config.url = Some(value.to_string());
        return Ok(());
    }
    if let Some(key) = field.strip_prefix("env.") {
        config.env.insert(key.to_string(), value.to_string());
        return Ok(());
    }
    if let Some(key) = field.strip_prefix("headers.") {
        config.headers.insert(key.to_string(), value.to_string());
        return Ok(());
    }
    if let Some(index) = field
        .strip_prefix("args[")
        .and_then(|rest| rest.strip_suffix(']'))
        .and_then(|index| index.parse::<usize>().ok())
    {
        let Some(slot) = config.args.get_mut(index) else {
            return Err(AppError::Message(format!(
                "资源库 MCP 服务配置损坏：字段「{field}」超出 args 范围"
            )));
        };
        *slot = value.to_string();
        return Ok(());
    }
    Err(AppError::Message(format!(
        "资源库 MCP 服务配置损坏：未知字段「{field}」"
    )))
}

/// 把定义里的本机路径占位换成本机真实值，用来展示实际会运行的内容；密钥占位不动。
pub(crate) fn show_local_values(definition: &mut serde_json::Value, values: &serde_json::Value) {
    for (field, value) in values.as_object().into_iter().flatten() {
        let slot = if let Some((map, key)) = field.split_once('.') {
            definition.get_mut(map).and_then(|map| map.get_mut(key))
        } else if let Some((list, index)) = field.trim_end_matches(']').split_once('[') {
            index
                .parse::<usize>()
                .ok()
                .and_then(|index| definition.get_mut(list)?.get_mut(index))
        } else {
            definition.get_mut(field)
        };
        if let Some(slot) = slot {
            *slot = value.clone();
        }
    }
}

/// 遮盖后的占位不是真实值：外部 Agent 把看到的内容交回来时拒绝，不写进资源库或 Harness。
fn refuse_masked<'a>(
    server: &str,
    fields: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> AppResult<()> {
    static MARK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let mark = MARK.get_or_init(|| {
        regex::Regex::new(r"<(?:secret|local|hidden):[^<>]+>").expect("内置正则应可编译")
    });
    match fields.into_iter().find(|(_, value)| mark.is_match(value)) {
        Some((field, _)) => Err(AppError::Message(format!(
            "MCP 服务「{server}」的「{field}」是遮盖后的占位，不是真实值，不能写回；请改用原始内容"
        ))),
        None => Ok(()),
    }
}

fn resolve_stored_server_for_write(
    data_dir: &Path,
    secrets: &dyn crate::sync::secrets::SecretStore,
    name: &str,
) -> AppResult<McpServerConfig> {
    let stored = list_stored_servers(data_dir)?;
    let Some(server) = find_stored(&stored, name).cloned() else {
        return Err(AppError::Message(format!(
            "资源库中没有名为「{name}」的 MCP 服务"
        )));
    };
    let local = read_local_file(data_dir)?;
    let (missing_secrets, missing_local_paths) = missing_fields(&server, secrets, &local)?;
    if !missing_secrets.is_empty() || !missing_local_paths.is_empty() {
        let missing = missing_secrets
            .iter()
            .chain(missing_local_paths.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        return Err(AppError::Message(format!(
            "MCP 服务「{}」还缺本机填写：{missing}",
            server.name
        )));
    }

    let transport = match server.transport.as_str() {
        "stdio" => McpTransport::Stdio,
        "http" => McpTransport::Http,
        "sse" => McpTransport::Sse,
        other => {
            return Err(AppError::Message(format!(
                "资源库 MCP 服务配置损坏：未知传输类型「{other}」"
            )));
        }
    };
    let mut config = McpServerConfig {
        name: server.name.clone(),
        transport,
        command: server.command.clone(),
        args: server.args.clone(),
        env: server
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        url: server.url.clone(),
        headers: server
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        disabled: false,
        timeout_sec: None,
    };
    for field in &server.secrets {
        let value = secrets
            .get(&secret_key(&server.name, field))?
            .expect("missingSecrets 已检查");
        set_resolved_field(&mut config, field, &value)?;
    }
    if let Some(values) = local.servers.get(&server.name) {
        for field in &server.local_paths {
            let value = values.get(field).expect("missingLocalPaths 已检查");
            set_resolved_field(&mut config, field, value)?;
        }
    }
    Ok(config)
}

/// 写入 Harness 前的门禁：所有密钥与本机路径都填齐才返回替换真实值后的配置（#25 使用）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedServer {
    pub name: String,
    pub removed: bool,
    pub harness_impact: Vec<serde_json::Value>,
}

/// 从资源库删除 MCP 服务：只删除服务文件并列出后续建议；不改动任何 Harness 配置、
/// library-mcp-local.json 里的本机填写值与机密存储（留给后续清理工单）。
pub fn remove_library_server(service: &AppService, name: &str) -> AppResult<RemovedServer> {
    require_library(service)?;
    let stored = list_stored_servers(&service.data_dir())?;
    let Some(server) = find_stored(&stored, name) else {
        return Err(AppError::Message(format!("资源库中没有 MCP 服务 {name}")));
    };
    let harness_impact = crate::mcp_distribution::server_harness_impact(
        &service.data_dir(),
        &server.name,
        "--remove",
    );
    crate::library_trash::record_mcp_trash_in(&service.data_dir(), server, "local")?;
    let file =
        servers_dir(&service.data_dir()).join(format!("{}.json", encode_filename(&server.name)));
    match std::fs::remove_file(&file) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    crate::library_history::capture(&service.data_dir());
    Ok(RemovedServer {
        name: server.name.clone(),
        removed: true,
        harness_impact,
    })
}

pub fn resolve_server_for_write(service: &AppService, name: &str) -> AppResult<McpServerConfig> {
    require_library(service)?;
    resolve_stored_server_for_write(&service.data_dir(), service.secrets.as_ref(), name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::secrets::SecretStore;

    fn write_stored_server(data_dir: &Path, server: &StoredServer) {
        let file = servers_dir(data_dir).join(format!("{}.json", encode_filename(&server.name)));
        atomic_write_str(&file, &serde_json::to_string_pretty(server).unwrap()).unwrap();
    }

    #[test]
    fn resolve_for_write_refuses_until_local_values_are_filled() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        std::fs::create_dir_all(data_dir.join("library")).unwrap();
        let secrets = crate::sync::secrets::FileSecretStore::new(temp.path().join("secrets"));
        let server = StoredServer {
            format_version: 1,
            name: "demo".into(),
            transport: "stdio".into(),
            command: Some("<local:command>".into()),
            args: vec!["--token".into(), "<secret:args[1]>".into()],
            env: BTreeMap::from([("API_KEY".into(), "<secret:env.API_KEY>".into())]),
            url: None,
            headers: BTreeMap::new(),
            secrets: vec!["args[1]".into(), "env.API_KEY".into()],
            local_paths: vec!["command".into()],
            origin: "manual".into(),
            added_at: "2026-01-01T00:00:00.000Z".into(),
        };
        write_stored_server(&data_dir, &server);

        let error = resolve_stored_server_for_write(&data_dir, &secrets, "demo")
            .unwrap_err()
            .to_string();
        assert!(error.contains("还缺本机填写"), "{error}");
        assert!(error.contains("args[1]"), "{error}");
        assert!(error.contains("env.API_KEY"), "{error}");
        assert!(error.contains("command"), "{error}");

        secrets.set("mcp:demo:args[1]", "secret-arg").unwrap();
        secrets.set("mcp:demo:env.API_KEY", "secret-env").unwrap();
        let mut local = LocalFile::default();
        local.servers.insert(
            "demo".into(),
            BTreeMap::from([("command".into(), "/opt/demo".into())]),
        );
        write_local_file(&data_dir, &local).unwrap();

        let resolved = resolve_stored_server_for_write(&data_dir, &secrets, "DEMO").unwrap();
        assert_eq!(resolved.command.as_deref(), Some("/opt/demo"));
        assert_eq!(resolved.args[1], "secret-arg");
        assert_eq!(
            resolved.env.get("API_KEY").map(String::as_str),
            Some("secret-env")
        );
        assert!(!resolved.command.as_deref().unwrap().contains("<local:"));
    }

    #[test]
    fn stored_server_view_appends_fill_status_after_stored_fields() {
        let server = StoredServer {
            format_version: 1,
            name: "demo".into(),
            transport: "stdio".into(),
            command: Some("demo".into()),
            args: Vec::new(),
            env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secrets: Vec::new(),
            local_paths: Vec::new(),
            origin: "manual".into(),
            added_at: "2026-01-01T00:00:00.000Z".into(),
        };
        let text = serde_json::to_string(&StoredServerView {
            server,
            missing_secrets: Vec::new(),
            missing_local_paths: Vec::new(),
            writable: true,
        })
        .unwrap();
        let positions: Vec<usize> = [
            "\"formatVersion\"",
            "\"name\"",
            "\"transport\"",
            "\"command\"",
            "\"args\"",
            "\"env\"",
            "\"url\"",
            "\"headers\"",
            "\"secrets\"",
            "\"localPaths\"",
            "\"origin\"",
            "\"addedAt\"",
            "\"missingSecrets\"",
            "\"missingLocalPaths\"",
            "\"writable\"",
        ]
        .iter()
        .map(|key| {
            text.find(key)
                .unwrap_or_else(|| panic!("缺少 {key}：{text}"))
        })
        .collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "字段顺序不符：{text}"
        );
    }
}
