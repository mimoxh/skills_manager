//! MCP 配置文件的格式保留编辑：读、写、删、预览，按工具的方言走 json_edit / toml_edit。

use crate::{
    error::{AppError, AppResult},
    json_edit::{self, Node},
    mcp_dialect::{Body, Dialect, JsonShape, Sse, OPENCODE, OPENCODE_V2},
    mcp_refs::{self, RefStyle},
    models::{McpServerConfig, McpTransport},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedMcpEntry {
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
}

/// 配置文件里的一个 MCP 条目。
pub struct Entry {
    /// 引用已统一成 `${NAME}`；`disabled` 是它在工具里的停用状态。
    pub config: McpServerConfig,
    /// 条目里有、但导入资源库后不会保留的字段名。
    pub dropped: Vec<String>,
    /// 本程序不支持的传输方式。
    pub unsupported: Option<String>,
}

/// 配置里的引用统一成资源库形式 `${NAME}`：env/headers 认整值写法，command/args/url 不认。
pub fn library_form(config: &McpServerConfig) -> McpServerConfig {
    let mut out = config.clone();
    if let Some(command) = &mut out.command {
        *command = mcp_refs::library_form(command, false);
    }
    for arg in &mut out.args {
        *arg = mcp_refs::library_form(arg, false);
    }
    if let Some(url) = &mut out.url {
        *url = mcp_refs::library_form(url, false);
    }
    for value in out.env.values_mut() {
        *value = mcp_refs::library_form(value, true);
    }
    for value in out.headers.values_mut() {
        *value = mcp_refs::library_form(value, true);
    }
    out
}

fn strip_bom(text: &str) -> (&str, &str) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    }
}

fn json_section<'a>(root: &'a Value, shape: &JsonShape) -> Option<&'a Value> {
    let mut current = root;
    for key in shape.section {
        current = current.get(*key)?;
    }
    Some(current)
}

fn transport_of(
    entry: &serde_json::Map<String, Value>,
    unsupported: &mut Option<String>,
) -> Option<McpTransport> {
    let kind = entry
        .get("type")
        .or_else(|| entry.get("transport"))
        .and_then(Value::as_str)
        .map(str::to_lowercase);
    match kind.as_deref() {
        Some("stdio") | Some("local") => Some(McpTransport::Stdio),
        Some("sse") => Some(McpTransport::Sse),
        Some("http")
        | Some("streamable-http")
        | Some("streamablehttp")
        | Some("streamable_http")
        | Some("remote") => Some(McpTransport::Http),
        Some(other) => {
            *unsupported = Some(other.to_string());
            Some(McpTransport::Http)
        }
        None => None,
    }
}

fn canonicalize_config(config: &mut McpServerConfig, dialect: &Dialect) {
    let launch = dialect.refs.launch;
    if let Some(command) = &mut config.command {
        *command = mcp_refs::canonical(command, launch);
    }
    for arg in &mut config.args {
        *arg = mcp_refs::canonical(arg, launch);
    }
    if let Some(url) = &mut config.url {
        *url = mcp_refs::canonical(url, launch);
    }
    for value in config.env.values_mut() {
        *value = mcp_refs::canonical(value, dialect.refs.env);
    }
    for value in config.headers.values_mut() {
        *value = mcp_refs::canonical(value, dialect.refs.headers);
    }
}

/// 读取一个 JSON 条目对象；dropped / unsupported 顺带填出。
fn read_json_object(
    shape: &JsonShape,
    object: &serde_json::Map<String, Value>,
    name: &str,
) -> Entry {
    let mut dropped = Vec::new();
    let mut unsupported = None;
    let mut transport = transport_of(object, &mut unsupported);
    if transport.is_none() {
        transport = Some(if object.get("url").is_some() {
            McpTransport::Http
        } else {
            McpTransport::Stdio
        });
    }
    let transport = transport.expect("已填");

    let string_list = |key: &str, dropped_prefix: &mut Vec<String>| -> Vec<String> {
        match object.get(key) {
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                let mut bad = false;
                for item in items {
                    match item.as_str() {
                        Some(text) => out.push(text.to_string()),
                        None => bad = true,
                    }
                }
                if bad {
                    dropped_prefix.push(key.to_string());
                }
                out
            }
            Some(Value::String(text)) => vec![text.clone()],
            _ => Vec::new(),
        }
    };
    let string_map =
        |key: &str, dropped: &mut Vec<String>| -> std::collections::HashMap<String, String> {
            let mut out = std::collections::HashMap::new();
            if let Some(Value::Object(map)) = object.get(key) {
                for (name, value) in map {
                    match value.as_str() {
                        Some(text) => {
                            out.insert(name.clone(), text.to_string());
                        }
                        None => dropped.push(format!("{key}.{name}")),
                    }
                }
            }
            out
        };

    let mut command = None;
    let mut args = Vec::new();
    let mut arg_drop = Vec::new();
    match object.get("command") {
        Some(Value::Array(items)) => {
            let mut list = Vec::new();
            let mut bad = false;
            for item in items {
                match item.as_str() {
                    Some(text) => list.push(text.to_string()),
                    None => bad = true,
                }
            }
            if bad {
                arg_drop.push("command".to_string());
            }
            if !list.is_empty() {
                command = Some(list.remove(0));
                args = list;
            }
        }
        Some(Value::String(text)) => command = Some(text.clone()),
        _ => {}
    }
    if !shape.joined {
        args = string_list("args", &mut arg_drop);
    } else if object.get("command").is_none() {
        args = string_list("args", &mut arg_drop);
    }
    dropped.extend(arg_drop.clone());
    let mut env_drop = Vec::new();
    let env = string_map(shape.env, &mut env_drop);
    let mut header_drop = Vec::new();
    let headers = match shape.headers {
        Ok(key) => string_map(key, &mut header_drop),
        Err(_) => std::collections::HashMap::new(),
    };
    dropped.extend(env_drop);
    dropped.extend(header_drop);
    let url = object
        .get(shape.url)
        .and_then(Value::as_str)
        .or_else(|| {
            shape
                .url_alias
                .and_then(|alias| object.get(alias))
                .and_then(Value::as_str)
        })
        .map(str::to_string);

    let mut known: Vec<&str> = vec!["type", "transport", "command", "args", shape.env, shape.url];
    if let Some(alias) = shape.url_alias {
        known.push(alias);
    }
    if let Ok(key) = shape.headers {
        known.push(key);
    }
    known.push("disabled");
    known.push("enabled");
    for key in object.keys() {
        if !known.contains(&key.as_str()) && !dropped.iter().any(|drop| drop == key) {
            dropped.push(key.clone());
        }
    }

    let disabled = match shape.disabled {
        Some((key, value)) => object.get(key).and_then(Value::as_bool) == Some(value),
        None => false,
    };
    Entry {
        config: McpServerConfig {
            name: name.to_string(),
            transport,
            command,
            args,
            env,
            url,
            headers,
            disabled,
            timeout_sec: None,
        },
        dropped,
        unsupported,
    }
}

fn read_json_entries(
    dialect: &'static Dialect,
    text: &str,
) -> Result<Vec<(String, Entry)>, String> {
    let (_, body) = strip_bom(text);
    if body.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root = json_edit::parse(body)?;
    let Body::Json(shape) = &dialect.body else {
        return Err("不是 JSON 方言".to_string());
    };
    let mut entries: Vec<(String, Entry)> = Vec::new();
    let mut push_object = |name: &str, value: &Value, shape: &JsonShape| {
        if let Value::Object(object) = value {
            let mut entry = read_json_object(shape, object, name);
            canonicalize_config(&mut entry.config, dialect);
            if !entries.iter().any(|(existing, _)| existing == name) {
                entries.push((name.to_string(), entry));
            }
        }
    };
    if std::ptr::eq(dialect, &OPENCODE) || std::ptr::eq(dialect, &OPENCODE_V2) {
        // OpenCode：V2 的 mcp.servers 与 V1 的 mcp.<name> 都读，V2 优先。
        let v2_shape = match &OPENCODE_V2.body {
            Body::Json(shape) => shape,
            _ => unreachable!(),
        };
        if let Some(servers) = root.get("mcp").and_then(|mcp| mcp.get("servers")) {
            if let Value::Object(map) = servers {
                for (name, value) in map {
                    push_object(name, value, v2_shape);
                }
            }
        }
        let v1_shape = match &OPENCODE.body {
            Body::Json(shape) => shape,
            _ => unreachable!(),
        };
        if let Some(Value::Object(map)) = root.get("mcp") {
            for (name, value) in map {
                if name == "servers" || name == "timeout" {
                    // servers / timeout 只有在带 type 字符串时才算 V1 条目
                    let is_entry = value.get("type").and_then(Value::as_str).is_some();
                    if !is_entry {
                        continue;
                    }
                }
                let looks_entry = value.is_object()
                    && (value.get("type").is_some()
                        || value.get("command").is_some()
                        || value.get("url").is_some());
                if looks_entry {
                    push_object(name, value, v1_shape);
                }
            }
        }
        return Ok(entries);
    }
    if let Some(section) = json_section(&root, shape) {
        if let Value::Object(map) = section {
            for (name, value) in map {
                push_object(name, value, shape);
            }
        }
    }
    Ok(entries)
}

pub fn read_all(dialect: &'static Dialect, text: &str) -> Result<Vec<Entry>, String> {
    if matches!(dialect.body, Body::Codex) {
        let (_, body) = strip_bom(text);
        return crate::mcp_codex_toml::read_all(body);
    }
    Ok(read_json_entries(dialect, text)?
        .into_iter()
        .map(|(_, entry)| entry)
        .collect())
}

pub fn read(dialect: &'static Dialect, text: &str, name: &str) -> Result<Option<Entry>, String> {
    if matches!(dialect.body, Body::Codex) {
        let (_, body) = strip_bom(text);
        return crate::mcp_codex_toml::read(body, name);
    }
    let entries = read_json_entries(dialect, text)?;
    for (entry_name, entry) in entries {
        if entry_name == name {
            return Ok(Some(entry));
        }
    }
    let (_, body) = strip_bom(text);
    if !body.trim().is_empty() {
        // 条目存在但不是对象：报错
        let root = json_edit::parse(body)?;
        if let Body::Json(shape) = &dialect.body {
            if let Some(section) = json_section(&root, shape) {
                if let Some(value) = section.get(name) {
                    if !value.is_object() {
                        return Err(format!("MCP 条目 {name} 不是 JSON 对象"));
                    }
                }
            }
        }
    }
    Ok(None)
}

// ── 规范化 ─────────────────────────────────────────────────────────

/// 用来比对与算指纹的条目，不含停用状态等用户字段。
pub fn normalized(dialect: &'static Dialect, config: &McpServerConfig) -> NormalizedMcpEntry {
    let transport = match config.transport {
        McpTransport::Stdio => "stdio",
        McpTransport::Http => "http",
        McpTransport::Sse => match dialect.sse {
            Sse::Same => "http",
            _ => "sse",
        },
    };
    NormalizedMcpEntry {
        transport: transport.to_string(),
        command: config.command.clone(),
        args: config.args.clone(),
        env: config.env.clone().into_iter().collect(),
        url: config.url.clone(),
        headers: config.headers.clone().into_iter().collect(),
    }
}

fn normalized_of_read(dialect: &'static Dialect, entry: &Entry) -> NormalizedMcpEntry {
    normalized(dialect, &entry.config)
}

/// 这个目标为什么不能写这个服务（SSE、请求头）；可以写时为 None。
pub fn refusal(dialect: &'static Dialect, text: &str, config: &McpServerConfig) -> Option<String> {
    let effective = crate::mcp_dialect::effective(dialect, text);
    if config.transport == McpTransport::Sse {
        if let Sse::No(reason) = effective.sse {
            return Some(reason.to_string());
        }
    }
    if !config.headers.is_empty() {
        if let Body::Json(shape) = &effective.body {
            if let Err(reason) = shape.headers {
                return Some(reason.to_string());
            }
        }
    }
    None
}

// ── 写入：JSON 方言 ────────────────────────────────────────────────

/// 条目中程序拥有的成员，按键序 type, command, args, env / type, url, headers。
/// 空的 args/env/headers 不在列表里；for_create 为真时补 always 里的空键并附 on_create。
/// for_render 为真时引用写不出就用库存形式，不报错。
fn owned_members(
    shape: &JsonShape,
    refs: &crate::mcp_dialect::RefSupport,
    config: &McpServerConfig,
    for_create: bool,
    for_render: bool,
) -> Result<Vec<(String, Node)>, String> {
    let express =
        |value: &str, style: RefStyle, bare: bool, field: &str| -> Result<String, String> {
            match mcp_refs::express(value, style, bare) {
                Some(text) => Ok(text),
                None if for_render => Ok(value.to_string()),
                None => Err(format!("{field} 里的环境变量引用不能写成这个工具的写法")),
            }
        };
    let string_map = |map: &std::collections::HashMap<String, String>,
                      style: RefStyle,
                      group: &str|
     -> Result<Vec<(String, Node)>, String> {
        let sorted: BTreeMap<_, _> = map.iter().collect();
        let mut entries = Vec::new();
        for (key, value) in sorted {
            entries.push((
                key.clone(),
                Node::String(express(value, style, true, &format!("{group}.{key}"))?),
            ));
        }
        Ok(entries)
    };
    let mut out: Vec<(String, Node)> = Vec::new();
    match config.transport {
        McpTransport::Stdio => {
            if let Some(kind) = &shape.kind {
                if let Some(stdio) = kind.stdio {
                    out.push((kind.key.to_string(), Node::String(stdio.to_string())));
                }
            }
            let mut args = Vec::new();
            for (index, arg) in config.args.iter().enumerate() {
                args.push(Node::String(express(
                    arg,
                    refs.launch,
                    false,
                    &format!("args[{index}]"),
                )?));
            }
            if shape.joined {
                let mut joined = Vec::new();
                if let Some(command) = &config.command {
                    joined.push(Node::String(express(
                        command,
                        refs.launch,
                        false,
                        "command",
                    )?));
                }
                joined.extend(args);
                out.push(("command".to_string(), Node::Array(joined)));
            } else {
                if let Some(command) = &config.command {
                    out.push((
                        "command".to_string(),
                        Node::String(express(command, refs.launch, false, "command")?),
                    ));
                }
                if !config.args.is_empty() || (for_create && shape.always.contains(&"args")) {
                    out.push(("args".to_string(), Node::Array(args)));
                }
            }
            if !config.env.is_empty() || (for_create && shape.always.contains(&shape.env)) {
                out.push((
                    shape.env.to_string(),
                    Node::Object(string_map(&config.env, refs.env, shape.env)?),
                ));
            }
        }
        McpTransport::Http | McpTransport::Sse => {
            if let Some(kind) = &shape.kind {
                let word = match config.transport {
                    McpTransport::Http => kind.http,
                    McpTransport::Sse => kind.sse,
                    McpTransport::Stdio => unreachable!(),
                };
                if let Some(word) = word {
                    out.push((kind.key.to_string(), Node::String(word.to_string())));
                }
            }
            if let Some(url) = &config.url {
                out.push((
                    shape.url.to_string(),
                    Node::String(express(url, refs.launch, false, "url")?),
                ));
            }
            if let Ok(key) = shape.headers {
                if !config.headers.is_empty() {
                    out.push((
                        key.to_string(),
                        Node::Object(string_map(&config.headers, refs.headers, key)?),
                    ));
                }
            }
        }
    }
    if for_create {
        for (key, value) in shape.on_create {
            out.push((key.to_string(), Node::Bool(*value)));
        }
    }
    Ok(out)
}

/// OpenCode 新条目的落点与已有条目的位置。
fn opencode_paths(text: &str, name: &str) -> (Vec<&'static str>, Option<Vec<String>>) {
    // 返回 (新条目所在 section, 已有条目路径)
    let (_, body) = strip_bom(text);
    let root = json_edit::parse(body).unwrap_or(Value::Null);
    let servers_is_object = root
        .get("mcp")
        .and_then(|mcp| mcp.get("servers"))
        .is_some_and(Value::is_object);
    let mut existing = None;
    if servers_is_object {
        if root["mcp"]["servers"].get(name).is_some() {
            existing = Some(vec![
                "mcp".to_string(),
                "servers".to_string(),
                name.to_string(),
            ]);
        }
    }
    if existing.is_none() {
        if let Some(value) = root.get("mcp").and_then(|mcp| mcp.get(name)) {
            if value.is_object() {
                existing = Some(vec!["mcp".to_string(), name.to_string()]);
            }
        }
    }
    let section = if servers_is_object {
        vec!["mcp", "servers"]
    } else {
        vec!["mcp"]
    };
    (section, existing)
}

/// 更新已有 JSON 条目：去掉另一侧的键与不在拥有列表里的键，剩下的逐个 set。
fn update_json_entry(
    text: &str,
    entry_path: &[String],
    shape: &JsonShape,
    refs: &crate::mcp_dialect::RefSupport,
    config: &McpServerConfig,
) -> Result<String, String> {
    let owned = owned_members(shape, refs, config, false, false)?;
    let mut out = text.to_string();
    let at = |key: &str| -> Vec<String> {
        let mut path: Vec<String> = entry_path.to_vec();
        path.push(key.to_string());
        path
    };
    let remove_key = |text: &str, key: &str| -> Result<String, String> {
        let path = at(key);
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        json_edit::remove(text, &refs)
    };
    let entry_value = |text: &str| -> Value {
        let (_, body) = strip_bom(text);
        let root = json_edit::parse(body).unwrap_or(Value::Null);
        let mut current = &root;
        for part in entry_path {
            match current.get(part) {
                Some(next) => current = next,
                None => return Value::Null,
            }
        }
        current.clone()
    };

    // 传输方式是否切换（决定清不清 cwd/envFile/oauth/headersHelper 这些非拥有键）
    let before = entry_value(&out);
    let mut unsupported = None;
    let previous = before
        .as_object()
        .and_then(|object| transport_of(object, &mut unsupported));
    let was_remote = matches!(previous, Some(McpTransport::Http) | Some(McpTransport::Sse))
        || (previous.is_none() && before.get("url").is_some());
    let is_remote = config.transport != McpTransport::Stdio;
    let switched = previous.is_some() && was_remote != is_remote;

    // 两侧拥有的键（全集）：kind 键、command、args、env 键、url、alias、headers 键
    let mut owned_keys: Vec<&str> = vec!["command", "args", shape.env, shape.url];
    if let Some(alias) = shape.url_alias {
        owned_keys.push(alias);
    }
    if let Ok(key) = shape.headers {
        owned_keys.push(key);
    }
    if let Some(kind) = &shape.kind {
        owned_keys.push(kind.key);
    }
    let present: Vec<&str> = owned.iter().map(|(key, _)| key.as_str()).collect();
    for key in &owned_keys {
        if !present.contains(key) {
            // remote 的 url/alias 交给写入逻辑处理（写到文件里已有的那个键）
            if is_remote && (*key == shape.url || Some(*key) == shape.url_alias) {
                continue;
            }
            out = remove_key(&out, key)?;
        }
    }
    if switched {
        let extra: &[&str] = if is_remote {
            &["cwd", "envFile"]
        } else {
            &["oauth", "headersHelper"]
        };
        for key in extra {
            out = remove_key(&out, key)?;
        }
    }

    // url 写到文件里已有的 url/alias 键
    for (key, node) in &owned {
        let target = if key == &shape.url {
            match shape.url_alias {
                Some(alias) => {
                    let before = entry_value(&out);
                    if before.get(alias).is_some() && before.get(shape.url).is_none() {
                        alias
                    } else {
                        key
                    }
                }
                None => key,
            }
        } else {
            key
        };
        let path = at(target);
        let refs_path: Vec<&str> = path.iter().map(String::as_str).collect();
        out = json_edit::set(&out, &refs_path, node)?;
        // url 写到哪个键，另一个键就得去掉
        if key == &shape.url {
            if let Some(alias) = shape.url_alias {
                let other = if target == alias { shape.url } else { alias };
                out = remove_key(&out, other)?;
            }
        }
    }
    Ok(out)
}

fn strip_entry_from_doc(root: &mut Value, section: &[&str], name: &str) {
    let mut current = root;
    for key in section {
        let Some(next) = current.get_mut(*key) else {
            return;
        };
        current = next;
    }
    if let Some(object) = current.as_object_mut() {
        object.remove(name);
    }
}

/// 校验：(1) 读回的规范化与配置一致；(2) 删掉条目后新旧文档相同（空 section 当作没有）。
fn validate_json_write(
    dialect: &'static Dialect,
    before: &str,
    after: &str,
    section: &[&str],
    name: &str,
    config: &McpServerConfig,
) -> Result<(), String> {
    let read_back = read(dialect, after, name)?;
    let Some(entry) = read_back else {
        return Err("编辑后找不到 MCP 条目".to_string());
    };
    if normalized_of_read(dialect, &entry) != normalized(dialect, config) {
        return Err("编辑后的 MCP 条目校验不一致".to_string());
    }
    let strip = |text: &str| -> Value {
        let (_, body) = strip_bom(text);
        let mut doc = json_edit::parse(body).unwrap_or(Value::Null);
        if std::ptr::eq(dialect, &OPENCODE) || std::ptr::eq(dialect, &OPENCODE_V2) {
            strip_entry_from_doc(&mut doc, &["mcp", "servers"], name);
            strip_entry_from_doc(&mut doc, &["mcp"], name);
            // 空 section 当作没有
            if let Some(mcp) = doc.get_mut("mcp") {
                if let Some(servers) = mcp.get_mut("servers") {
                    if servers.as_object().is_some_and(serde_json::Map::is_empty) {
                        mcp.as_object_mut().map(|m| m.remove("servers"));
                    }
                }
                if mcp.as_object().is_some_and(serde_json::Map::is_empty) {
                    doc.as_object_mut().map(|m| m.remove("mcp"));
                }
            }
            return doc;
        }
        strip_entry_from_doc(&mut doc, section, name);
        // 空 section 当作没有（逐层）
        if section.len() == 2 {
            if let Some(parent) = doc.get_mut(section[0]) {
                let empty = parent
                    .get(section[1])
                    .and_then(Value::as_object)
                    .is_some_and(serde_json::Map::is_empty);
                if empty {
                    parent.as_object_mut().map(|p| p.remove(section[1]));
                }
            }
        }
        if let Some(first) = doc.get(section[0]) {
            if first.as_object().is_some_and(serde_json::Map::is_empty) {
                doc.as_object_mut().map(|m| m.remove(section[0]));
            }
        }
        doc
    };
    if strip(before) != strip(after) {
        return Err("编辑影响了条目以外的内容".to_string());
    }
    Ok(())
}

fn upsert_json(
    dialect: &'static Dialect,
    text: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let (bom, body) = strip_bom(text);
    let effective = crate::mcp_dialect::effective(dialect, body);
    let Body::Json(shape) = &effective.body else {
        return Err("不是 JSON 方言".to_string());
    };
    if let Some(reason) = refusal(dialect, body, config) {
        return Err(reason);
    }

    // OpenCode：已有条目就地编辑；新条目去 mcp.servers（若存在）否则 mcp
    let (section_path, entry_path): (Vec<String>, Option<Vec<String>>) =
        if std::ptr::eq(dialect, &OPENCODE) {
            let (section, existing) = opencode_paths(body, name);
            (section.iter().map(|s| s.to_string()).collect(), existing)
        } else {
            let section: Vec<String> = shape.section.iter().map(|s| s.to_string()).collect();
            let exists = read(dialect, body, name)?.is_some();
            let mut entry = section.clone();
            entry.push(name.to_string());
            (section, exists.then_some(entry))
        };

    let out = if let Some(entry_path) = entry_path {
        update_json_entry(body, &entry_path, shape, &dialect.refs, config)?
    } else {
        let node = Node::Object(owned_members(shape, &dialect.refs, config, true, false)?);
        let mut path: Vec<&str> = section_path.iter().map(String::as_str).collect();
        path.push(name);
        json_edit::set(body, &path, &node)?
    };
    let result = format!("{bom}{out}");
    validate_json_write(dialect, text, &result, &shape.section, name, config)?;
    Ok(result)
}

fn remove_json(dialect: &'static Dialect, text: &str, name: &str) -> Result<String, String> {
    let (bom, body) = strip_bom(text);
    if body.trim().is_empty() {
        return Ok(text.to_string());
    }
    let mut out = body.to_string();
    if std::ptr::eq(dialect, &OPENCODE) || std::ptr::eq(dialect, &OPENCODE_V2) {
        let (_, existing) = opencode_paths(body, name);
        if let Some(path) = existing {
            let refs: Vec<&str> = path.iter().map(String::as_str).collect();
            out = json_edit::remove(&out, &refs)?;
        }
    } else if let Body::Json(shape) = &dialect.body {
        let mut path: Vec<&str> = shape.section.to_vec();
        path.push(name);
        out = json_edit::remove(&out, &path)?;
    }
    Ok(format!("{bom}{out}"))
}

// ── 公开 API ───────────────────────────────────────────────────────

/// 按方言插入或替换一个 MCP 条目，保留文件其他内容。
pub fn upsert(
    dialect: &'static Dialect,
    text: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let config = &library_form(config);
    match dialect.body {
        Body::Codex => {
            let (bom, body) = strip_bom(text);
            if let Some(reason) = refusal(dialect, body, config) {
                return Err(reason);
            }
            crate::mcp_codex_toml::upsert(body, name, config).map(|out| format!("{bom}{out}"))
        }
        Body::Json(_) => upsert_json(dialect, text, name, config),
    }
}

/// 按方言删除一个 MCP 条目。
pub fn remove(dialect: &'static Dialect, text: &str, name: &str) -> Result<String, String> {
    match dialect.body {
        Body::Codex => {
            let (bom, body) = strip_bom(text);
            crate::mcp_codex_toml::remove(body, name).map(|out| format!("{bom}{out}"))
        }
        Body::Json(_) => remove_json(dialect, text, name),
    }
}

/// 预览里的条目文本；只传已遮盖的配置。引用写不出时按库存形式 `${NAME}` 显示。
pub fn render(
    dialect: &'static Dialect,
    name: &str,
    config: &McpServerConfig,
) -> AppResult<String> {
    let config = &library_form(config);
    match &dialect.body {
        Body::Codex => Ok(crate::mcp_codex_toml::render(name, config)),
        Body::Json(shape) => {
            let members = owned_members(shape, &dialect.refs, config, true, true)
                .map_err(AppError::Message)?;
            let node = Node::Object(members);
            let rendered = crate::json_edit::set("", &[name], &node).map_err(AppError::Message)?;
            // set 产出 {"name": {...}} 文档；预览要的是 `"name": {...}` 成员文本
            Ok(extract_member_text(&rendered, name).unwrap_or(rendered))
        }
    }
}

/// 从 `{"name": …}` 文档里取出 `"name": …` 成员文本。
fn extract_member_text(text: &str, name: &str) -> Option<String> {
    let key = serde_json::to_string(name).ok()?;
    let start = text.find(&key)?;
    let mut end = text.len();
    // 去掉结尾的右括号与换行：文档结构是 {\n  "name": …\n}\n
    let trimmed = text.trim_end();
    if trimmed.ends_with('}') {
        end = trimmed.len() - 1;
    }
    let member = text[start..end].trim_end().trim_end_matches(',').trim_end();
    Some(member.to_string())
}

/// 读回 [`render`] 写出的条目文本。
pub fn read_rendered(
    dialect: &'static Dialect,
    entry: &str,
    name: &str,
) -> Result<Option<Entry>, String> {
    if matches!(dialect.body, Body::Codex) {
        return read(dialect, entry, name);
    }
    if let Body::Json(shape) = &dialect.body {
        let section = shape.section;
        let mut wrapped = format!("{{{entry}}}");
        for key in section.iter().rev() {
            wrapped = format!("{{\"{key}\":{wrapped}}}");
        }
        return read(dialect, &wrapped, name);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_dialect::{CLAUDE, CODEX, GENERIC, OPENCODE, TRAE};

    fn config_stdio() -> McpServerConfig {
        McpServerConfig {
            name: "s".to_string(),
            transport: McpTransport::Stdio,
            command: Some("npx".to_string()),
            args: vec!["-y".to_string(), "s-mcp@2".to_string()],
            env: [("KEY".to_string(), "value".to_string())]
                .into_iter()
                .collect(),
            url: None,
            headers: Default::default(),
            disabled: false,
            timeout_sec: None,
        }
    }

    fn config_http() -> McpServerConfig {
        McpServerConfig {
            name: "s".to_string(),
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            env: Default::default(),
            url: Some("https://a.example/mcp".to_string()),
            headers: [("X-Key".to_string(), "v".to_string())]
                .into_iter()
                .collect(),
            disabled: false,
            timeout_sec: None,
        }
    }

    /// 更新保留用户字段与条目内注释：before → after 整体文本。
    /// 每个方言一张表（注释场景共用 claude，因为注释处理在 json_edit 层与方言无关）。
    #[test]
    fn updates_keep_user_fields_exact_texts() {
        let cases: [(&crate::mcp_dialect::Dialect, &str, &str); 4] = [
            (
                &CLAUDE,
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@1\"],\n      \"env\": {},\n      \"timeout\": 600000,\n      \"alwaysLoad\": true\n    }\n  }\n}",
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@2\"],\n      \"env\": {\n        \"KEY\": \"value\"\n      },\n      \"timeout\": 600000,\n      \"alwaysLoad\": true\n    }\n  }\n}",
            ),
            (
                &OPENCODE,
                "{\n  \"mcp\": {\n    \"s\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"s-mcp@1\"],\n      \"enabled\": false, // 用户停用\n      \"timeout\": 90000\n    }\n  }\n}",
                "{\n  \"mcp\": {\n    \"s\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"s-mcp@2\"],\n      \"enabled\": false, // 用户停用\n      \"timeout\": 90000,\n      \"environment\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}",
            ),
            (
                &OPENCODE,
                "{\n  \"mcp\": {\n    \"servers\": {\n      \"s\": {\n        \"type\": \"local\",\n        \"command\": [\"npx\", \"-y\", \"s-mcp@1\"],\n        \"disabled\": true\n      }\n    }\n  }\n}",
                "{\n  \"mcp\": {\n    \"servers\": {\n      \"s\": {\n        \"type\": \"local\",\n        \"command\": [\"npx\", \"-y\", \"s-mcp@2\"],\n        \"disabled\": true,\n        \"environment\": {\n          \"KEY\": \"value\"\n        }\n      }\n    }\n  }\n}",
            ),
            (
                &TRAE,
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@1\"],\n      \"disabled\": true\n    }\n  }\n}",
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@2\"],\n      \"disabled\": true,\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}",
            ),
        ];
        for (dialect, before, after) in cases {
            assert_eq!(
                upsert(dialect, before, "s", &config_stdio()).as_deref(),
                Ok(after),
                "{} 更新",
                dialect.name
            );
            // 幂等
            assert_eq!(
                upsert(dialect, after, "s", &config_stdio()).as_deref(),
                Ok(after),
                "{} 幂等",
                dialect.name
            );
        }
    }

    /// 条目内的注释：键上方、键行尾、数组元素之间，更新后一字不动。
    #[test]
    fn update_keeps_comments_inside_entry_exact_text() {
        let before = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      // 启动命令\n      \"command\": \"npx\", // 用 npx 跑\n      \"args\": [\n        \"-y\",\n        // 版本\n        \"s-mcp@1\"\n      ],\n      \"env\": {}\n    }\n  }\n}";
        let after = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      // 启动命令\n      \"command\": \"npx\", // 用 npx 跑\n      \"args\": [\n        \"-y\",\n        // 版本\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}";
        assert_eq!(
            upsert(&CLAUDE, before, "s", &config_stdio()).as_deref(),
            Ok(after)
        );
    }

    /// 传输方式往返切换：另一侧的键清掉，用户字段留着。
    #[test]
    fn transport_switch_both_directions_exact_texts() {
        let stdio_before = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [],\n      \"env\": {},\n      \"timeout\": 5\n    }\n  }\n}";
        let http_after = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"http\",\n      \"timeout\": 5,\n      \"url\": \"https://a.example/mcp\",\n      \"headers\": {\n        \"X-Key\": \"v\"\n      }\n    }\n  }\n}";
        let back = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"timeout\": 5,\n      \"command\": \"npx\",\n      \"args\": [\n        \"-y\",\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}";
        let to_http = upsert(&CLAUDE, stdio_before, "s", &config_http()).unwrap();
        assert_eq!(to_http, http_after, "stdio → http");
        assert_eq!(
            upsert(&CLAUDE, &to_http, "s", &config_stdio()).as_deref(),
            Ok(back),
            "http → stdio"
        );
    }

    /// 新条目进已有 section：整体文本。
    #[test]
    fn new_entry_in_existing_section_exact_text() {
        let before =
            "{\n  \"mcpServers\": {\n    \"a\": {\"type\": \"stdio\", \"command\": \"x\"}\n  }\n}";
        let after = "{\n  \"mcpServers\": {\n    \"a\": {\"type\": \"stdio\", \"command\": \"x\"},\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\n        \"-y\",\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}";
        assert_eq!(
            upsert(&CLAUDE, before, "s", &config_stdio()).as_deref(),
            Ok(after)
        );
    }

    /// 资源库里的各种引用写法：写成工具的写法，读回都是 ${TOKEN}。
    #[test]
    fn reference_notations_from_the_library() {
        for notation in [
            "$TOKEN",
            "%TOKEN%",
            "Bearer $TOKEN",
            "{env:TOKEN}",
            "${env:TOKEN}",
        ] {
            let mut config = config_http();
            config.headers = [("X-Key".to_string(), notation.to_string())]
                .into_iter()
                .collect();
            let claude_value = if notation.starts_with("Bearer ") {
                "Bearer ${TOKEN}"
            } else {
                "${TOKEN}"
            };
            let opencode_value = if notation.starts_with("Bearer ") {
                "Bearer {env:TOKEN}"
            } else {
                "{env:TOKEN}"
            };
            let claude = upsert(&CLAUDE, "", "s", &config).unwrap();
            let expected_claude = format!(
                "{{\n  \"mcpServers\": {{\n    \"s\": {{\n      \"type\": \"http\",\n      \"url\": \"https://a.example/mcp\",\n      \"headers\": {{\n        \"X-Key\": \"{claude_value}\"\n      }}\n    }}\n  }}\n}}\n"
            );
            assert_eq!(claude, expected_claude, "claude {notation}");
            let opencode = upsert(&OPENCODE, "", "s", &config).unwrap();
            let expected_opencode = format!(
                "{{\n  \"mcp\": {{\n    \"s\": {{\n      \"type\": \"remote\",\n      \"url\": \"https://a.example/mcp\",\n      \"headers\": {{\n        \"X-Key\": \"{opencode_value}\"\n      }},\n      \"enabled\": true\n    }}\n  }}\n}}\n"
            );
            assert_eq!(opencode, expected_opencode, "opencode {notation}");
            for (dialect, text) in [(&CLAUDE, claude), (&OPENCODE, opencode)] {
                let entry = read(dialect, &text, "s").unwrap().expect("读回");
                let expected = if notation.starts_with("Bearer ") {
                    "Bearer ${TOKEN}"
                } else {
                    "${TOKEN}"
                };
                assert_eq!(
                    entry.config.headers.get("X-Key").map(String::as_str),
                    Some(expected),
                    "{} 读回 {notation}",
                    dialect.name
                );
            }
        }
    }

    /// 名字里有引号、反斜杠、CJK；文件里用 \u 转义写的名字也能读、改、删。
    #[test]
    fn names_with_escapes_and_cjk() {
        for name in ["a\"b\\c", "文件服务", "ab"] {
            let text = match name {
                "ab" => "{\n  \"mcpServers\": {\n    \"a\\u0062\": {\"type\": \"stdio\", \"command\": \"x\"}\n  }\n}",
                _ => &*format!(
                    "{{\n  \"mcpServers\": {{\n    {}: {{\"type\": \"stdio\", \"command\": \"x\"}}\n  }}\n}}",
                    serde_json::to_string(name).unwrap()
                ),
            };
            let entry = read(&CLAUDE, text, name)
                .unwrap_or_else(|error| panic!("{name} 读取失败：{error}"))
                .unwrap_or_else(|| panic!("{name} 应能读到"));
            assert_eq!(entry.config.name, name);
            let updated = upsert(&CLAUDE, text, name, &config_stdio())
                .unwrap_or_else(|error| panic!("{name} 更新失败：{error}"));
            let entry = read(&CLAUDE, &updated, name)
                .unwrap()
                .unwrap_or_else(|| panic!("{name} 更新后应能读到"));
            assert_eq!(entry.config.args, vec!["-y", "s-mcp@2"]);
            let removed = remove(&CLAUDE, &updated, name).unwrap();
            assert!(
                read(&CLAUDE, &removed, name).unwrap().is_none(),
                "{name} 删除后应读不到"
            );
        }
    }

    #[test]
    fn opencode_v2_read_write() {
        let text = "{\"mcp\":{\"timeout\":{\"startup\":1},\"servers\":{\"docs\":{\"type\":\"remote\",\"url\":\"https://a.example/mcp\",\"disabled\":true}}}}";
        let all = read_all(&OPENCODE, text).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].config.name, "docs");
        assert!(all[0].config.disabled);
        // 新条目写到 servers 下，不带 enabled
        let after = upsert(&OPENCODE, text, "n", &config_http()).unwrap();
        let parsed = json_edit::parse(&after).unwrap();
        let entry = &parsed["mcp"]["servers"]["n"];
        assert!(entry.is_object(), "{after}");
        assert!(entry.get("enabled").is_none(), "{after}");
    }

    #[test]
    fn opencode_v2_refuses_sse_v1_accepts() {
        let v2 = "{\"mcp\":{\"servers\":{}}}";
        let sse = McpServerConfig {
            transport: McpTransport::Sse,
            ..config_http()
        };
        let reason = refusal(&OPENCODE, v2, &sse).expect("V2 应拒绝 SSE");
        assert!(reason.contains("SSE"), "{reason}");
        let v1 = "{\"mcp\":{}}";
        assert!(refusal(&OPENCODE, v1, &sse).is_none());
    }

    #[test]
    fn mixed_file_edits_v1_in_place() {
        let text = "{\n  \"mcp\": {\n    \"old\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"s-mcp@1\"],\n      \"enabled\": true\n    },\n    \"servers\": {}\n  }\n}";
        let after = upsert(&OPENCODE, text, "old", &config_stdio()).unwrap();
        let parsed = json_edit::parse(&after).unwrap();
        assert!(parsed["mcp"]["old"].is_object(), "{after}");
        assert_eq!(parsed["mcp"]["old"]["command"][2], "s-mcp@2");
        // 不会挪进 servers
        assert!(parsed["mcp"]["servers"].get("old").is_none());
    }

    #[test]
    fn bearer_per_dialect() {
        let mut config = config_http();
        config.headers = [("Authorization".to_string(), "Bearer ${T}".to_string())]
            .into_iter()
            .collect();
        let claude = upsert(&CLAUDE, "", "s", &config).unwrap();
        assert!(claude.contains("Bearer ${T}"), "{claude}");
        let opencode = upsert(&OPENCODE, "", "s", &config).unwrap();
        assert!(opencode.contains("Bearer {env:T}"), "{opencode}");
        let codex = upsert(&CODEX, "", "s", &config).unwrap();
        assert!(codex.contains("bearer_token_env_var = \"T\""), "{codex}");
        let trae = upsert(&TRAE, "", "s", &config);
        assert!(trae.is_err(), "trae 应写不出引用");
        for (dialect, text) in [(&CLAUDE, claude), (&OPENCODE, opencode), (&CODEX, codex)] {
            let entry = read(dialect, &text, "s").unwrap().expect("读回");
            assert_eq!(
                entry
                    .config
                    .headers
                    .get("Authorization")
                    .map(String::as_str),
                Some("Bearer ${T}"),
                "{} 读回",
                dialect.name
            );
        }
    }

    /// 从适配器迁移过来的读取行为：streamable-http 是 http；opencode V1 的 enabled=false 是停用；
    /// 没有 type 时按有无 url 推断。
    #[test]
    fn reading_covers_legacy_adapter_cases() {
        let streamable = read(
            &CLAUDE,
            "{\"mcpServers\":{\"a\":{\"type\":\"streamable-http\",\"url\":\"https://x.example/mcp\"}}}",
            "a",
        )
        .unwrap()
        .expect("条目");
        assert_eq!(streamable.config.transport, McpTransport::Http);

        let v1 = read(
            &OPENCODE,
            "{\"mcp\":{\"a\":{\"type\":\"local\",\"command\":[\"x\"],\"enabled\":false}}}",
            "a",
        )
        .unwrap()
        .expect("条目");
        assert!(v1.config.disabled, "V1 enabled=false 是停用");

        let inferred = read(
            &CLAUDE,
            "{\"mcpServers\":{\"a\":{\"command\":\"x\"},\"b\":{\"url\":\"https://x.example/mcp\"}}}",
            "a",
        )
        .unwrap()
        .expect("条目");
        assert_eq!(inferred.config.transport, McpTransport::Stdio);
        let inferred_remote = read(
            &CLAUDE,
            "{\"mcpServers\":{\"a\":{\"command\":\"x\"},\"b\":{\"url\":\"https://x.example/mcp\"}}}",
            "b",
        )
        .unwrap()
        .expect("条目");
        assert_eq!(inferred_remote.config.transport, McpTransport::Http);
    }

    #[test]
    fn bom_and_blank() {
        let bom_json = "\u{feff}{\"mcpServers\":{}}";
        let after = upsert(&CLAUDE, bom_json, "s", &config_stdio()).unwrap();
        assert!(after.starts_with('\u{feff}'), "BOM 保留");
        let blank = upsert(&CLAUDE, "", "s", &config_stdio()).unwrap();
        assert!(read(&CLAUDE, &blank, "s").unwrap().is_some());
        let zero = read_all(&CLAUDE, "").unwrap();
        assert!(zero.is_empty());
        let toml_bom = format!(
            "\u{feff}{}",
            upsert(&CODEX, "", "s", &config_stdio()).unwrap()
        );
        assert!(read(&CODEX, &toml_bom, "s").unwrap().is_some());
    }

    #[test]
    fn ws_unsupported_and_dropped() {
        let text = "{\"mcpServers\":{\"w\":{\"type\":\"ws\",\"url\":\"wss://x\"},\"c\":{\"command\":\"npx\",\"cwd\":\"/tmp\",\"args\":[\"a\",1]}}}";
        let all = read_all(&CLAUDE, text).unwrap();
        let w = all
            .iter()
            .find(|entry| entry.config.name == "w")
            .expect("w");
        assert_eq!(w.unsupported.as_deref(), Some("ws"));
        let c = all
            .iter()
            .find(|entry| entry.config.name == "c")
            .expect("c");
        assert!(c.dropped.contains(&"cwd".to_string()), "{:?}", c.dropped);
        assert!(c.dropped.contains(&"args".to_string()), "{:?}", c.dropped);
    }

    #[test]
    fn remove_then_add_roundtrip_jsonc() {
        let before = "{\n  \"mcpServers\": {\n    // \"old\": {},\n    \"a\": {\"type\": \"stdio\", \"command\": \"x\"} // 行尾\n  }\n}";
        let added = upsert(&CLAUDE, before, "n", &config_stdio()).unwrap();
        let removed = remove(&CLAUDE, &added, "n").unwrap();
        assert_eq!(removed, before);
    }

    #[test]
    fn big_file_only_entry_changes() {
        // 生成 ~200KB 的 .claude.json 风格文本
        let mut text = String::from("{\n  \"numStartups\": 3,\n  \"projects\": {\n");
        for index in 0..400 {
            text.push_str(&format!(
                "    \"/p{index}\": {{\"history\": [{{\"display\": \"{}\", \"timestamp\": 9007199254740993.0000001}}], \"escaped\": \"\\u4e2d\"}},\n",
                "x".repeat(400)
            ));
        }
        text.push_str("    \"/last\": {}\n  },\n  \"mcpServers\": {}\n}\n");
        assert!(text.len() > 150_000);
        let after = upsert(&CLAUDE, &text, "s", &config_stdio()).unwrap();
        let prefix = &text[..1000];
        assert!(after.starts_with(prefix), "前缀不动");
        assert!(after.ends_with("}\n"), "后缀不动");
        assert!(after.contains("9007199254740993.0000001"), "长小数不动");
        assert!(after.contains("\\u4e2d"), "转义不动");
    }

    #[test]
    fn idempotence_all_dialects() {
        for dialect in [&CLAUDE, &OPENCODE, &TRAE, &CODEX, &GENERIC] {
            for config in [config_stdio(), config_http()] {
                if let Ok(once) = upsert(dialect, "", "s", &config) {
                    let twice = upsert(dialect, &once, "s", &config)
                        .unwrap_or_else(|e| panic!("{} 第二次写入失败：{e}", dialect.name));
                    assert_eq!(once, twice, "{} 不是幂等的", dialect.name);
                }
            }
        }
    }
}
