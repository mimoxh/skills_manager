use crate::{
    error::{AppError, AppResult},
    mcp_adapter::{self, McpAdapter},
    models::{AgentMcpServer, AgentProfile, McpServerConfig, McpTransport},
};
use serde_json::Value as JsonValue;
use std::{
    path::{Path, PathBuf},
};

/// Claude Code MCP 适配器，读写 `~/.claude.json`
const AGENT_LABEL: &str = "Claude";
const SECTION_KEY: &str = "mcpServers";

pub struct ClaudeMcpAdapter;

impl ClaudeMcpAdapter {
    pub fn new() -> Self {
        Self
    }

    /// 获取默认配置文件路径
    fn default_config_path() -> Option<PathBuf> {
        crate::isolation::tool_home("CLAUDE_CONFIG_DIR")
            .or_else(crate::isolation::home_dir)
            .map(|home| home.join(".claude.json"))
    }

    fn config_to_json_object(config: &McpServerConfig) -> JsonValue {
        let mut obj = serde_json::Map::new();

        match config.transport {
            McpTransport::Stdio => {
                if let Some(ref cmd) = config.command {
                    obj.insert("command".to_string(), JsonValue::String(cmd.clone()));
                }
                if !config.args.is_empty() {
                    let args: Vec<JsonValue> = config
                        .args
                        .iter()
                        .map(|a| JsonValue::String(a.clone()))
                        .collect();
                    obj.insert("args".to_string(), JsonValue::Array(args));
                }
                if !config.env.is_empty() {
                    let env: serde_json::Map<String, JsonValue> = config
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), JsonValue::String(v.clone())))
                        .collect();
                    obj.insert("env".to_string(), JsonValue::Object(env));
                }
            }
            McpTransport::Http | McpTransport::Sse => {
                if let Some(ref url) = config.url {
                    obj.insert("url".to_string(), JsonValue::String(url.clone()));
                }
                if config.transport == McpTransport::Sse {
                    obj.insert(
                        "transport".to_string(),
                        JsonValue::String("sse".to_string()),
                    );
                } else {
                    // Claude 要求 HTTP 类型必须声明 type 字段
                    obj.insert(
                        "type".to_string(),
                        JsonValue::String("streamable-http".to_string()),
                    );
                }
                if !config.headers.is_empty() {
                    let headers: serde_json::Map<String, JsonValue> = config
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), JsonValue::String(v.clone())))
                        .collect();
                    obj.insert("headers".to_string(), JsonValue::Object(headers));
                }
            }
        }

        if config.disabled {
            obj.insert("disabled".to_string(), JsonValue::Bool(true));
        }
        if let Some(timeout) = config.timeout_sec {
            obj.insert("timeout".to_string(), JsonValue::Number(timeout.into()));
        }

        JsonValue::Object(obj)
    }
}

/// 只供资源库扫描使用：Claude Code 的 projects.*.mcpServers 不参与旧版 MCP 管理。
pub(crate) fn scan_project_mcp_servers(
    profile: &AgentProfile,
) -> AppResult<(Vec<AgentMcpServer>, Vec<String>)> {
    let adapter = ClaudeMcpAdapter::new();
    let path = adapter.config_path(profile)?;
    let text = if path.exists() {
        std::fs::read_to_string(&path)?
    } else {
        return Ok((Vec::new(), Vec::new()));
    };
    let root = crate::json_edit::parse(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .map_err(AppError::Message)?;
    let mut servers = Vec::new();
    let mut warnings = Vec::new();
    let Some(projects) = root.get("projects").and_then(|value| value.as_object()) else {
        return Ok((servers, warnings));
    };
    for project in projects.values() {
        let Some(mcp_servers) = project
            .get("mcpServers")
            .and_then(|value| value.as_object())
        else {
            continue;
        };
        if mcp_servers.is_empty() {
            continue;
        }
        let wrapped = serde_json::json!({"mcpServers": mcp_servers});
        let entries = crate::mcp_config_edit::read_all(
            &crate::mcp_dialect::CLAUDE,
            &serde_json::to_string(&wrapped)?,
        )
        .map_err(AppError::Message)?;
        let (mut project_servers, mut project_warnings) =
            mcp_adapter::servers_from_entries(profile, &path, entries)?;
        servers.append(&mut project_servers);
        warnings.append(&mut project_warnings);
    }
    Ok((servers, warnings))
}

impl McpAdapter for ClaudeMcpAdapter {
    fn scan(&self, profile: &AgentProfile) -> AppResult<(Vec<AgentMcpServer>, Vec<String>)> {
        let path = self.config_path(profile)?;
        let text = if path.exists() {
            std::fs::read_to_string(&path)?
        } else {
            String::new()
        };
        let generic = profile
            .adapter_config
            .as_ref()
            .and_then(|value| value.get("mcpFormat"))
            .and_then(|value| value.as_str())
            == Some("generic");
        let dialect = if generic {
            &crate::mcp_dialect::GENERIC
        } else {
            &crate::mcp_dialect::CLAUDE
        };
        let entries = crate::mcp_config_edit::read_all(dialect, &text).map_err(AppError::Message)?;
        mcp_adapter::servers_from_entries(profile, &path, entries)
    }

    fn add(&self, profile: &AgentProfile, config: &McpServerConfig) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_json_file(&path)?;

        mcp_adapter::ensure_json_mcp_section(&mut root, SECTION_KEY)?;
        let mcp_servers = mcp_adapter::json_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        if mcp_servers.contains_key(&config.name) {
            return Err(AppError::Message(format!(
                "MCP server '{}' 已存在于 Claude 配置中",
                config.name
            )));
        }

        mcp_servers.insert(config.name.clone(), Self::config_to_json_object(config));

        mcp_adapter::write_json_file(&path, &root)
    }

    fn update(
        &self,
        profile: &AgentProfile,
        original_name: &str,
        config: &McpServerConfig,
    ) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_json_file(&path)?;

        let mcp_servers = mcp_adapter::json_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        if !mcp_servers.contains_key(original_name) {
            return Err(AppError::Message(format!(
                "MCP server '{}' 不存在于 Claude 配置中",
                original_name
            )));
        }

        // 如果名称变了，删除旧的
        if original_name != config.name {
            mcp_servers.remove(original_name);
        }

        mcp_servers.insert(config.name.clone(), Self::config_to_json_object(config));

        mcp_adapter::write_json_file(&path, &root)
    }

    fn remove(&self, profile: &AgentProfile, name: &str) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_json_file(&path)?;

        let mcp_servers = mcp_adapter::json_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        if mcp_servers.remove(name).is_none() {
            return Err(AppError::Message(format!(
                "MCP server '{}' 不存在于 Claude 配置中",
                name
            )));
        }

        mcp_adapter::write_json_file(&path, &root)
    }

    fn toggle(&self, profile: &AgentProfile, name: &str, disabled: bool) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_json_file(&path)?;

        let mcp_servers = mcp_adapter::json_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        let server_obj = mcp_servers
            .get_mut(name)
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| AppError::Message(format!("MCP server '{}' 不存在", name)))?;

        if disabled {
            server_obj.insert("disabled".to_string(), JsonValue::Bool(true));
        } else {
            server_obj.remove("disabled");
        }

        mcp_adapter::write_json_file(&path, &root)
    }

    fn backup(&self, profile: &AgentProfile, backup_root: &Path) -> AppResult<PathBuf> {
        let path = self.config_path(profile)?;
        mcp_adapter::backup_config_file(&path, backup_root, "claude-config", "json", AGENT_LABEL)
    }

    fn config_path(&self, profile: &AgentProfile) -> AppResult<PathBuf> {
        mcp_adapter::resolve_mcp_config_path(
            &profile.adapter_config,
            &["json"],
            Self::default_config_path(),
            AGENT_LABEL,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_unknown_fields() {
        let json_str = r#"{
            "theme": "dark",
            "mcpServers": {
                "test": { "command": "npx" }
            },
            "otherConfig": { "key": "value" }
        }"#;
        let mut root: JsonValue = serde_json::from_str(json_str).unwrap();

        // 添加一个新 server
        let mcp_servers = root
            .as_object_mut()
            .unwrap()
            .get_mut("mcpServers")
            .unwrap()
            .as_object_mut()
            .unwrap();
        mcp_servers.insert(
            "new-server".to_string(),
            ClaudeMcpAdapter::config_to_json_object(&McpServerConfig {
                name: "new-server".to_string(),
                transport: McpTransport::Stdio,
                command: Some("node".to_string()),
                args: vec![],
                env: Default::default(),
                url: None,
                headers: Default::default(),
                disabled: false,
                timeout_sec: None,
            }),
        );
        let server_count = mcp_servers.len();

        // 验证其他字段保留（需要先释放 mutable borrow）
        assert_eq!(root.get("theme").and_then(|v| v.as_str()), Some("dark"));
        assert!(root.get("otherConfig").is_some());
        assert_eq!(server_count, 2);
    }
}
