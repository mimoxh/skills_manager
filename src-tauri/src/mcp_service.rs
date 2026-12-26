//! 扫描各 Harness 的 MCP 配置，只读。读哪些文件、怎么读都由 `mcp_spec` 决定。

use crate::{
    mcp_config_edit::{self, Entry},
    mcp_config_file, mcp_dialect,
    mcp_spec::{self, Endpoint},
    models::{AgentMcpServer, AgentProfile, AgentType, GroupedMcpServer},
};
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub struct Scan {
    pub servers: Vec<AgentMcpServer>,
    /// 读不了的配置，和不支持导入的服务。
    pub warnings: Vec<String>,
}

/// 各 Harness 用户级配置里的服务。一份配置读不了不影响其他配置。
pub fn scan(agents: &[AgentProfile]) -> Scan {
    let mut scan = Scan::default();
    for agent in agents {
        let endpoints = mcp_spec::endpoints(agent).unwrap_or_else(|error| {
            let warning = format!("扫描 {} 的 MCP 配置失败: {error}", agent.name);
            scan.warnings.push(warning);
            Vec::new()
        });
        for endpoint in &endpoints {
            let mut servers: Vec<AgentMcpServer> = Vec::new();
            for file in &endpoint.files {
                let entries = read(file)
                    .and_then(|text| mcp_config_edit::read_all(endpoint.dialect, &text))
                    .unwrap_or_else(|error| {
                        let warning = format!("扫描 {} 的 MCP 配置失败: {error}", endpoint.name);
                        scan.warnings.push(warning);
                        Vec::new()
                    });
                for server in scan.importable(agent, endpoint, file, entries) {
                    // 几个文件里有同名服务时，工具用靠后那个文件里的。
                    servers.retain(|other| other.config.name != server.config.name);
                    servers.push(server);
                }
            }
            scan.servers.extend(servers);
        }
    }
    scan
}

/// Claude Code 各个项目自己的服务（`projects.*.mcpServers`）：只能导入，不写入。
pub fn scan_projects(agents: &[AgentProfile]) -> Scan {
    let mut scan = Scan::default();
    let agents = agents.iter();
    for agent in agents.filter(|agent| agent.agent_type == AgentType::ClaudeCode) {
        for endpoint in mcp_spec::endpoints(agent).unwrap_or_default() {
            let root = read(&endpoint.path)
                .and_then(|text| crate::json_edit::parse(text.trim_start_matches('\u{feff}')));
            // 整份读不了时，用户级扫描已经报过。
            let root = root.unwrap_or_default();
            let projects = root["projects"].as_object();
            for project in projects.into_iter().flat_map(|projects| projects.values()) {
                let entries = mcp_config_edit::read_value(&mcp_dialect::CLAUDE, project);
                let entries = entries.unwrap_or_default();
                let servers = scan.importable(agent, &endpoint, &endpoint.path, entries);
                scan.servers.extend(servers);
            }
        }
    }
    scan
}

/// 按服务名分组。
pub fn grouped(servers: Vec<AgentMcpServer>) -> Vec<GroupedMcpServer> {
    let mut groups: BTreeMap<String, Vec<AgentMcpServer>> = BTreeMap::new();
    for server in servers {
        let name = server.config.name.clone();
        groups.entry(name).or_default().push(server);
    }
    let ids = |copies: &[AgentMcpServer], all: bool| {
        let copies = copies.iter().filter(|copy| all || copy.config.disabled);
        copies.map(|copy| copy.agent_id.clone()).collect()
    };
    groups
        .into_iter()
        .map(|(name, copies)| GroupedMcpServer {
            name,
            agent_ids: ids(&copies, true),
            disabled_agent_ids: ids(&copies, false),
            copies,
        })
        .collect()
}

fn read(file: &Path) -> Result<String, String> {
    let text = mcp_config_file::read(file).map_err(|error| error.to_string())?;
    Ok(text.unwrap_or_default())
}

impl Scan {
    fn importable(
        &mut self,
        agent: &AgentProfile,
        endpoint: &Endpoint,
        file: &Path,
        entries: Vec<Entry>,
    ) -> Vec<AgentMcpServer> {
        let mut servers = Vec::new();
        for entry in entries {
            if let Some(transport) = entry.unsupported {
                self.warnings.push(format!(
                    "{} 的 MCP 服务「{}」使用 {transport}，暂不支持导入",
                    endpoint.name, entry.config.name
                ));
                continue;
            }
            servers.push(AgentMcpServer {
                agent_id: agent.id.clone(),
                agent_name: endpoint.name.clone(),
                target: endpoint.target.clone(),
                config_path: file.to_string_lossy().to_string(),
                config: entry.config,
                dropped: entry.dropped,
                sse_unknown: matches!(endpoint.dialect.sse, mcp_dialect::Sse::Same),
            });
        }
        servers
    }
}
