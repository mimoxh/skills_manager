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
        headers.insert(
            "Authorization".to_string(),
            format!("Bearer ${{{variable}}}"),
        );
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
    let mut doc = original
        .parse::<Document>()
        .map_err(|error| error.to_string())?;
    validate_codex_section_shape(&doc)?;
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
    Ok(rendered)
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
