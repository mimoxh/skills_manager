use crate::{
    error::{AppError, AppResult},
    mcp_adapter::{self, McpAdapter},
    models::{AgentMcpServer, AgentProfile, McpServerConfig, McpTransport},
};
use std::{
    path::{Path, PathBuf},
};

/// Codex MCP 适配器，读写 `%USERPROFILE%\.codex\config.toml`
const AGENT_LABEL: &str = "Codex";
const SECTION_KEY: &str = "mcp_servers";

pub struct CodexMcpAdapter;

impl CodexMcpAdapter {
    pub fn new() -> Self {
        Self
    }

    /// 获取默认配置文件路径
    fn default_config_path() -> Option<PathBuf> {
        crate::isolation::tool_home("CODEX_HOME")
            .or_else(|| crate::isolation::home_dir().map(|home| home.join(".codex")))
            .map(|home| home.join("config.toml"))
    }

    fn config_to_toml_table(config: &McpServerConfig) -> toml::Value {
        let mut table = toml::map::Map::new();

        match config.transport {
            McpTransport::Stdio => {
                if let Some(ref cmd) = config.command {
                    table.insert("command".to_string(), toml::Value::String(cmd.clone()));
                }
                if !config.args.is_empty() {
                    let args: Vec<toml::Value> = config
                        .args
                        .iter()
                        .map(|a| toml::Value::String(a.clone()))
                        .collect();
                    table.insert("args".to_string(), toml::Value::Array(args));
                }
                if !config.env.is_empty() {
                    let env: toml::map::Map<String, toml::Value> = config
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), toml::Value::String(v.clone())))
                        .collect();
                    table.insert("env".to_string(), toml::Value::Table(env));
                }
            }
            McpTransport::Http | McpTransport::Sse => {
                if let Some(ref url) = config.url {
                    table.insert("url".to_string(), toml::Value::String(url.clone()));
                }
                if config.transport == McpTransport::Sse {
                    table.insert(
                        "transport".to_string(),
                        toml::Value::String("sse".to_string()),
                    );
                }
                if !config.headers.is_empty() {
                    let headers: toml::map::Map<String, toml::Value> = config
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), toml::Value::String(v.clone())))
                        .collect();
                    table.insert("headers".to_string(), toml::Value::Table(headers));
                }
            }
        }

        if config.disabled {
            table.insert("disabled".to_string(), toml::Value::Boolean(true));
        }
        if let Some(timeout) = config.timeout_sec {
            table.insert(
                "timeout".to_string(),
                toml::Value::Integer(timeout as i64),
            );
        }

        toml::Value::Table(table)
    }
}

impl McpAdapter for CodexMcpAdapter {
    fn scan(&self, profile: &AgentProfile) -> AppResult<(Vec<AgentMcpServer>, Vec<String>)> {
        let path = self.config_path(profile)?;
        let text = if path.exists() {
            std::fs::read_to_string(&path)?
        } else {
            String::new()
        };
        let entries = crate::mcp_config_edit::read_all(&crate::mcp_dialect::CODEX, &text).map_err(AppError::Message)?;
        mcp_adapter::servers_from_entries(profile, &path, entries)
    }

    fn add(&self, profile: &AgentProfile, config: &McpServerConfig) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_toml_file(&path)?;

        mcp_adapter::ensure_toml_mcp_section(&mut root, SECTION_KEY)?;
        let mcp_servers = mcp_adapter::toml_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        if mcp_servers.contains_key(&config.name) {
            return Err(AppError::Message(format!(
                "MCP server '{}' 已存在于 Codex 配置中",
                config.name
            )));
        }

        mcp_servers.insert(
            config.name.clone(),
            Self::config_to_toml_table(config),
        );

        mcp_adapter::write_toml_file(&path, &root)
    }

    fn update(
        &self,
        profile: &AgentProfile,
        original_name: &str,
        config: &McpServerConfig,
    ) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_toml_file(&path)?;

        let mcp_servers = mcp_adapter::toml_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        if !mcp_servers.contains_key(original_name) {
            return Err(AppError::Message(format!(
                "MCP server '{}' 不存在于 Codex 配置中",
                original_name
            )));
        }

        // 如果名称变了，删除旧的
        if original_name != config.name {
            mcp_servers.remove(original_name);
        }

        mcp_servers.insert(config.name.clone(), Self::config_to_toml_table(config));

        mcp_adapter::write_toml_file(&path, &root)
    }

    fn remove(&self, profile: &AgentProfile, name: &str) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_toml_file(&path)?;

        let mcp_servers = mcp_adapter::toml_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        if mcp_servers.remove(name).is_none() {
            return Err(AppError::Message(format!(
                "MCP server '{}' 不存在于 Codex 配置中",
                name
            )));
        }

        mcp_adapter::write_toml_file(&path, &root)
    }

    fn toggle(&self, profile: &AgentProfile, name: &str, disabled: bool) -> AppResult<()> {
        let path = self.config_path(profile)?;
        let mut root = mcp_adapter::read_toml_file(&path)?;

        let mcp_servers = mcp_adapter::toml_mcp_section_mut(&mut root, SECTION_KEY, AGENT_LABEL)?;

        let server_table = mcp_servers
            .get_mut(name)
            .and_then(|v| v.as_table_mut())
            .ok_or_else(|| AppError::Message(format!("MCP server '{}' 不存在", name)))?;

        if disabled {
            server_table.insert("disabled".to_string(), toml::Value::Boolean(true));
        } else {
            server_table.remove("disabled");
        }

        mcp_adapter::write_toml_file(&path, &root)
    }

    fn backup(&self, profile: &AgentProfile, backup_root: &Path) -> AppResult<PathBuf> {
        let path = self.config_path(profile)?;
        mcp_adapter::backup_config_file(&path, backup_root, "codex-config", "toml", AGENT_LABEL)
    }

    fn config_path(&self, profile: &AgentProfile) -> AppResult<PathBuf> {
        mcp_adapter::resolve_mcp_config_path(
            &profile.adapter_config,
            &["toml"],
            Self::default_config_path(),
            AGENT_LABEL,
        )
    }
}
