use crate::{
    error::AppResult,
    mcp_adapter::McpAdapter,
    mcp_claude::ClaudeMcpAdapter,
    mcp_codex::CodexMcpAdapter,
    mcp_opencode::OpenCodeMcpAdapter,
    mcp_trae::TraeMcpAdapter,
    models::{AgentMcpServer, AgentProfile, AgentType, GroupedMcpServer},
};
use std::{collections::HashMap, path::PathBuf};

/// 构造全量 MCP 适配器表；`McpService` 与旧版迁移预览共用同一份路由。
fn build_adapters() -> HashMap<AgentType, Box<dyn McpAdapter + Send + Sync>> {
    let mut adapters: HashMap<AgentType, Box<dyn McpAdapter + Send + Sync>> = HashMap::new();
    adapters.insert(AgentType::Codex, Box::new(CodexMcpAdapter::new()));
    adapters.insert(AgentType::ClaudeCode, Box::new(ClaudeMcpAdapter::new()));
    adapters.insert(AgentType::OpenCode, Box::new(OpenCodeMcpAdapter::new()));
    adapters.insert(AgentType::Trae, Box::new(TraeMcpAdapter::new()));
    adapters
}

/// 与 `McpService::get_adapter_for_agent` 同一路由：Custom 按 adapterConfig.mcpFormat 映射。
fn adapter_for_agent<'a>(
    adapters: &'a HashMap<AgentType, Box<dyn McpAdapter + Send + Sync>>,
    agent: &AgentProfile,
) -> Option<&'a (dyn McpAdapter + Send + Sync)> {
    if agent.agent_type == AgentType::Custom {
        let format = agent
            .adapter_config
            .as_ref()
            .and_then(|c| c.get("mcpFormat"))
            .and_then(|v| v.as_str());
        let agent_type = format.and_then(crate::mcp_adapter::mcp_format_to_agent_type);
        agent_type.and_then(|t| adapters.get(&t).map(|a| a.as_ref()))
    } else {
        adapters.get(&agent.agent_type).map(|a| a.as_ref())
    }
}

/// 该 Agent 的 MCP 配置文件路径；无适配器或无法确定时为 `None`。
/// 旧版迁移预览据此引用配置（只引用、不复制）。
pub(crate) fn mcp_config_path_for(agent: &AgentProfile) -> Option<PathBuf> {
    let adapters = build_adapters();
    adapter_for_agent(&adapters, agent)?.config_path(agent).ok()
}

pub struct McpService {
    adapters: HashMap<AgentType, Box<dyn McpAdapter + Send + Sync>>,
}

impl McpService {
    pub(crate) fn new() -> Self {
        Self {
            adapters: build_adapters(),
        }
    }

    /// 为 Custom 类型 agent 根据 adapterConfig.mcpFormat 路由到对应适配器
    fn get_adapter_for_agent(
        &self,
        agent: &AgentProfile,
    ) -> Option<&(dyn McpAdapter + Send + Sync)> {
        adapter_for_agent(&self.adapters, agent)
    }

    /// 扫描所有 Agent 的 MCP server，按名称分组。
    /// 返回 (servers, warnings)：某个 agent 配置损坏时记入 warnings，不再静默吞错。
    pub fn scan_mcp_servers(
        &self,
        agents: &[AgentProfile],
    ) -> AppResult<(Vec<GroupedMcpServer>, Vec<String>)> {
        let mut all_servers: Vec<AgentMcpServer> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();

        for agent in agents {
            if let Some(adapter) = self.get_adapter_for_agent(agent) {
                match adapter.scan(agent) {
                    Ok((servers, scan_warnings)) => {
                        all_servers.extend(servers);
                        warnings.extend(scan_warnings);
                    }
                    Err(error) => {
                        warnings.push(format!("扫描 {} 的 MCP 配置失败: {}", agent.name, error));
                    }
                }
            }
        }

        // 按 server name 分组
        let mut grouped: HashMap<String, Vec<AgentMcpServer>> = HashMap::new();
        for server in all_servers {
            grouped
                .entry(server.config.name.clone())
                .or_default()
                .push(server);
        }

        let mut result: Vec<GroupedMcpServer> = grouped
            .into_iter()
            .map(|(name, copies)| {
                let agent_ids: Vec<String> = copies.iter().map(|c| c.agent_id.clone()).collect();
                let disabled_agent_ids: Vec<String> = copies
                    .iter()
                    .filter(|c| c.config.disabled)
                    .map(|c| c.agent_id.clone())
                    .collect();
                GroupedMcpServer {
                    name,
                    copies,
                    agent_ids,
                    disabled_agent_ids,
                }
            })
            .collect();
        result.sort_by(|a, b| a.name.cmp(&b.name));

        Ok((result, warnings))
    }
}
