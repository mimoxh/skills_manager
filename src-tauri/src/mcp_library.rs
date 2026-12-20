//! 工单 #24「MCP 资源库与导入」核心逻辑：扫描合并、分类（密钥/本机路径/可分享）、
//! 资源库存储（一服务一文件）、本机专属数据与机密存储写入。
//!
//! 密钥真实值只进 `SecretStore`（隔离模式 = 隔离根 secrets/secrets.json）；
//! 本机路径真实值只进 `<数据目录>/library-mcp-local.json`（资源库目录之外）；
//! 资源库文件内只有 `<secret:...>` 与 `<local:...>` 占位符。

use crate::{
    error::{AppError, AppResult},
    models::{McpServerConfig, McpTransport},
    service::AppService,
};
use std::{
    collections::{BTreeMap, HashMap},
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
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c == '+')
        && value.chars().any(|c| c.is_ascii_digit())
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

fn escape_json_string(value: &str, out: &mut String) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_string_array(out: &mut String, items: &[String], indent: usize) {
    if items.is_empty() {
        out.push_str("[]");
        return;
    }
    out.push_str("[\n");
    for (i, item) in items.iter().enumerate() {
        out.push_str(&" ".repeat(indent + 2));
        escape_json_string(item, out);
        if i + 1 < items.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str(&" ".repeat(indent));
    out.push(']');
}

fn push_string_map(out: &mut String, map: &BTreeMap<String, String>, indent: usize) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    out.push_str("{\n");
    let len = map.len();
    for (i, (key, value)) in map.iter().enumerate() {
        out.push_str(&" ".repeat(indent + 2));
        escape_json_string(key, out);
        out.push_str(": ");
        escape_json_string(value, out);
        if i + 1 < len {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
}

fn push_nullable_string(out: &mut String, value: &Option<String>) {
    match value {
        Some(v) => escape_json_string(v, out),
        None => out.push_str("null"),
    }
}

/// 固定键顺序的 pretty JSON 序列化（serde_json 未开 preserve_order，键顺序必须手写）。
fn serialize_server_file(record: &StoredServer) -> String {
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str("  \"formatVersion\": 1,\n");
    out.push_str("  \"name\": ");
    escape_json_string(&record.name, &mut out);
    out.push_str(",\n  \"transport\": ");
    escape_json_string(&record.transport, &mut out);
    out.push_str(",\n  \"command\": ");
    push_nullable_string(&mut out, &record.command);
    out.push_str(",\n  \"args\": ");
    push_string_array(&mut out, &record.args, 2);
    out.push_str(",\n  \"env\": ");
    push_string_map(&mut out, &record.env, 2);
    out.push_str(",\n  \"url\": ");
    push_nullable_string(&mut out, &record.url);
    out.push_str(",\n  \"headers\": ");
    push_string_map(&mut out, &record.headers, 2);
    out.push_str(",\n  \"secrets\": ");
    push_string_array(&mut out, &record.secrets, 2);
    out.push_str(",\n  \"localPaths\": ");
    push_string_array(&mut out, &record.local_paths, 2);
    out.push_str(",\n  \"origin\": ");
    escape_json_string(&record.origin, &mut out);
    out.push_str(",\n  \"addedAt\": ");
    escape_json_string(&record.added_at, &mut out);
    out.push_str("\n}\n");
    out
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

#[derive(Debug, Clone)]
pub struct StoredServer {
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
    fn from_json(value: &serde_json::Value) -> Option<Self> {
        let str_vec = |key: &str| -> Option<Vec<String>> {
            let mut out = Vec::new();
            for item in value[key].as_array()? {
                out.push(item.as_str()?.to_string());
            }
            Some(out)
        };
        let str_map = |key: &str| -> Option<BTreeMap<String, String>> {
            let obj = value[key].as_object()?;
            let mut map = BTreeMap::new();
            for (k, v) in obj {
                map.insert(k.clone(), v.as_str()?.to_string());
            }
            Some(map)
        };
        Some(Self {
            name: value["name"].as_str()?.to_string(),
            transport: value["transport"].as_str()?.to_string(),
            command: value["command"].as_str().map(|s| s.to_string()),
            args: str_vec("args")?,
            env: str_map("env")?,
            url: value["url"].as_str().map(|s| s.to_string()),
            headers: str_map("headers")?,
            secrets: str_vec("secrets")?,
            local_paths: str_vec("localPaths")?,
            origin: value["origin"].as_str()?.to_string(),
            added_at: value["addedAt"].as_str()?.to_string(),
        })
    }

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
            let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
                AppError::Message(format!(
                    "资源库 MCP 服务文件损坏（{}）：{e}",
                    path.display()
                ))
            })?;
            if let Some(server) = StoredServer::from_json(&value) {
                out.push(server);
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn find_stored<'a>(stored: &'a [StoredServer], name: &str) -> Option<&'a StoredServer> {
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
        }
    }
    Ok(out)
}

pub fn write_local_file(data_dir: &Path, local: &LocalFile) -> AppResult<()> {
    let mut servers = serde_json::Map::new();
    for (name, paths) in &local.servers {
        let mut lp = serde_json::Map::new();
        for (k, v) in paths {
            lp.insert(k.clone(), serde_json::Value::String(v.clone()));
        }
        let origins = local.origins.get(name).cloned().unwrap_or_default();
        let mut entry = serde_json::Map::new();
        entry.insert("localPaths".into(), serde_json::Value::Object(lp));
        entry.insert("origins".into(), serde_json::Value::Array(origins));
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
            added_at: chrono::Utc::now().to_rfc3339(),
        };
        let file = servers_dir(&data_dir).join(format!("{}.json", encode_filename(&prepared.name)));
        atomic_write_str(&file, &serialize_server_file(&record))?;
        Ok(())
    })();
    if let Err(err) = result {
        for key in &written_keys {
            let _ = service.secrets.delete(key);
        }
        return Err(err);
    }
    Ok(())
}

// ── 扫描 ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSource {
    pub harness_id: String,
    pub harness_name: String,
    pub config_path: String,
}

#[derive(Debug, Clone)]
pub struct ScanCandidate {
    pub id: String,
    pub name: String,
    pub prepared: PreparedServer,
    pub sources: Vec<ScanSource>,
    /// absent / same / conflict
    pub library: String,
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
    let (grouped, warnings) = service.mcp().scan_mcp_servers(&agents)?;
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
    let stored = list_stored_servers(&service.data_dir()).unwrap_or_default();
    let secrets = service.secrets.clone();
    let local = read_local_file(&service.data_dir()).unwrap_or_default();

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
            let library = library_status(&stored, &prepared, &secrets, &local);
            candidates.push(ScanCandidate {
                id,
                name: name.clone(),
                prepared,
                sources,
                library,
            });
        }
    }
    candidates.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok((candidates, warnings))
}

/// 比较候选与资源库同名服务：可分享部分 + 密钥真实值 + 本机路径真实值都相同 → same。
fn library_status(
    stored: &[StoredServer],
    prepared: &PreparedServer,
    secrets: &std::sync::Arc<dyn crate::sync::secrets::SecretStore>,
    local: &LocalFile,
) -> String {
    let Some(existing) = find_stored(stored, &prepared.name) else {
        return "absent".into();
    };
    let existing_prepared = existing.to_prepared();
    if !shareable_eq(&existing_prepared, prepared) {
        return "conflict".into();
    }
    // 密钥真实值比较
    for (path, value) in &prepared.secret_values {
        let key = format!("mcp:{}:{}", existing.name, path);
        match secrets.get(&key) {
            Ok(Some(stored_value)) if &stored_value == value => {}
            _ => return "conflict".into(),
        }
    }
    // 本机路径真实值比较
    let stored_local = local.servers.get(&existing.name);
    for (path, value) in &prepared.local_values {
        match stored_local.and_then(|m| m.get(path)) {
            Some(stored_value) if stored_value == value => {}
            _ => return "conflict".into(),
        }
    }
    "same".into()
}

pub fn candidate_json(candidate: &ScanCandidate) -> serde_json::Value {
    serde_json::json!({
        "id": candidate.id,
        "name": candidate.name,
        "transport": candidate.prepared.transport,
        "command": candidate.prepared.command,
        "args": candidate.prepared.args,
        "env": candidate.prepared.env,
        "url": candidate.prepared.url,
        "headers": candidate.prepared.headers,
        "secrets": candidate.prepared.secrets,
        "localPaths": candidate.prepared.local_paths,
        "sources": candidate.sources,
        "library": candidate.library,
    })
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
        if let Some(existing) = find_stored(&stored, &target_name) {
            // 资源库已有同名：same → unchanged；conflict → 整条拒绝
            let mut probe = candidate.prepared.clone();
            probe.name = target_name.clone();
            let status = {
                let existing_prepared = existing.to_prepared();
                if !shareable_eq(&existing_prepared, &probe) {
                    "conflict"
                } else {
                    let mut same = true;
                    for (path, value) in &probe.secret_values {
                        let key = format!("mcp:{}:{}", existing.name, path);
                        match secrets.get(&key) {
                            Ok(Some(v)) if &v == value => {}
                            _ => {
                                same = false;
                                break;
                            }
                        }
                    }
                    if same {
                        let stored_local = local.servers.get(&existing.name);
                        for (path, value) in &probe.local_values {
                            match stored_local.and_then(|m| m.get(path)) {
                                Some(v) if v == value => {}
                                _ => {
                                    same = false;
                                    break;
                                }
                            }
                        }
                    }
                    if same {
                        "same"
                    } else {
                        "conflict"
                    }
                }
            };
            if status == "conflict" {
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
        if let Some(existing) = find_stored(&stored, &input.name) {
            let existing_prepared = existing.to_prepared();
            let mut same = shareable_eq(&existing_prepared, &prepared);
            if same {
                for (path, value) in &prepared.secret_values {
                    let key = format!("mcp:{}:{}", existing.name, path);
                    match secrets.get(&key) {
                        Ok(Some(v)) if &v == value => {}
                        _ => {
                            same = false;
                            break;
                        }
                    }
                }
            }
            if same {
                let stored_local = local.servers.get(&existing.name);
                for (path, value) in &prepared.local_values {
                    match stored_local.and_then(|m| m.get(path)) {
                        Some(v) if v == value => {}
                        _ => {
                            same = false;
                            break;
                        }
                    }
                }
            }
            if !same {
                return Err(AppError::Message(format!(
                    "资源库中已有名为 {} 的 MCP 服务且配置不同",
                    input.name
                )));
            }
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
