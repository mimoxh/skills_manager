//! MCP 配置文件的格式保留编辑。当前实现 Codex TOML；JSON/JSONC 格式在后续切片加入。

use crate::{
    error::{AppError, AppResult},
    models::{McpServerConfig, McpTransport},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use toml_edit::{Array, Document, Item, Table};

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

fn toml_strings(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(toml::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn toml_string_map(value: Option<&toml::Value>) -> BTreeMap<String, String> {
    value
        .and_then(toml::Value::as_table)
        .map(|values| {
            values
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 读取 Codex TOML 中一个 MCP 条目并规范化；没有该条目返回 None。
pub fn read_codex_entry(text: &str, name: &str) -> Result<Option<NormalizedMcpEntry>, String> {
    let doc = text
        .parse::<Document>()
        .map_err(|error| error.to_string())?;
    validate_codex_section_shape(&doc)?;
    let parsed: toml::Value = toml::from_str(text).map_err(|error| error.to_string())?;
    let Some(table) = parsed
        .get("mcp_servers")
        .and_then(|section| section.get(name))
        .and_then(toml::Value::as_table)
    else {
        return Ok(None);
    };
    let url = table
        .get("url")
        .and_then(toml::Value::as_str)
        .map(str::to_string);
    let mut headers = toml_string_map(table.get("http_headers"));
    if let Some(variable) = table
        .get("bearer_token_env_var")
        .and_then(toml::Value::as_str)
    {
        let has_explicit_authorization = headers
            .keys()
            .any(|key| key.eq_ignore_ascii_case("authorization"));
        if !has_explicit_authorization {
            headers.insert(
                "Authorization".to_string(),
                format!("Bearer ${{{variable}}}"),
            );
        }
    }
    let transport = if url.is_some() { "http" } else { "stdio" };
    Ok(Some(NormalizedMcpEntry {
        transport: transport.to_string(),
        command: table
            .get("command")
            .and_then(toml::Value::as_str)
            .map(str::to_string),
        args: toml_strings(table.get("args")),
        env: toml_string_map(table.get("env")),
        url,
        headers,
    }))
}

fn insert_sorted_string_table(table: &mut Table, key: &str, values: &BTreeMap<String, String>) {
    if values.is_empty() {
        return;
    }
    let mut child = Table::new();
    for (name, value) in values {
        child.insert(name, toml_edit::value(value.as_str()));
    }
    table.insert(key, Item::Table(child));
}

fn codex_entry_table(config: &McpServerConfig) -> Table {
    let mut table = Table::new();
    match config.transport {
        McpTransport::Stdio => {
            if let Some(command) = &config.command {
                table.insert("command", toml_edit::value(command.as_str()));
            }
            if !config.args.is_empty() {
                let mut args = Array::new();
                for arg in &config.args {
                    args.push(arg.as_str());
                }
                table.insert("args", toml_edit::value(args));
            }
            let env: BTreeMap<String, String> = config.env.clone().into_iter().collect();
            insert_sorted_string_table(&mut table, "env", &env);
        }
        McpTransport::Http | McpTransport::Sse => {
            if let Some(url) = &config.url {
                table.insert("url", toml_edit::value(url.as_str()));
            }
            let mut bearer_variable = None;
            let mut headers = BTreeMap::new();
            for (name, value) in &config.headers {
                if name.eq_ignore_ascii_case("authorization") {
                    if let Some(variable) = value
                        .strip_prefix("Bearer ${")
                        .and_then(|rest| rest.strip_suffix('}'))
                        .or_else(|| value.strip_prefix("Bearer $"))
                    {
                        if !variable.is_empty()
                            && variable
                                .chars()
                                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                        {
                            bearer_variable = Some(variable.to_string());
                            continue;
                        }
                    }
                }
                headers.insert(name.clone(), value.clone());
            }
            if let Some(variable) = bearer_variable {
                table.insert("bearer_token_env_var", toml_edit::value(variable.as_str()));
            }
            insert_sorted_string_table(&mut table, "http_headers", &headers);
        }
    }
    table
}

fn validate_codex_section_shape(doc: &Document) -> Result<(), String> {
    let Some(item) = doc.get("mcp_servers") else {
        return Ok(());
    };
    if item.as_table().is_some() {
        Ok(())
    } else {
        Err("mcp_servers 必须是 TOML 表，不能是行内表或其他值".to_string())
    }
}

/// 插入或替换 Codex TOML 的 `mcp_servers.<name>` 表；其余内容由 toml_edit 保留。
pub fn upsert_codex_entry(
    original: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let parsed = original
        .parse::<Document>()
        .map_err(|error| error.to_string())?;
    validate_codex_section_shape(&parsed)?;
    let comment_only = parsed.iter().next().is_none() && !original.is_empty();
    let mut doc = if comment_only {
        Document::new()
    } else {
        parsed
    };
    if doc.get("mcp_servers").is_none() {
        let mut section = Table::new();
        section.set_implicit(true);
        doc.insert("mcp_servers", Item::Table(section));
    }
    let section = doc
        .get_mut("mcp_servers")
        .and_then(Item::as_table_mut)
        .ok_or_else(|| "mcp_servers 必须是 TOML 表".to_string())?;
    section.insert(name, Item::Table(codex_entry_table(config)));
    let rendered = doc.to_string();
    toml::from_str::<toml::Value>(&rendered).map_err(|error| error.to_string())?;
    if comment_only {
        let mut prefix = original.to_string();
        if !prefix.ends_with('\n') {
            prefix.push('\n');
        }
        Ok(format!("{prefix}{rendered}"))
    } else {
        Ok(rendered)
    }
}

/// 删除 Codex TOML 的 `mcp_servers.<name>` 表（为后续 remove 切片预留）。
pub fn remove_codex_entry(original: &str, name: &str) -> Result<String, String> {
    let mut doc = original
        .parse::<Document>()
        .map_err(|error| error.to_string())?;
    validate_codex_section_shape(&doc)?;
    if let Some(section) = doc.get_mut("mcp_servers").and_then(Item::as_table_mut) {
        section.remove(name);
    }
    let rendered = doc.to_string();
    toml::from_str::<toml::Value>(&rendered).map_err(|error| error.to_string())?;
    Ok(rendered)
}

/// 预览输出中的条目文本；只应由调用方传入已遮蔽的配置。
pub fn render_codex_entry(name: &str, config: &McpServerConfig) -> AppResult<String> {
    upsert_codex_entry("", name, config).map_err(AppError::Message)
}

// ── JSON / JSONC 区间编辑 ─────────────────────────────────────────────

#[derive(Debug, Clone)]
struct JsonMemberSpan {
    name: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
}

#[derive(Debug, Clone)]
struct JsonObjectSpan {
    open: usize,
    close: usize,
    members: Vec<JsonMemberSpan>,
}

fn skip_json_trivia(text: &str, mut pos: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    loop {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'/' {
            pos += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
            pos += 2;
            while pos + 1 < bytes.len() && !(bytes[pos] == b'*' && bytes[pos + 1] == b'/') {
                pos += 1;
            }
            if pos + 1 >= bytes.len() {
                return Err("JSONC 块注释没有结束".to_string());
            }
            pos += 2;
            continue;
        }
        return Ok(pos);
    }
}

fn scan_json_string(text: &str, start: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return Err("预期 JSON 字符串".to_string());
    }
    let mut pos = start + 1;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => pos += 2,
            b'"' => return Ok(pos + 1),
            _ => pos += 1,
        }
    }
    Err("JSON 字符串没有结束".to_string())
}

fn scan_json_value_end(text: &str, start: usize) -> Result<usize, String> {
    let start = skip_json_trivia(text, start)?;
    let bytes = text.as_bytes();
    if start >= bytes.len() {
        return Err("预期 JSON 值".to_string());
    }
    match bytes[start] {
        b'"' => scan_json_string(text, start),
        b'{' | b'[' => {
            let mut pos = start;
            let mut depth = 0usize;
            while pos < bytes.len() {
                match bytes[pos] {
                    b'"' => {
                        pos = scan_json_string(text, pos)?;
                        continue;
                    }
                    b'/' if pos + 1 < bytes.len() && bytes[pos + 1] == b'/' => {
                        pos = skip_json_trivia(text, pos)?;
                        continue;
                    }
                    b'/' if pos + 1 < bytes.len() && bytes[pos + 1] == b'*' => {
                        pos = skip_json_trivia(text, pos)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth
                            .checked_sub(1)
                            .ok_or_else(|| "JSON 括号不匹配".to_string())?;
                        if depth == 0 {
                            return Ok(pos + 1);
                        }
                    }
                    _ => {}
                }
                pos += 1;
            }
            Err("JSON 对象或数组没有结束".to_string())
        }
        _ => {
            let mut end = start;
            while end < bytes.len() {
                if bytes[end].is_ascii_whitespace() || matches!(bytes[end], b',' | b'}' | b']') {
                    break;
                }
                if bytes[end] == b'/'
                    && end + 1 < bytes.len()
                    && matches!(bytes[end + 1], b'/' | b'*')
                {
                    break;
                }
                end += 1;
            }
            if end == start {
                Err("预期 JSON 值".to_string())
            } else {
                Ok(end)
            }
        }
    }
}

fn scan_json_object(text: &str, open: usize) -> Result<JsonObjectSpan, String> {
    let bytes = text.as_bytes();
    if bytes.get(open) != Some(&b'{') {
        return Err("预期 JSON 对象".to_string());
    }
    let mut members = Vec::new();
    let mut pos = open + 1;
    loop {
        pos = skip_json_trivia(text, pos)?;
        if pos >= bytes.len() {
            return Err("JSON 对象没有结束".to_string());
        }
        if bytes[pos] == b'}' {
            return Ok(JsonObjectSpan {
                open,
                close: pos,
                members,
            });
        }
        let key_start = pos;
        let key_end = scan_json_string(text, key_start)?;
        let key_text = &text[key_start..key_end];
        let name = serde_json::from_str::<String>(key_text)
            .map_err(|error| format!("JSON 成员名无法解析：{error}"))?;
        pos = skip_json_trivia(text, key_end)?;
        if bytes.get(pos) != Some(&b':') {
            return Err(format!("JSON 成员 {name} 后预期冒号"));
        }
        let value_start = skip_json_trivia(text, pos + 1)?;
        let value_end = scan_json_value_end(text, value_start)?;
        members.push(JsonMemberSpan {
            name,
            key_start,
            value_start,
            value_end,
        });
        pos = skip_json_trivia(text, value_end)?;
        if pos >= bytes.len() {
            return Err("JSON 对象没有结束".to_string());
        }
        if bytes[pos] == b',' {
            pos += 1;
            continue;
        }
        if bytes[pos] == b'}' {
            return Ok(JsonObjectSpan {
                open,
                close: pos,
                members,
            });
        }
        return Err("JSON 对象成员后预期逗号或右括号".to_string());
    }
}

fn scan_json_root(text: &str) -> Result<JsonObjectSpan, String> {
    let start = skip_json_trivia(text, 0)?;
    let root = scan_json_object(text, start)?;
    let end = skip_json_trivia(text, root.close + 1)?;
    if end != text.len() {
        return Err("JSON 根对象后存在额外内容".to_string());
    }
    Ok(root)
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map(|index| index + 1).unwrap_or(0)
}

fn line_indent(text: &str, pos: usize) -> String {
    let start = line_start(text, pos);
    let mut end = start;
    let bytes = text.as_bytes();
    while end < bytes.len() && matches!(bytes[end], b' ' | b'\t') {
        end += 1;
    }
    text[start..end].to_string()
}

fn json_newline(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn object_is_compact(text: &str, object: &JsonObjectSpan) -> bool {
    !text[object.open..=object.close].contains(['\n', '\r'])
}

fn infer_json_indent_unit(text: &str, root: &JsonObjectSpan) -> String {
    let base = line_indent(text, root.open);
    for member in &root.members {
        if line_start(text, member.key_start) <= root.open {
            continue;
        }
        let indent = line_indent(text, member.key_start);
        if indent.len() > base.len() && indent.starts_with(&base) {
            return indent[base.len()..].to_string();
        }
    }
    "  ".to_string()
}

fn object_member_indent(text: &str, object: &JsonObjectSpan, unit: &str) -> String {
    for member in &object.members {
        if line_start(text, member.key_start) > object.open {
            return line_indent(text, member.key_start);
        }
    }
    format!("{}{}", line_indent(text, object.open), unit)
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

#[derive(Debug, Clone, PartialEq)]
enum JsonEntryValue {
    String(String),
    Bool(bool),
    Array(Vec<JsonEntryValue>),
    Object(Vec<(String, JsonEntryValue)>),
}

fn render_json_value(
    value: &JsonEntryValue,
    unit: &str,
    indent: &str,
    newline: &str,
    compact: bool,
) -> String {
    match value {
        JsonEntryValue::String(value) => json_string(value),
        JsonEntryValue::Bool(value) => value.to_string(),
        JsonEntryValue::Array(values) => {
            if values.is_empty() {
                return "[]".to_string();
            }
            if compact {
                let inner = values
                    .iter()
                    .map(|value| render_json_value(value, unit, indent, newline, compact))
                    .collect::<Vec<_>>()
                    .join(", ");
                return format!("[{inner}]");
            }
            let child_indent = format!("{indent}{unit}");
            let inner = values
                .iter()
                .map(|value| {
                    format!(
                        "{child_indent}{}",
                        render_json_value(value, unit, &child_indent, newline, compact)
                    )
                })
                .collect::<Vec<_>>()
                .join(&format!(",{newline}"));
            format!("[{newline}{inner}{newline}{indent}]")
        }
        JsonEntryValue::Object(entries) => {
            if entries.is_empty() {
                return "{}".to_string();
            }
            if compact {
                let inner = entries
                    .iter()
                    .map(|(key, value)| {
                        format!(
                            "{}: {}",
                            json_string(key),
                            render_json_value(value, unit, indent, newline, compact)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                return format!("{{{inner}}}");
            }
            let child_indent = format!("{indent}{unit}");
            let inner = entries
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{child_indent}{}: {}",
                        json_string(key),
                        render_json_value(value, unit, &child_indent, newline, compact)
                    )
                })
                .collect::<Vec<_>>()
                .join(&format!(",{newline}"));
            format!("{{{newline}{inner}{newline}{indent}}}")
        }
    }
}

fn sorted_json_object(values: &std::collections::HashMap<String, String>) -> JsonEntryValue {
    let entries = values
        .iter()
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .map(|(key, value)| (key.clone(), JsonEntryValue::String(value.clone())))
        .collect();
    JsonEntryValue::Object(entries)
}

fn json_string_array(values: &[String]) -> JsonEntryValue {
    JsonEntryValue::Array(
        values
            .iter()
            .map(|value| JsonEntryValue::String(value.clone()))
            .collect(),
    )
}

fn entry_json_value(format: &str, config: &McpServerConfig) -> Result<JsonEntryValue, String> {
    let mut entries = Vec::new();
    match format {
        "claude" => match config.transport {
            McpTransport::Stdio => {
                entries.push((
                    "type".to_string(),
                    JsonEntryValue::String("stdio".to_string()),
                ));
                if let Some(command) = &config.command {
                    entries.push((
                        "command".to_string(),
                        JsonEntryValue::String(command.clone()),
                    ));
                }
                entries.push(("args".to_string(), json_string_array(&config.args)));
                entries.push(("env".to_string(), sorted_json_object(&config.env)));
            }
            McpTransport::Http | McpTransport::Sse => {
                let kind = if config.transport == McpTransport::Sse {
                    "sse"
                } else {
                    "http"
                };
                entries.push(("type".to_string(), JsonEntryValue::String(kind.to_string())));
                if let Some(url) = &config.url {
                    entries.push(("url".to_string(), JsonEntryValue::String(url.clone())));
                }
                if !config.headers.is_empty() {
                    entries.push(("headers".to_string(), sorted_json_object(&config.headers)));
                }
            }
        },
        "opencode" => match config.transport {
            McpTransport::Stdio => {
                entries.push((
                    "type".to_string(),
                    JsonEntryValue::String("local".to_string()),
                ));
                let mut command = Vec::new();
                if let Some(first) = &config.command {
                    command.push(first.clone());
                }
                command.extend(config.args.iter().cloned());
                entries.push(("command".to_string(), json_string_array(&command)));
                if !config.env.is_empty() {
                    entries.push(("environment".to_string(), sorted_json_object(&config.env)));
                }
                entries.push(("enabled".to_string(), JsonEntryValue::Bool(true)));
            }
            McpTransport::Http | McpTransport::Sse => {
                entries.push((
                    "type".to_string(),
                    JsonEntryValue::String("remote".to_string()),
                ));
                if let Some(url) = &config.url {
                    entries.push(("url".to_string(), JsonEntryValue::String(url.clone())));
                }
                if !config.headers.is_empty() {
                    entries.push(("headers".to_string(), sorted_json_object(&config.headers)));
                }
                entries.push(("enabled".to_string(), JsonEntryValue::Bool(true)));
            }
        },
        "trae" => match config.transport {
            McpTransport::Stdio => {
                if let Some(command) = &config.command {
                    entries.push((
                        "command".to_string(),
                        JsonEntryValue::String(command.clone()),
                    ));
                }
                entries.push(("args".to_string(), json_string_array(&config.args)));
                if !config.env.is_empty() {
                    entries.push(("env".to_string(), sorted_json_object(&config.env)));
                }
            }
            McpTransport::Http | McpTransport::Sse => {
                if let Some(url) = &config.url {
                    entries.push(("url".to_string(), JsonEntryValue::String(url.clone())));
                }
                if !config.headers.is_empty() {
                    entries.push(("headers".to_string(), sorted_json_object(&config.headers)));
                }
            }
        },
        other => return Err(format!("不支持的 JSON MCP 格式：{other}")),
    }
    Ok(JsonEntryValue::Object(entries))
}

fn strip_jsonc_for_parse(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    let mut in_string = false;
    while index < bytes.len() {
        if in_string {
            let ch = input[index..].chars().next().unwrap();
            out.push(ch);
            if ch == '\\' && index + 1 < bytes.len() {
                index += ch.len_utf8();
                let next = input[index..].chars().next().unwrap();
                out.push(next);
                index += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            index += ch.len_utf8();
        } else if bytes[index] == b'"' {
            in_string = true;
            out.push('"');
            index += 1;
        } else if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
        } else if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            if index + 1 < bytes.len() {
                index += 2;
            }
        } else {
            let ch = input[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
        }
    }

    let stage = out;
    let stage_bytes = stage.as_bytes();
    let mut final_out = String::with_capacity(stage.len());
    let mut index = 0;
    let mut in_string = false;
    while index < stage_bytes.len() {
        if in_string {
            let ch = stage[index..].chars().next().unwrap();
            final_out.push(ch);
            if ch == '\\' && index + 1 < stage_bytes.len() {
                index += ch.len_utf8();
                let next = stage[index..].chars().next().unwrap();
                final_out.push(next);
                index += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            index += ch.len_utf8();
        } else if stage_bytes[index] == b'"' {
            in_string = true;
            final_out.push('"');
            index += 1;
        } else if stage_bytes[index] == b',' {
            let mut next = index + 1;
            while next < stage_bytes.len() && stage_bytes[next].is_ascii_whitespace() {
                next += 1;
            }
            if next < stage_bytes.len() && matches!(stage_bytes[next], b'}' | b']') {
                index += 1;
            } else {
                final_out.push(',');
                index += 1;
            }
        } else {
            let ch = stage[index..].chars().next().unwrap();
            final_out.push(ch);
            index += ch.len_utf8();
        }
    }
    final_out
}

fn parse_json_or_jsonc(text: &str) -> Result<serde_json::Value, String> {
    match serde_json::from_str(text) {
        Ok(value) => Ok(value),
        Err(first) => {
            serde_json::from_str(&strip_jsonc_for_parse(text)).map_err(|_| first.to_string())
        }
    }
}

fn json_section_key(format: &str) -> Result<&'static str, String> {
    match format {
        "claude" | "trae" => Ok("mcpServers"),
        "opencode" => Ok("mcp"),
        other => Err(format!("不支持的 JSON MCP 格式：{other}")),
    }
}

fn json_string_list(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn json_string_map(value: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    value
        .and_then(serde_json::Value::as_object)
        .map(|values| {
            values
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read_json_entry_format(
    format: &str,
    text: &str,
    name: &str,
) -> Result<Option<NormalizedMcpEntry>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let parsed = parse_json_or_jsonc(text)?;
    let section_key = json_section_key(format)?;
    let Some(entry) = parsed
        .get(section_key)
        .and_then(|section| section.get(name))
    else {
        return Ok(None);
    };
    let Some(object) = entry.as_object() else {
        return Err(format!("MCP 条目 {name} 不是 JSON 对象"));
    };
    let get = |key: &str| object.get(key);
    let string = |key: &str| {
        get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let normalized = match format {
        "claude" => {
            let url = string("url");
            let transport = string("type").unwrap_or_else(|| {
                if url.is_some() {
                    "http".to_string()
                } else {
                    "stdio".to_string()
                }
            });
            NormalizedMcpEntry {
                transport,
                command: string("command"),
                args: json_string_list(get("args")),
                env: json_string_map(get("env")),
                url,
                headers: json_string_map(get("headers")),
            }
        }
        "opencode" => {
            let kind = string("type").unwrap_or_default();
            if kind == "local" {
                let mut command = json_string_list(get("command"));
                let first = if command.is_empty() {
                    None
                } else {
                    Some(command.remove(0))
                };
                NormalizedMcpEntry {
                    transport: "stdio".to_string(),
                    command: first,
                    args: command,
                    env: json_string_map(get("environment")),
                    url: None,
                    headers: BTreeMap::new(),
                }
            } else {
                // OpenCode 的 remote 不区分 HTTP 与 SSE；规范化时统一记为 http（已知格式缺口）。
                NormalizedMcpEntry {
                    transport: "http".to_string(),
                    command: None,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    url: string("url"),
                    headers: json_string_map(get("headers")),
                }
            }
        }
        "trae" => {
            let url = string("url");
            NormalizedMcpEntry {
                transport: if url.is_some() { "http" } else { "stdio" }.to_string(),
                command: string("command"),
                args: json_string_list(get("args")),
                env: json_string_map(get("env")),
                url,
                headers: json_string_map(get("headers")),
            }
        }
        other => return Err(format!("不支持的 JSON MCP 格式：{other}")),
    };
    Ok(Some(normalized))
}

fn normalized_config_for_format(
    format: &str,
    config: &McpServerConfig,
) -> Result<NormalizedMcpEntry, String> {
    let transport = match format {
        "opencode" | "trae" if config.transport != McpTransport::Stdio => "http",
        _ => match config.transport {
            McpTransport::Stdio => "stdio",
            McpTransport::Http => "http",
            McpTransport::Sse => "sse",
        },
    };
    Ok(NormalizedMcpEntry {
        transport: transport.to_string(),
        command: config.command.clone(),
        args: config.args.clone(),
        env: config.env.clone().into_iter().collect(),
        url: config.url.clone(),
        headers: config.headers.clone().into_iter().collect(),
    })
}

fn validate_json_edit(
    format: &str,
    text: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<(), String> {
    let actual = read_json_entry_format(format, text, name)?
        .ok_or_else(|| "编辑后找不到 MCP 条目".to_string())?;
    let expected = normalized_config_for_format(format, config)?;
    if actual == expected {
        Ok(())
    } else {
        Err("编辑后的 MCP 条目校验不一致".to_string())
    }
}

fn render_entry_member(
    format: &str,
    name: &str,
    config: &McpServerConfig,
    unit: &str,
    indent: &str,
    newline: &str,
    compact: bool,
) -> Result<String, String> {
    let value = entry_json_value(format, config)?;
    let rendered = render_json_value(&value, unit, indent, newline, compact);
    Ok(format!("{}: {rendered}", json_string(name)))
}

fn empty_json_document(
    section_key: &str,
    format: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let newline = "\n";
    let unit = "  ";
    let root_member_indent = unit.to_string();
    let entry_indent = format!("{unit}{unit}");
    let member = render_entry_member(format, name, config, unit, &entry_indent, newline, false)?;
    Ok(format!(
        "{{{newline}{root_member_indent}{}: {{{newline}{entry_indent}{member}{newline}{root_member_indent}}}{newline}}}{newline}",
        json_string(section_key)
    ))
}

fn compact_section_value(
    format: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let member = render_entry_member(format, name, config, "  ", "", "\n", true)?;
    Ok(format!("{{{member}}}"))
}

fn multiline_section_value(
    format: &str,
    name: &str,
    config: &McpServerConfig,
    unit: &str,
    section_indent: &str,
    newline: &str,
) -> Result<String, String> {
    let entry_indent = format!("{section_indent}{unit}");
    let member = render_entry_member(format, name, config, unit, &entry_indent, newline, false)?;
    Ok(format!(
        "{{{newline}{entry_indent}{member}{newline}{section_indent}}}"
    ))
}

fn insert_into_empty_object(
    text: &str,
    object: &JsonObjectSpan,
    insertion: &str,
    closing_indent: &str,
    newline: &str,
) -> String {
    let mut out = text.to_string();
    let interior = &text[object.open + 1..object.close];
    if interior.chars().all(char::is_whitespace) {
        out.replace_range(
            object.open + 1..object.close,
            &format!("{newline}{insertion}{newline}{closing_indent}"),
        );
    } else {
        let leading = if text[..object.close].ends_with('\n') {
            ""
        } else {
            newline
        };
        out.insert_str(
            object.close,
            &format!("{leading}{insertion}{newline}{closing_indent}"),
        );
    }
    out
}

fn upsert_json_entry(
    original: &str,
    format: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let section_key = json_section_key(format)?;
    if original.trim().is_empty() {
        return empty_json_document(section_key, format, name, config);
    }
    let root = scan_json_root(original)?;
    let newline = json_newline(original);
    let unit = infer_json_indent_unit(original, &root);
    let section_member = root
        .members
        .iter()
        .find(|member| member.name == section_key);
    let mut out = original.to_string();

    if let Some(section_member) = section_member {
        if original.as_bytes().get(section_member.value_start) != Some(&b'{') {
            return Err(format!("{section_key} 必须是 JSON 对象"));
        }
        let section = scan_json_object(original, section_member.value_start)?;
        if let Some(existing) = section.members.iter().find(|member| member.name == name) {
            let compact = object_is_compact(original, &section);
            let indent = object_member_indent(original, &section, &unit);
            let value = entry_json_value(format, config)?;
            let rendered = render_json_value(&value, &unit, &indent, newline, compact);
            out.replace_range(existing.value_start..existing.value_end, &rendered);
        } else if section.members.is_empty() {
            let member_indent = object_member_indent(original, &section, &unit);
            let member =
                render_entry_member(format, name, config, &unit, &member_indent, newline, false)?;
            let closing_indent = line_indent(original, section.open);
            out = insert_into_empty_object(
                &out,
                &section,
                &format!("{member_indent}{member}"),
                &closing_indent,
                newline,
            );
        } else if object_is_compact(original, &section) {
            let member = render_entry_member(format, name, config, &unit, "", newline, true)?;
            out.insert_str(
                section.members.last().expect("已检查非空").value_end,
                &format!(", {member}"),
            );
        } else {
            let member_indent = object_member_indent(original, &section, &unit);
            let member =
                render_entry_member(format, name, config, &unit, &member_indent, newline, false)?;
            let last = section.members.last().expect("已检查非空");
            out.insert_str(
                last.value_end,
                &format!(",{newline}{member_indent}{member}"),
            );
        }
    } else {
        if root.members.is_empty() {
            let member_indent = object_member_indent(original, &root, &unit);
            let section_value =
                multiline_section_value(format, name, config, &unit, &member_indent, newline)?;
            let member = format!("{}: {section_value}", json_string(section_key));
            let closing_indent = line_indent(original, root.open);
            out = insert_into_empty_object(
                &out,
                &root,
                &format!("{member_indent}{member}"),
                &closing_indent,
                newline,
            );
        } else if object_is_compact(original, &root) {
            let section_value = compact_section_value(format, name, config)?;
            let member = format!("{}: {section_value}", json_string(section_key));
            out.insert_str(
                root.members.last().expect("已检查非空").value_end,
                &format!(", {member}"),
            );
        } else {
            let member_indent = object_member_indent(original, &root, &unit);
            let section_value =
                multiline_section_value(format, name, config, &unit, &member_indent, newline)?;
            let member = format!("{}: {section_value}", json_string(section_key));
            let last = root.members.last().expect("已检查非空");
            out.insert_str(
                last.value_end,
                &format!(",{newline}{member_indent}{member}"),
            );
        }
    }

    validate_json_edit(format, &out, name, config)?;
    Ok(out)
}

fn remove_json_entry(original: &str, format: &str, name: &str) -> Result<String, String> {
    let section_key = json_section_key(format)?;
    if original.trim().is_empty() {
        return Ok(original.to_string());
    }
    let root = scan_json_root(original)?;
    let Some(section_member) = root
        .members
        .iter()
        .find(|member| member.name == section_key)
    else {
        return Ok(original.to_string());
    };
    if original.as_bytes().get(section_member.value_start) != Some(&b'{') {
        return Err(format!("{section_key} 必须是 JSON 对象"));
    }
    let section = scan_json_object(original, section_member.value_start)?;
    let Some(index) = section
        .members
        .iter()
        .position(|member| member.name == name)
    else {
        return Ok(original.to_string());
    };
    let mut out = original.to_string();
    if section.members.len() == 1 {
        out.replace_range(section.open + 1..section.close, "");
    } else if index == 0 {
        out.replace_range(
            section.members[0].key_start..section.members[1].key_start,
            "",
        );
    } else {
        out.replace_range(
            section.members[index - 1].value_end..section.members[index].value_end,
            "",
        );
    }
    parse_json_or_jsonc(&out)?;
    Ok(out)
}

/// 按格式读取一个 MCP 条目；没有该条目返回 None。
pub fn read_entry(
    format: &str,
    text: &str,
    name: &str,
) -> Result<Option<NormalizedMcpEntry>, String> {
    match format {
        "codex" => read_codex_entry(text, name),
        "claude" | "opencode" | "trae" => read_json_entry_format(format, text, name),
        other => Err(format!("不支持的 MCP 配置格式：{other}")),
    }
}

/// 读回 [`render_entry`] 写出的条目文本。
pub(crate) fn read_rendered_entry(
    format: &str,
    entry: &str,
    name: &str,
) -> Result<Option<NormalizedMcpEntry>, String> {
    if format == "codex" {
        return read_entry(format, entry, name);
    }
    let section = json_section_key(format)?;
    read_entry(format, &format!("{{\"{section}\":{{{entry}}}}}"), name)
}

/// 按格式插入或替换一个 MCP 条目，保留文件其他内容。
pub fn upsert_entry(
    format: &str,
    original: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    match format {
        "codex" => upsert_codex_entry(original, name, config),
        "claude" | "opencode" | "trae" => upsert_json_entry(original, format, name, config),
        other => Err(format!("不支持的 MCP 配置格式：{other}")),
    }
}

/// 按格式删除一个 MCP 条目（为后续 remove 切片预留）。
pub fn remove_entry(format: &str, original: &str, name: &str) -> Result<String, String> {
    match format {
        "codex" => remove_codex_entry(original, name),
        "claude" | "opencode" | "trae" => remove_json_entry(original, format, name),
        other => Err(format!("不支持的 MCP 配置格式：{other}")),
    }
}

/// 预览输出中的条目文本；JSON 格式返回 `"名称": {...}` 成员文本。
pub fn render_entry(format: &str, name: &str, config: &McpServerConfig) -> AppResult<String> {
    match format {
        "codex" => render_codex_entry(name, config),
        "claude" | "opencode" | "trae" => {
            render_entry_member(format, name, config, "  ", "", "\n", false)
                .map_err(AppError::Message)
        }
        other => Err(AppError::Message(format!("不支持的 MCP 配置格式：{other}"))),
    }
}
