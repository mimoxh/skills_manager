use crate::{
    error::{AppError, AppResult},
    mcp_adapter::McpAdapter,
    mcp_claude::ClaudeMcpAdapter,
    mcp_codex::CodexMcpAdapter,
    mcp_opencode::OpenCodeMcpAdapter,
    mcp_trae::TraeMcpAdapter,
    models::{
        AgentMcpServer, AgentProfile, AgentType, ConflictPolicy, GroupedMcpServer,
        McpOperationResult, McpServerConfig,
    },
    store::AppStore,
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
    backup_root: PathBuf,
}

impl McpService {
    pub fn new(store: &AppStore) -> Self {
        Self {
            adapters: build_adapters(),
            // MCP 配置备份与 skill 备份统一到 data_dir/backups，避免两套约定
            backup_root: store.backup_root(),
        }
    }

    /// 为 Custom 类型 agent 根据 adapterConfig.mcpFormat 路由到对应适配器
    fn get_adapter_for_agent(
        &self,
        agent: &AgentProfile,
    ) -> Option<&(dyn McpAdapter + Send + Sync)> {
        adapter_for_agent(&self.adapters, agent)
    }

    /// 写入路径使用的适配器；自定义 Harness 先检查目标文件内容与格式是否相符。
    fn get_write_adapter_for_agent(
        &self,
        agent: &AgentProfile,
    ) -> AppResult<Option<&(dyn McpAdapter + Send + Sync)>> {
        let adapter = self.get_adapter_for_agent(agent);
        if adapter.is_some() {
            crate::custom_harness::check_mcp_file_matches_format(agent)?;
        }
        Ok(adapter)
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
                    Ok(servers) => all_servers.extend(servers),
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

    /// 添加 MCP server 到指定的 agents
    pub fn add_mcp_server(
        &self,
        agents: &[AgentProfile],
        agent_ids: &[String],
        config: &McpServerConfig,
        conflict_policy: ConflictPolicy,
    ) -> AppResult<Vec<McpOperationResult>> {
        let agent_map: HashMap<_, _> = agents
            .iter()
            .map(|a| (a.id.clone(), a))
            .collect();

        let mut results = Vec::new();

        for agent_id in agent_ids {
            let agent = match agent_map.get(agent_id) {
                Some(a) => a,
                None => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: config.name.clone(),
                        action: "error".to_string(),
                        message: format!("找不到 Agent: {}", agent_id),
                    });
                    continue;
                }
            };

            let adapter = match self.get_write_adapter_for_agent(agent) {
                Ok(Some(a)) => a,
                Ok(None) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: config.name.clone(),
                        action: "skipped".to_string(),
                        message: format!("{} 不支持 MCP 管理，已跳过", agent.name),
                    });
                    continue;
                }
                Err(error) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: config.name.clone(),
                        action: "error".to_string(),
                        message: error.to_string(),
                    });
                    continue;
                }
            };

            // 检查是否已存在
            let existing = match adapter.scan(agent) {
                Ok(servers) => servers,
                Err(e) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: config.name.clone(),
                        action: "error".to_string(),
                        message: format!("扫描 {} 的 MCP 配置失败: {}", agent.name, e),
                    });
                    continue;
                }
            };
            let exists = existing.iter().any(|s| s.config.name == config.name);

            if exists {
                match conflict_policy {
                    ConflictPolicy::Skip => {
                        results.push(McpOperationResult {
                            agent_id: agent_id.clone(),
                            server_name: config.name.clone(),
                            action: "skipped".to_string(),
                            message: format!("{} 已存在于 {}", config.name, agent.name),
                        });
                        continue;
                    }
                    ConflictPolicy::BackupOverwrite => {
                        // 备份失败则记录错误并跳过覆盖，绝不静默吞掉备份失败后继续覆盖写
                        if let Err(e) = adapter.backup(agent, &self.backup_root) {
                            results.push(McpOperationResult {
                                agent_id: agent_id.clone(),
                                server_name: config.name.clone(),
                                action: "error".to_string(),
                                message: format!("备份 {} 的配置失败，已取消覆盖: {}", agent.name, e),
                            });
                            continue;
                        }
                        if let Err(e) = adapter.update(agent, &config.name, config) {
                            results.push(McpOperationResult {
                                agent_id: agent_id.clone(),
                                server_name: config.name.clone(),
                                action: "error".to_string(),
                                message: format!("更新 {} 于 {} 失败: {}", config.name, agent.name, e),
                            });
                        } else {
                            results.push(McpOperationResult {
                                agent_id: agent_id.clone(),
                                server_name: config.name.clone(),
                                action: "updated".to_string(),
                                message: format!("{} 已更新于 {}", config.name, agent.name),
                            });
                        }
                        continue;
                    }
                    ConflictPolicy::Prompt => {
                        // 记录错误并继续，避免丢弃已处理结果或中断整批
                        results.push(McpOperationResult {
                            agent_id: agent_id.clone(),
                            server_name: config.name.clone(),
                            action: "error".to_string(),
                            message: format!(
                                "MCP server '{}' 已存在于 {}。请先选择冲突策略。",
                                config.name, agent.name
                            ),
                        });
                        continue;
                    }
                    ConflictPolicy::Rename => {
                        // 将既有同名 server 内容改名保留（追时间戳），腾出原名供新配置写入
                        let suffix = chrono::Utc::now().format("%Y%m%d%H%M%S%3f").to_string();
                        let renamed_name = format!("{}-{}", config.name, suffix);
                        let existing_cfg = existing
                            .iter()
                            .find(|s| s.config.name == config.name)
                            .map(|s| s.config.clone());
                        match existing_cfg {
                            Some(mut old) => {
                                old.name = renamed_name.clone();
                                match adapter.update(agent, &config.name, &old) {
                                    Ok(()) => {
                                        results.push(McpOperationResult {
                                            agent_id: agent_id.clone(),
                                            server_name: config.name.clone(),
                                            action: "renamed".to_string(),
                                            message: format!(
                                                "{} 已重命名既有配置为 {} 于 {}",
                                                config.name, renamed_name, agent.name
                                            ),
                                        });
                                        // 继续写入新配置（原名已被腾出）
                                        match adapter.add(agent, config) {
                                            Ok(()) => results.push(McpOperationResult {
                                                agent_id: agent_id.clone(),
                                                server_name: config.name.clone(),
                                                action: "added".to_string(),
                                                message: format!(
                                                    "{} 已添加到 {}",
                                                    config.name, agent.name
                                                ),
                                            }),
                                            Err(e) => results.push(McpOperationResult {
                                                agent_id: agent_id.clone(),
                                                server_name: config.name.clone(),
                                                action: "error".to_string(),
                                                message: format!(
                                                    "添加 {} 到 {} 失败: {}",
                                                    config.name, agent.name, e
                                                ),
                                            }),
                                        }
                                    }
                                    Err(e) => {
                                        results.push(McpOperationResult {
                                            agent_id: agent_id.clone(),
                                            server_name: config.name.clone(),
                                            action: "error".to_string(),
                                            message: format!(
                                                "重命名 {} 于 {} 失败: {}",
                                                config.name, agent.name, e
                                            ),
                                        });
                                    }
                                }
                            }
                            None => {
                                // exists 为 true 却未取到配置，记录异常
                                results.push(McpOperationResult {
                                    agent_id: agent_id.clone(),
                                    server_name: config.name.clone(),
                                    action: "error".to_string(),
                                    message: format!(
                                        "无法读取 {} 的既有 MCP 配置",
                                        agent.name
                                    ),
                                });
                            }
                        }
                        continue;
                    }
                }
            }

            match adapter.add(agent, config) {
                Ok(()) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: config.name.clone(),
                        action: "added".to_string(),
                        message: format!("{} 已添加到 {}", config.name, agent.name),
                    });
                }
                Err(e) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: config.name.clone(),
                        action: "error".to_string(),
                        message: format!("添加 {} 到 {} 失败: {}", config.name, agent.name, e),
                    });
                }
            }
        }

        Ok(results)
    }

    /// 更新 MCP server
    pub fn update_mcp_server(
        &self,
        agents: &[AgentProfile],
        agent_id: &str,
        original_name: &str,
        config: &McpServerConfig,
    ) -> AppResult<McpOperationResult> {
        let agent = agents.iter().find(|a| a.id == agent_id).ok_or_else(|| {
            AppError::Message(format!("找不到 Agent: {}", agent_id))
        })?;

        let adapter = match self.get_write_adapter_for_agent(agent) {
            Ok(Some(adapter)) => adapter,
            Ok(None) => {
                return Err(AppError::Message(format!(
                    "Agent '{}' 不支持 MCP 管理",
                    agent.name
                )))
            }
            Err(error) => {
                return Ok(McpOperationResult {
                    agent_id: agent_id.to_string(),
                    server_name: config.name.clone(),
                    action: "error".to_string(),
                    message: error.to_string(),
                })
            }
        };

        adapter.backup(agent, &self.backup_root)?;
        adapter.update(agent, original_name, config)?;

        Ok(McpOperationResult {
            agent_id: agent_id.to_string(),
            server_name: config.name.clone(),
            action: "updated".to_string(),
            message: format!("{} 已更新于 {}", config.name, agent.name),
        })
    }

    /// 删除 MCP server
    pub fn remove_mcp_server(
        &self,
        agents: &[AgentProfile],
        agent_id: &str,
        name: &str,
    ) -> AppResult<McpOperationResult> {
        let agent = agents.iter().find(|a| a.id == agent_id).ok_or_else(|| {
            AppError::Message(format!("找不到 Agent: {}", agent_id))
        })?;

        let adapter = match self.get_write_adapter_for_agent(agent) {
            Ok(Some(adapter)) => adapter,
            Ok(None) => {
                return Err(AppError::Message(format!(
                    "Agent '{}' 不支持 MCP 管理",
                    agent.name
                )))
            }
            Err(error) => {
                return Ok(McpOperationResult {
                    agent_id: agent_id.to_string(),
                    server_name: name.to_string(),
                    action: "error".to_string(),
                    message: error.to_string(),
                })
            }
        };

        adapter.backup(agent, &self.backup_root)?;
        adapter.remove(agent, name)?;

        Ok(McpOperationResult {
            agent_id: agent_id.to_string(),
            server_name: name.to_string(),
            action: "removed".to_string(),
            message: format!("{} 已从 {} 删除", name, agent.name),
        })
    }

    /// 禁用/启用 MCP server
    pub fn toggle_mcp_server(
        &self,
        agents: &[AgentProfile],
        agent_id: &str,
        name: &str,
        disabled: bool,
    ) -> AppResult<McpOperationResult> {
        let agent = agents.iter().find(|a| a.id == agent_id).ok_or_else(|| {
            AppError::Message(format!("找不到 Agent: {}", agent_id))
        })?;

        let adapter = match self.get_write_adapter_for_agent(agent) {
            Ok(Some(adapter)) => adapter,
            Ok(None) => {
                return Err(AppError::Message(format!(
                    "Agent '{}' 不支持 MCP 管理",
                    agent.name
                )))
            }
            Err(error) => {
                return Ok(McpOperationResult {
                    agent_id: agent_id.to_string(),
                    server_name: name.to_string(),
                    action: "error".to_string(),
                    message: error.to_string(),
                })
            }
        };

        adapter.toggle(agent, name, disabled)?;

        let action = if disabled { "disabled" } else { "enabled" };
        Ok(McpOperationResult {
            agent_id: agent_id.to_string(),
            server_name: name.to_string(),
            action: action.to_string(),
            message: format!("{} 已{}于 {}", name, if disabled { "禁用" } else { "启用" }, agent.name),
        })
    }

    /// 同步 MCP server：从源 Agent 读取配置，写入到目标 Agents
    pub fn sync_mcp_server(
        &self,
        agents: &[AgentProfile],
        server_name: &str,
        source_agent_id: &str,
        target_agent_ids: &[String],
        conflict_policy: ConflictPolicy,
    ) -> AppResult<Vec<McpOperationResult>> {
        // 从源 Agent 扫描获取配置
        let source_agent = agents.iter().find(|a| a.id == source_agent_id).ok_or_else(|| {
            AppError::Message(format!("找不到源 Agent: {}", source_agent_id))
        })?;
        let source_adapter = self.get_adapter_for_agent(source_agent).ok_or_else(|| {
            AppError::Message(format!("源 Agent '{}' 不支持 MCP 管理", source_agent.name))
        })?;
        let source_servers = source_adapter.scan(source_agent)?;
        let source_server = source_servers.iter().find(|s| s.config.name == server_name).ok_or_else(|| {
            AppError::Message(format!("源 Agent '{}' 中未找到 MCP server '{}'", source_agent.name, server_name))
        })?;
        let config = &source_server.config;

        // 对每个目标 Agent 执行同步
        let agent_map: HashMap<_, _> = agents.iter().map(|a| (a.id.clone(), a)).collect();
        let mut results = Vec::new();

        for agent_id in target_agent_ids {
            let agent = match agent_map.get(agent_id) {
                Some(a) => a,
                None => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "error".to_string(),
                        message: format!("找不到 Agent: {}", agent_id),
                    });
                    continue;
                }
            };
            let adapter = match self.get_write_adapter_for_agent(agent) {
                Ok(Some(a)) => a,
                Ok(None) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "skipped".to_string(),
                        message: format!("{} 不支持 MCP 管理，已跳过", agent.name),
                    });
                    continue;
                }
                Err(error) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "error".to_string(),
                        message: error.to_string(),
                    });
                    continue;
                }
            };

            let existing = match adapter.scan(agent) {
                Ok(servers) => servers,
                Err(e) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "error".to_string(),
                        message: format!("扫描 {} 的 MCP 配置失败: {}", agent.name, e),
                    });
                    continue;
                }
            };
            let exists = existing.iter().any(|s| s.config.name == server_name);

            if exists {
                match conflict_policy {
                    ConflictPolicy::Skip => {
                        results.push(McpOperationResult {
                            agent_id: agent_id.clone(),
                            server_name: server_name.to_string(),
                            action: "skipped".to_string(),
                            message: format!("{} 已存在于 {}", server_name, agent.name),
                        });
                        continue;
                    }
                    ConflictPolicy::BackupOverwrite => {
                        // 备份失败则记录错误并跳过覆盖，绝不静默吞掉备份失败后继续覆盖写
                        if let Err(e) = adapter.backup(agent, &self.backup_root) {
                            results.push(McpOperationResult {
                                agent_id: agent_id.clone(),
                                server_name: server_name.to_string(),
                                action: "error".to_string(),
                                message: format!("备份 {} 的配置失败，已取消覆盖: {}", agent.name, e),
                            });
                            continue;
                        }
                        if let Err(e) = adapter.update(agent, server_name, config) {
                            results.push(McpOperationResult {
                                agent_id: agent_id.clone(),
                                server_name: server_name.to_string(),
                                action: "error".to_string(),
                                message: format!("更新 {} 于 {} 失败: {}", server_name, agent.name, e),
                            });
                        } else {
                            results.push(McpOperationResult {
                                agent_id: agent_id.clone(),
                                server_name: server_name.to_string(),
                                action: "updated".to_string(),
                                message: format!("{} 已更新于 {}", server_name, agent.name),
                            });
                        }
                        continue;
                    }
                    ConflictPolicy::Prompt => {
                        // 记录错误并继续，避免丢弃已处理结果或中断整批
                        results.push(McpOperationResult {
                            agent_id: agent_id.clone(),
                            server_name: server_name.to_string(),
                            action: "error".to_string(),
                            message: format!(
                                "MCP server '{}' 已存在于 {}。请先选择冲突策略。",
                                server_name, agent.name
                            ),
                        });
                        continue;
                    }
                    ConflictPolicy::Rename => {
                        // 将目标同名 server 内容改名保留（追时间戳），腾出原名供同步写入
                        let suffix = chrono::Utc::now().format("%Y%m%d%H%M%S%3f").to_string();
                        let renamed_name = format!("{}-{}", server_name, suffix);
                        let existing_cfg = existing
                            .iter()
                            .find(|s| s.config.name == server_name)
                            .map(|s| s.config.clone());
                        match existing_cfg {
                            Some(mut old) => {
                                old.name = renamed_name.clone();
                                match adapter.update(agent, server_name, &old) {
                                    Ok(()) => {
                                        results.push(McpOperationResult {
                                            agent_id: agent_id.clone(),
                                            server_name: server_name.to_string(),
                                            action: "renamed".to_string(),
                                            message: format!(
                                                "{} 已重命名既有配置为 {} 于 {}",
                                                server_name, renamed_name, agent.name
                                            ),
                                        });
                                        // 继续写入源 server 配置（原名已被腾出）
                                        match adapter.add(agent, config) {
                                            Ok(()) => results.push(McpOperationResult {
                                                agent_id: agent_id.clone(),
                                                server_name: server_name.to_string(),
                                                action: "added".to_string(),
                                                message: format!(
                                                    "{} 已添加到 {}",
                                                    server_name, agent.name
                                                ),
                                            }),
                                            Err(e) => results.push(McpOperationResult {
                                                agent_id: agent_id.clone(),
                                                server_name: server_name.to_string(),
                                                action: "error".to_string(),
                                                message: format!(
                                                    "添加 {} 到 {} 失败: {}",
                                                    server_name, agent.name, e
                                                ),
                                            }),
                                        }
                                    }
                                    Err(e) => {
                                        results.push(McpOperationResult {
                                            agent_id: agent_id.clone(),
                                            server_name: server_name.to_string(),
                                            action: "error".to_string(),
                                            message: format!(
                                                "重命名 {} 于 {} 失败: {}",
                                                server_name, agent.name, e
                                            ),
                                        });
                                    }
                                }
                            }
                            None => {
                                results.push(McpOperationResult {
                                    agent_id: agent_id.clone(),
                                    server_name: server_name.to_string(),
                                    action: "error".to_string(),
                                    message: format!(
                                        "无法读取 {} 的既有 MCP 配置",
                                        agent.name
                                    ),
                                });
                            }
                        }
                        continue;
                    }
                }
            }

            match adapter.add(agent, config) {
                Ok(()) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "added".to_string(),
                        message: format!("{} 已添加到 {}", server_name, agent.name),
                    });
                }
                Err(e) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "error".to_string(),
                        message: format!("添加 {} 到 {} 失败: {}", server_name, agent.name, e),
                    });
                }
            }
        }

        Ok(results)
    }

    /// 批量从多个 Agent 删除 MCP server
    pub fn remove_mcp_server_from_agents(
        &self,
        agents: &[AgentProfile],
        server_name: &str,
        agent_ids: &[String],
    ) -> AppResult<Vec<McpOperationResult>> {
        let agent_map: HashMap<_, _> = agents.iter().map(|a| (a.id.clone(), a)).collect();
        let mut results = Vec::new();

        for agent_id in agent_ids {
            let Some(agent) = agent_map.get(agent_id) else {
                // 与 add/sync 一致：缺失 agent 记入结果并继续，不中断整批
                results.push(McpOperationResult {
                    agent_id: agent_id.clone(),
                    server_name: server_name.to_string(),
                    action: "error".to_string(),
                    message: format!("找不到 Agent: {}", agent_id),
                });
                continue;
            };
            let adapter = match self.get_write_adapter_for_agent(agent) {
                Ok(Some(a)) => a,
                Ok(None) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "skipped".to_string(),
                        message: format!("{} 不支持 MCP 管理，已跳过", agent.name),
                    });
                    continue;
                }
                Err(error) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "error".to_string(),
                        message: error.to_string(),
                    });
                    continue;
                }
            };

            // backup 或 remove 失败时记录错误并继续，不中断批量操作
            if let Err(e) = adapter.backup(agent, &self.backup_root) {
                results.push(McpOperationResult {
                    agent_id: agent_id.clone(),
                    server_name: server_name.to_string(),
                    action: "error".to_string(),
                    message: format!("备份 {} 的配置失败: {}", agent.name, e),
                });
                continue;
            }
            match adapter.remove(agent, server_name) {
                Ok(()) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "removed".to_string(),
                        message: format!("{} 已从 {} 删除", server_name, agent.name),
                    });
                }
                Err(e) => {
                    results.push(McpOperationResult {
                        agent_id: agent_id.clone(),
                        server_name: server_name.to_string(),
                        action: "error".to_string(),
                        message: format!("从 {} 删除 {} 失败: {}", agent.name, server_name, e),
                    });
                }
            }
        }

        Ok(results)
    }
}
