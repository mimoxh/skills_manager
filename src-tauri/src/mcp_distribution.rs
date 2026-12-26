//! 工单 #25：MCP 资源库到 Harness 配置的分发预览与按编号确认执行。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
    library_install::contained_in_isolation,
    mcp_config_edit::{self, NormalizedMcpEntry},
    mcp_dialect::{self, Dialect, CLAUDE, CODEX, GENERIC, OPENCODE, TRAE},
    mcp_library::{self, LocalFile, StoredServer},
    models::{AgentProfile, AgentType, McpServerConfig, McpTransport},
    service::AppService,
    variant_verification::canonical_target,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const RECORDS_FILE: &str = "library-mcp-installs.json";

#[derive(Debug, Clone)]
struct PairRequest {
    server: String,
    target: String,
}

#[derive(Debug, Default)]
struct CliRequest {
    targets: Vec<PairRequest>,
    removes: Vec<PairRequest>,
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
    json: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDistributionGroup {
    pub target: String,
    pub target_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDistributionItem {
    pub id: String,
    pub server: String,
    pub target: String,
    pub target_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    pub action: String,
    pub status: String,
    pub cause: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub missing_secrets: Vec<String>,
    pub missing_local_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// 写入或移出前后实际运行的命令，供本人批准前核对；本机路径用真实值，密钥仍是占位。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<serde_json::Value>,
    pub observed: String,
    pub selectable: bool,
    pub default_selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDistributionSummary {
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDistributionOutput {
    pub executed: bool,
    pub preview_id: String,
    pub groups: Vec<McpDistributionGroup>,
    pub items: Vec<McpDistributionItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<McpDistributionSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInstallRecord {
    pub server: String,
    pub target: String,
    pub agent_id: String,
    pub config_path: String,
    pub format: String,
    pub secret_fields: Vec<String>,
    pub source_fingerprint: String,
    pub entry_fingerprint: String,
    pub written_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallRecords {
    format_version: u32,
    #[serde(default)]
    installs: Vec<McpInstallRecord>,
}

impl Default for InstallRecords {
    fn default() -> Self {
        Self {
            format_version: 1,
            installs: Vec::new(),
        }
    }
}

fn records_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RECORDS_FILE)
}

fn read_records(data_dir: &Path) -> AppResult<InstallRecords> {
    let path = records_path(data_dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(InstallRecords::default())
        }
        Err(error) => return Err(error.into()),
    };
    let records: InstallRecords = serde_json::from_str(&text).map_err(|error| {
        AppError::Message(format!("MCP 安装记录无法解析 {}：{error}", path.display()))
    })?;
    if records.format_version != 1 {
        return Err(AppError::Message(format!(
            "MCP 安装记录格式版本不受支持：{}",
            records.format_version
        )));
    }
    Ok(records)
}

/// 资源库删除或恢复 MCP 服务时，列出本程序已写入该服务的 Harness 条目与下一步建议；只读，不改动任何配置。
pub(crate) fn server_harness_impact(
    data_dir: &Path,
    server: &str,
    next_flag: &str,
) -> Vec<serde_json::Value> {
    let Ok(records) = read_records(data_dir) else {
        return Vec::new();
    };
    let mut installs: Vec<McpInstallRecord> = records
        .installs
        .into_iter()
        .filter(|record| record.server.eq_ignore_ascii_case(server))
        .collect();
    installs.sort_by(|left, right| left.target.cmp(&right.target));
    installs
        .iter()
        .map(|record| entry_impact(record, next_flag))
        .collect()
}

fn entry_impact(record: &McpInstallRecord, next_flag: &str) -> serde_json::Value {
    serde_json::json!({
        "server": record.server,
        "target": record.target,
        "configPath": record.config_path,
        "next": format!(
            "library-mcp-distribute {next_flag} {}={}",
            record.server, record.target
        ),
    })
}

/// 本程序写入各 Harness 配置、尚未移除的全部 MCP 条目；记录读不出来时返回错误，不当作没有写入。
pub(crate) fn written_entries(data_dir: &Path) -> AppResult<Vec<serde_json::Value>> {
    let mut installs = read_records(data_dir)?.installs;
    installs.sort_by(|a, b| (&a.server, &a.target).cmp(&(&b.server, &b.target)));
    Ok(installs
        .iter()
        .map(|record| entry_impact(record, "--remove"))
        .collect())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInstallView {
    pub server: String,
    pub target: String,
    pub target_name: String,
    pub config_path: String,
    /// 资源库里还有没有这个服务；没有时只能预览移除。
    pub in_library: bool,
}

/// 本程序写入各 Harness 配置、尚未移除的 MCP 条目（只读，不含配置内容与密钥）。
pub fn list_mcp_installs(service: &AppService) -> AppResult<Vec<McpInstallView>> {
    let stored = mcp_library::list_stored_servers(&service.data_dir())?;
    let agents = service.list_agents()?;
    let hidden = crate::store::read_hidden_agent_ids(&service.data_dir());
    let mut installs = read_records(&service.data_dir())?.installs;
    installs.retain(|record| !hidden.contains(&record.agent_id));
    installs.sort_by(|a, b| (&a.target, &a.server).cmp(&(&b.target, &b.server)));
    Ok(installs
        .into_iter()
        .map(|record| McpInstallView {
            target_name: agents
                .iter()
                .find(|agent| agent.id == record.agent_id)
                .map(agent_display_name)
                .unwrap_or_else(|| target_fallback_name(&record.target)),
            in_library: mcp_library::find_stored(&stored, &record.server).is_some(),
            server: record.server,
            target: record.target,
            config_path: record.config_path,
        })
        .collect())
}

fn write_records(data_dir: &Path, records: &InstallRecords) -> AppResult<()> {
    crate::library::fail_point("mcp-distribution:record")?;
    mcp_library::atomic_write_str(
        &records_path(data_dir),
        &format!("{}\n", serde_json::to_string_pretty(records)?),
    )
}

fn usage() -> AppError {
    AppError::Message(
        "用法: skills-manager library-mcp-distribute (--target <服务>=<目标>)... (--remove <服务>=<目标>)... [--preview-id <编号> [--select <项>]... [--deselect <项>]...] [--json]".to_string(),
    )
}

fn parse_pair(value: Option<&String>, flag: &str) -> AppResult<PairRequest> {
    let Some(value) = value else {
        return Err(usage());
    };
    let Some((server, target)) = value.split_once('=') else {
        return Err(AppError::Message(format!(
            "{flag} 需要 <服务>=<目标>：{value}"
        )));
    };
    if server.trim().is_empty() || target.trim().is_empty() {
        return Err(AppError::Message(format!(
            "{flag} 需要 <服务>=<目标>：{value}"
        )));
    }
    Ok(PairRequest {
        server: server.trim().to_string(),
        target: target.trim().to_string(),
    })
}

fn parse_cli(args: &[String]) -> AppResult<CliRequest> {
    let mut request = CliRequest::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--target" => {
                request
                    .targets
                    .push(parse_pair(args.get(index + 1), "--target")?);
                index += 2;
            }
            "--remove" => {
                request
                    .removes
                    .push(parse_pair(args.get(index + 1), "--remove")?);
                index += 2;
            }
            "--preview-id" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(usage());
                };
                request.preview_id = Some(value.clone());
                index += 2;
            }
            "--select" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(usage());
                };
                request.select.push(value.clone());
                index += 2;
            }
            "--deselect" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(usage());
                };
                request.deselect.push(value.clone());
                index += 2;
            }
            "--json" => {
                request.json = true;
                index += 1;
            }
            "--yes" | "-y" => {
                return Err(AppError::Message(
                    "library-mcp-distribute 不支持 --yes：请先预览，再用 --preview-id 确认"
                        .to_string(),
                ));
            }
            other => {
                return Err(AppError::Message(format!("未知参数：{other}\n{}", usage())));
            }
        }
    }
    if request.targets.is_empty() && request.removes.is_empty() {
        return Err(usage());
    }
    Ok(request)
}

fn normalize_request(
    loc: &LegacyLocations,
    stored: &[StoredServer],
    target_pairs: &[PairRequest],
    remove_pairs: &[PairRequest],
) -> AppResult<(Vec<PairRequest>, Vec<PairRequest>)> {
    let mut targets = Vec::new();
    let mut removes = Vec::new();
    let mut seen_targets = BTreeSet::new();
    let mut seen_removes = BTreeSet::new();
    for pair in target_pairs {
        let Some(server) = mcp_library::find_stored(stored, &pair.server) else {
            return Err(AppError::Message(format!(
                "资源库中没有名为「{}」的 MCP 服务",
                pair.server
            )));
        };
        let target = canonical_target(loc, &pair.target)?;
        let key = format!("{}\u{0}{target}", server.name.to_lowercase());
        if seen_targets.insert(key) {
            targets.push(PairRequest {
                server: server.name.clone(),
                target,
            });
        }
    }
    for pair in remove_pairs {
        let target = canonical_target(loc, &pair.target)?;
        let key = format!("{}\u{0}{target}", pair.server.to_lowercase());
        if seen_targets.contains(&key) {
            return Err(AppError::Message(format!(
                "同一服务与目标不能同时出现在 --target 与 --remove 中：{}={target}",
                pair.server
            )));
        }
        if seen_removes.insert(key) {
            removes.push(PairRequest {
                server: pair.server.clone(),
                target,
            });
        }
    }
    Ok((targets, removes))
}

fn target_for_agent(agent: &AgentProfile) -> Option<String> {
    match agent.agent_type {
        AgentType::Universal => None,
        AgentType::Custom => Some(format!("custom:{}", agent.id)),
        _ => Some(agent.agent_type.as_str().to_string()),
    }
}

fn agent_display_name(agent: &AgentProfile) -> String {
    if agent.name.trim().is_empty() {
        agent
            .agent_type
            .default_name()
            .unwrap_or(&agent.id)
            .to_string()
    } else {
        agent.name.clone()
    }
}

fn format_for_agent(agent: &AgentProfile) -> Result<Option<&'static Dialect>, String> {
    match agent.agent_type {
        AgentType::Codex => Ok(Some(&CODEX)),
        AgentType::ClaudeCode => Ok(Some(&CLAUDE)),
        AgentType::OpenCode => Ok(Some(&OPENCODE)),
        AgentType::Trae => Ok(Some(&TRAE)),
        AgentType::Custom => {
            let config = agent.adapter_config.as_ref();
            let format = config
                .and_then(|value| value.get("mcpFormat"))
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            let path = config
                .and_then(|value| value.get("mcpConfigPath"))
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            if format.is_empty() && path.trim().is_empty() {
                return Err("自定义 Harness 未填写 MCP 配置路径与格式".to_string());
            }
            let mapped: &'static Dialect = match format {
                "generic" => &GENERIC,
                "claude" => &CLAUDE,
                "codex" => &CODEX,
                "opencode" => &OPENCODE,
                "trae" => &TRAE,
                other => return Err(format!("不支持的 MCP 格式：{other}")),
            };
            Ok(Some(mapped))
        }
        _ => Ok(None),
    }
}

/// 执行时从 item 存的 agentId 找回方言；找不到按名字查。
fn dialect_for_item(service: &AppService, item: &McpDistributionItem) -> Option<&'static Dialect> {
    if let Some(agent_id) = &item.agent_id {
        if let Ok(agents) = service.list_agents() {
            if let Some(agent) = agents.iter().find(|agent| &agent.id == agent_id) {
                if let Ok(Some(dialect)) = format_for_agent(agent) {
                    return Some(dialect);
                }
            }
        }
    }
    item.format
        .as_deref()
        .and_then(mcp_dialect::named)
}

fn observed_file(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => format!("sha256:{:x}", Sha256::digest(&bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "absent".to_string(),
        Err(_) => "absent".to_string(),
    }
}

fn config_from_stored(server: &StoredServer) -> AppResult<McpServerConfig> {
    let transport = match server.transport.as_str() {
        "stdio" => McpTransport::Stdio,
        "http" => McpTransport::Http,
        "sse" => McpTransport::Sse,
        other => {
            return Err(AppError::Message(format!(
                "资源库 MCP 服务配置损坏：未知传输类型「{other}」"
            )))
        }
    };
    Ok(McpServerConfig {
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
    })
}

fn refilled_at_after_write<'a>(
    local: &'a LocalFile,
    server_name: &str,
    written_at: &str,
) -> Option<&'a str> {
    let filled_at = local.filled_at.get(server_name)?;
    let filled_time = chrono::DateTime::parse_from_rfc3339(filled_at).ok()?;
    let written_time = chrono::DateTime::parse_from_rfc3339(written_at).ok()?;
    (filled_time > written_time).then_some(filled_at.as_str())
}

fn source_fingerprint(server: &StoredServer, format: &str, local: &LocalFile) -> AppResult<String> {
    let local_values = local
        .servers
        .get(&server.name)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|(field, _)| server.local_paths.contains(field))
        .collect::<BTreeMap<_, _>>();
    crate::hash::stable_fingerprint(&serde_json::json!({
        "format": format,
        "transport": server.transport,
        "command": server.command,
        "args": server.args,
        "env": server.env,
        "url": server.url,
        "headers": server.headers,
        "secrets": server.secrets,
        "localPaths": server.local_paths,
        "localValues": local_values,
    }))
}

fn mask_entry(entry: &mut NormalizedMcpEntry, secret_fields: &[String]) {
    for field in secret_fields {
        if field == "command" {
            entry.command = Some(format!("<secret:{field}>"));
        } else if field == "url" {
            entry.url = Some(format!("<secret:{field}>"));
        } else if let Some(key) = field.strip_prefix("env.") {
            if entry.env.contains_key(key) {
                entry
                    .env
                    .insert(key.to_string(), format!("<secret:{field}>"));
            }
        } else if let Some(key) = field.strip_prefix("headers.") {
            if entry.headers.contains_key(key) {
                entry
                    .headers
                    .insert(key.to_string(), format!("<secret:{field}>"));
            }
        } else if let Some(index) = field
            .strip_prefix("args[")
            .and_then(|rest| rest.strip_suffix(']'))
            .and_then(|index| index.parse::<usize>().ok())
        {
            if let Some(value) = entry.args.get_mut(index) {
                *value = format!("<secret:{field}>");
            }
        }
    }
}

fn masked_entry_fingerprint(
    entry: &NormalizedMcpEntry,
    secret_fields: &[String],
    format: &str,
) -> AppResult<String> {
    let mut masked = entry.clone();
    mask_entry(&mut masked, secret_fields);
    crate::hash::stable_fingerprint(&serde_json::json!({
        "format": format,
        "entry": masked,
    }))
}

/// 资源库里的定义写进 Harness 后实际运行的内容。
fn launch_after(server: &StoredServer, local: &LocalFile) -> serde_json::Value {
    let mut definition = serde_json::json!({
        "transport": server.transport,
        "command": server.command,
        "args": server.args,
        "env": server.env,
        "url": server.url,
        "headers": server.headers,
    });
    let values = serde_json::json!(local.servers.get(&server.name));
    mcp_library::show_local_values(&mut definition, &values);
    definition
}

fn blocked_item(
    pair: &PairRequest,
    target_name: String,
    action: &str,
    cause: String,
    reason: String,
) -> McpDistributionItem {
    McpDistributionItem {
        id: format!("{}@{}", pair.server, pair.target),
        server: pair.server.clone(),
        target: pair.target.clone(),
        target_name,
        agent_id: None,
        config_path: None,
        format: None,
        action: action.to_string(),
        status: "blocked".to_string(),
        cause,
        reason: Some(reason),
        missing_secrets: Vec::new(),
        missing_local_paths: Vec::new(),
        entry: None,
        launch: None,
        observed: "absent".to_string(),
        selectable: false,
        default_selected: false,
        result: None,
        result_reason: None,
    }
}

/// 本机没有可用 Harness 的原因；只是被隐藏时说明怎样恢复。
fn missing_harness_reason(service: &AppService, target: &str) -> AppResult<String> {
    Ok(
        crate::library_install::hidden_reason(&service.locations()?, target)
            .unwrap_or_else(|| format!("本机没有配置 Harness {}", target_fallback_name(target))),
    )
}

fn target_fallback_name(target: &str) -> String {
    crate::library_install::target_display_name(target)
}

fn build_install_item(
    service: &AppService,
    pair: &PairRequest,
    stored: &StoredServer,
    agents: &[AgentProfile],
    records: &[McpInstallRecord],
    local: &LocalFile,
) -> AppResult<McpDistributionItem> {
    let fallback_name = target_fallback_name(&pair.target);
    let Some(agent) = agents
        .iter()
        .find(|agent| target_for_agent(agent).as_deref() == Some(pair.target.as_str()))
    else {
        return Ok(blocked_item(
            pair,
            fallback_name.clone(),
            "install",
            format!("新安装：{fallback_name} 尚未配置 {}", stored.name),
            missing_harness_reason(service, &pair.target)?,
        ));
    };
    let target_name = agent_display_name(agent);
    let dialect = match format_for_agent(agent) {
        Ok(Some(dialect)) => dialect,
        Ok(None) => {
            return Ok(blocked_item(
                pair,
                target_name.clone(),
                "install",
                format!("新安装：向 {target_name} 写入 {}", stored.name),
                format!("暂不支持写入 {target_name} 的 MCP 配置"),
            ))
        }
        Err(reason) => {
            return Ok(blocked_item(
                pair,
                target_name.clone(),
                "install",
                format!("新安装：向 {target_name} 写入 {}", stored.name),
                reason,
            ))
        }
    };
    let format = dialect.name.to_string();
    let Some(config_path) = crate::mcp_service::mcp_config_path_for(agent) else {
        return Ok(blocked_item(
            pair,
            target_name.clone(),
            "install",
            format!("新安装：向 {target_name} 写入 {}", stored.name),
            format!("无法确定 {target_name} 的 MCP 配置路径"),
        ));
    };
    let config_path_text = config_path.to_string_lossy().to_string();
    let mut item = McpDistributionItem {
        id: format!("{}@{}", stored.name, pair.target),
        server: stored.name.clone(),
        target: pair.target.clone(),
        target_name: target_name.clone(),
        agent_id: Some(agent.id.clone()),
        config_path: Some(config_path_text.clone()),
        format: Some(format.clone()),
        action: "install".to_string(),
        status: "ready".to_string(),
        cause: format!("新安装：{target_name} 尚未配置 {}", stored.name),
        reason: None,
        missing_secrets: Vec::new(),
        missing_local_paths: Vec::new(),
        entry: None,
        launch: None,
        observed: observed_file(&config_path),
        selectable: true,
        default_selected: true,
        result: None,
        result_reason: None,
    };
    if !contained_in_isolation(&config_path) {
        item.status = "blocked".to_string();
        item.reason = Some("配置文件路径不在隔离根目录内，未写入".to_string());
        item.selectable = false;
        item.default_selected = false;
        return Ok(item);
    }
    if agent.agent_type == AgentType::Custom {
        if let Err(error) = crate::custom_harness::check_mcp_file_matches_format(agent) {
            item.status = "blocked".to_string();
            item.reason = Some(error.to_string());
            item.selectable = false;
            item.default_selected = false;
            return Ok(item);
        }
    }

    let text = match fs::read_to_string(&config_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            item.status = "blocked".to_string();
            item.reason = Some(format!("配置文件不可读，未改动：{error}"));
            item.selectable = false;
            item.default_selected = false;
            return Ok(item);
        }
    };
    let existing = match mcp_config_edit::read(dialect, &text, &stored.name) {
        Ok(existing) => existing.map(|entry| mcp_config_edit::normalized(dialect, &entry.config)),
        Err(error) => {
            item.status = "blocked".to_string();
            item.reason = Some(format!("配置文件无法解析，未改动：{error}"));
            item.selectable = false;
            item.default_selected = false;
            return Ok(item);
        }
    };
    if let Ok(config) = config_from_stored(stored) {
        if let Some(reason) = mcp_config_edit::refusal(dialect, &text, &config) {
            item.status = "blocked".to_string();
            item.reason = Some(reason);
            item.selectable = false;
            item.default_selected = false;
            return Ok(item);
        }
    }

    let source_fingerprint = source_fingerprint(stored, &format, local)?;
    let record = records.iter().find(|record| {
        record.server.to_lowercase() == stored.name.to_lowercase()
            && record.agent_id == agent.id
            && record.config_path == config_path_text
    });
    let before = record.zip(existing.as_ref()).map(|(record, entry)| {
        let mut entry = entry.clone();
        mask_entry(&mut entry, &record.secret_fields);
        entry
    });
    if let Some(record) = record {
        match existing {
            None => {
                item.action = "install".to_string();
                item.cause = "重新写入：条目已不在配置文件中".to_string();
            }
            Some(existing_entry) => {
                let entry_fingerprint =
                    masked_entry_fingerprint(&existing_entry, &record.secret_fields, &format)?;
                if entry_fingerprint == record.entry_fingerprint {
                    if source_fingerprint == record.source_fingerprint {
                        if let Some(filled_at) =
                            refilled_at_after_write(local, &stored.name, &record.written_at)
                        {
                            item.action = "update".to_string();
                            item.cause = format!(
                                "重写：本机重新填写了密钥或本机路径（填写于 {filled_at}，晚于上次写入 {}），需要重写配置",
                                record.written_at
                            );
                        } else {
                            item.action = "keep".to_string();
                            item.status = "unchanged".to_string();
                            item.cause = "已是最新：配置与本程序写入记录一致".to_string();
                            item.selectable = false;
                            item.default_selected = false;
                        }
                    } else {
                        item.action = "update".to_string();
                        item.cause = "更新：资源库配置已变化".to_string();
                    }
                } else {
                    item.status = "blocked".to_string();
                    item.reason = Some("条目在本程序写入后被修改，不覆盖".to_string());
                    item.selectable = false;
                    item.default_selected = false;
                }
            }
        }
    } else if existing.is_some() {
        item.status = "blocked".to_string();
        item.reason = Some(format!(
            "配置文件中已有同名条目「{}」，不是本程序写入，保持不变",
            stored.name
        ));
        item.selectable = false;
        item.default_selected = false;
    }

    let masked_config = config_from_stored(stored)?;
    item.entry = Some(mcp_config_edit::render(
        dialect,
        &stored.name,
        &masked_config,
    )?);

    if matches!(item.action.as_str(), "install" | "update") && item.status != "blocked" {
        let (missing_secrets, missing_local_paths) =
            mcp_library::missing_fields(stored, service.secrets.as_ref(), local)?;
        if !missing_secrets.is_empty() || !missing_local_paths.is_empty() {
            let fields = missing_secrets
                .iter()
                .chain(missing_local_paths.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join("、");
            item.status = "pendingFill".to_string();
            item.reason = Some(format!(
                "待补填：{fields}；用 library-mcp-fill 在本机补填后重新预览"
            ));
            item.missing_secrets = missing_secrets;
            item.missing_local_paths = missing_local_paths;
            item.selectable = false;
            item.default_selected = false;
        }
    }
    if item.selectable {
        item.launch = Some(serde_json::json!({
            "before": before,
            "after": launch_after(stored, local),
        }));
    }
    Ok(item)
}

fn block_remove_item(item: &mut McpDistributionItem, reason: String) {
    item.status = "blocked".to_string();
    item.reason = Some(reason);
    item.selectable = false;
    item.default_selected = false;
}

fn build_remove_item(
    service: &AppService,
    pair: &PairRequest,
    agents: &[AgentProfile],
    records: &[McpInstallRecord],
) -> AppResult<McpDistributionItem> {
    let fallback_name = target_fallback_name(&pair.target);
    let Some(agent) = agents
        .iter()
        .find(|agent| target_for_agent(agent).as_deref() == Some(pair.target.as_str()))
    else {
        return Ok(blocked_item(
            pair,
            fallback_name.clone(),
            "remove",
            format!("移除：请求从 {fallback_name} 移除 {}", pair.server),
            missing_harness_reason(service, &pair.target)?,
        ));
    };
    let target_name = agent_display_name(agent);
    let dialect = match format_for_agent(agent) {
        Ok(Some(dialect)) => dialect,
        Ok(None) => {
            return Ok(blocked_item(
                pair,
                target_name.clone(),
                "remove",
                format!("移除：请求从 {target_name} 移除 {}", pair.server),
                format!("暂不支持写入 {target_name} 的 MCP 配置"),
            ))
        }
        Err(reason) => {
            return Ok(blocked_item(
                pair,
                target_name.clone(),
                "remove",
                format!("移除：请求从 {target_name} 移除 {}", pair.server),
                reason,
            ))
        }
    };
    let format = dialect.name.to_string();
    let Some(config_path) = crate::mcp_service::mcp_config_path_for(agent) else {
        return Ok(blocked_item(
            pair,
            target_name.clone(),
            "remove",
            format!("移除：请求从 {target_name} 移除 {}", pair.server),
            format!("无法确定 {target_name} 的 MCP 配置路径"),
        ));
    };
    let config_path_text = config_path.to_string_lossy().to_string();
    let record = records.iter().find(|record| {
        record.server.to_lowercase() == pair.server.to_lowercase()
            && record.agent_id == agent.id
            && record.config_path == config_path_text
    });
    let server_name = record
        .map(|record| record.server.clone())
        .unwrap_or_else(|| pair.server.clone());
    let mut item = McpDistributionItem {
        id: format!("{}@{}", pair.server, pair.target),
        server: server_name.clone(),
        target: pair.target.clone(),
        target_name: target_name.clone(),
        agent_id: Some(agent.id.clone()),
        config_path: Some(config_path_text.clone()),
        format: Some(format.clone()),
        action: "remove".to_string(),
        status: "ready".to_string(),
        cause: format!("移除：请求从 {target_name} 移除 {server_name}"),
        reason: None,
        missing_secrets: Vec::new(),
        missing_local_paths: Vec::new(),
        entry: None,
        launch: None,
        observed: observed_file(&config_path),
        selectable: true,
        default_selected: false,
        result: None,
        result_reason: None,
    };
    if !contained_in_isolation(&config_path) {
        block_remove_item(
            &mut item,
            "配置文件路径不在隔离根目录内，未移除".to_string(),
        );
        return Ok(item);
    }
    if agent.agent_type == AgentType::Custom {
        if let Err(error) = crate::custom_harness::check_mcp_file_matches_format(agent) {
            block_remove_item(&mut item, error.to_string());
            return Ok(item);
        }
    }
    let text = match fs::read_to_string(&config_path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            block_remove_item(&mut item, format!("配置文件不可读，未移除：{error}"));
            return Ok(item);
        }
    };
    let existing = match mcp_config_edit::read(dialect, &text, &server_name) {
        Ok(existing) => existing.map(|entry| mcp_config_edit::normalized(dialect, &entry.config)),
        Err(error) => {
            block_remove_item(&mut item, format!("配置文件无法解析，未改动：{error}"));
            return Ok(item);
        }
    };
    let Some(record) = record else {
        block_remove_item(&mut item, "本程序没有写入过该条目，不移除".to_string());
        return Ok(item);
    };
    match existing {
        None => {
            item.cause = "条目已不在配置文件中，只清除写入记录".to_string();
        }
        Some(mut existing_entry) => {
            let entry_fingerprint =
                masked_entry_fingerprint(&existing_entry, &record.secret_fields, &format)?;
            if entry_fingerprint != record.entry_fingerprint {
                block_remove_item(&mut item, "条目在本程序写入后被修改，不移除".to_string());
            } else {
                mask_entry(&mut existing_entry, &record.secret_fields);
                item.launch = Some(serde_json::json!({"before": existing_entry, "after": null}));
            }
        }
    }
    Ok(item)
}

fn finish_preview(
    targets: &[PairRequest],
    removes: &[PairRequest],
    items: Vec<McpDistributionItem>,
) -> AppResult<McpDistributionOutput> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Fingerprint<'a> {
        format_version: u32,
        targets: &'a [PairFingerprint<'a>],
        removes: &'a [PairFingerprint<'a>],
        items: &'a [McpDistributionItem],
    }
    #[derive(Serialize)]
    struct PairFingerprint<'a> {
        server: &'a str,
        target: &'a str,
    }
    let target_fps = targets
        .iter()
        .map(|pair| PairFingerprint {
            server: &pair.server,
            target: &pair.target,
        })
        .collect::<Vec<_>>();
    let remove_fps = removes
        .iter()
        .map(|pair| PairFingerprint {
            server: &pair.server,
            target: &pair.target,
        })
        .collect::<Vec<_>>();
    let fingerprint = crate::hash::stable_fingerprint(&Fingerprint {
        format_version: 1,
        targets: &target_fps,
        removes: &remove_fps,
        items: &items,
    })?;

    let mut groups: Vec<McpDistributionGroup> = Vec::new();
    for item in &items {
        let position = groups.iter().position(|group| group.target == item.target);
        let group_index = match position {
            Some(index) => index,
            None => {
                groups.push(McpDistributionGroup {
                    target: item.target.clone(),
                    target_name: item.target_name.clone(),
                    agent_id: item.agent_id.clone(),
                    config_path: item.config_path.clone(),
                    format: item.format.clone(),
                    items: Vec::new(),
                });
                groups.len() - 1
            }
        };
        groups[group_index].items.push(item.id.clone());
    }

    Ok(McpDistributionOutput {
        executed: false,
        preview_id: format!("mp-{}", &fingerprint[..32]),
        groups,
        items,
        summary: None,
    })
}

fn generate_preview(
    service: &AppService,
    loc: &LegacyLocations,
    stored: &[StoredServer],
    target_pairs: &[PairRequest],
    remove_pairs: &[PairRequest],
) -> AppResult<McpDistributionOutput> {
    mcp_library::require_library(service)?;
    let local = mcp_library::read_local_file(&service.data_dir())?;
    let records = read_records(&service.data_dir())?;
    let (targets, removes) = normalize_request(loc, stored, target_pairs, remove_pairs)?;
    let agents = service.list_agents()?;
    let mut items = Vec::new();
    for pair in &targets {
        let server = mcp_library::find_stored(stored, &pair.server)
            .expect("normalize_request 已检查目标服务")
            .clone();
        items.push(build_install_item(
            service,
            pair,
            &server,
            &agents,
            &records.installs,
            &local,
        )?);
    }
    for pair in &removes {
        items.push(build_remove_item(service, pair, &agents, &records.installs)?);
    }
    finish_preview(&targets, &removes, items)
}

/// 执行前的全部校验：预览编号与勾选项；返回要执行的项。
pub(crate) fn check_confirmation(
    preview: &McpDistributionOutput,
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<BTreeSet<String>> {
    if preview_id != preview.preview_id {
        return Err(AppError::Message(format!(
            "预览编号已失效，需要重新确认；新的预览编号：{}",
            preview.preview_id
        )));
    }
    let mut selected = preview
        .items
        .iter()
        .filter(|item| item.default_selected)
        .map(|item| item.id.clone())
        .collect::<BTreeSet<_>>();
    for id in select.iter().chain(deselect.iter()) {
        let Some(item) = preview.items.iter().find(|item| &item.id == id) else {
            return Err(AppError::Message(format!("预览中没有勾选项：{id}")));
        };
        if !item.selectable {
            return Err(AppError::Message(format!("预览项不可勾选：{id}")));
        }
    }
    for id in select {
        selected.insert(id.clone());
    }
    for id in deselect {
        selected.remove(id);
    }
    Ok(selected)
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    let temporary = path.with_file_name(format!(
        ".{}.{}.tmp",
        file_name,
        uuid::Uuid::new_v4().simple()
    ));
    let result = (|| -> AppResult<()> {
        fs::write(&temporary, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(metadata) = fs::metadata(path) {
                fs::set_permissions(
                    &temporary,
                    std::fs::Permissions::from_mode(metadata.permissions().mode()),
                )?;
            }
        }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn record_for_item(
    service: &AppService,
    item: &McpDistributionItem,
    server: &StoredServer,
    local: &LocalFile,
    rendered_text: &str,
) -> AppResult<McpInstallRecord> {
    let format = item.format.clone().unwrap_or_default();
    let dialect = dialect_for_item(service, item)
        .ok_or_else(|| AppError::Message("无法确定 MCP 配置格式".to_string()))?;
    let entry = mcp_config_edit::read(dialect, rendered_text, &server.name)
        .map_err(AppError::Message)?
        .map(|entry| mcp_config_edit::normalized(dialect, &entry.config))
        .ok_or_else(|| AppError::Message("写入后的 MCP 条目无法读取".to_string()))?;
    Ok(McpInstallRecord {
        server: server.name.clone(),
        target: item.target.clone(),
        agent_id: item.agent_id.clone().unwrap_or_default(),
        config_path: item.config_path.clone().unwrap_or_default(),
        format: format.clone(),
        secret_fields: server.secrets.clone(),
        source_fingerprint: source_fingerprint(server, &format, local)?,
        entry_fingerprint: masked_entry_fingerprint(&entry, &server.secrets, &format)?,
        written_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    })
}

fn restore_original_file(path: &Path, original_bytes: &Option<Vec<u8>>) -> Result<(), String> {
    match original_bytes {
        Some(bytes) => atomic_write_bytes(path, bytes).map_err(|error| error.to_string()),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        },
    }
}

fn execute_preview(
    service: &AppService,
    stored: &[StoredServer],
    mut output: McpDistributionOutput,
    selected: &BTreeSet<String>,
) -> AppResult<McpDistributionOutput> {
    output.executed = true;
    let mut group_keys: Vec<String> = Vec::new();
    let mut grouped: Vec<Vec<usize>> = Vec::new();
    for (index, item) in output.items.iter_mut().enumerate() {
        if !selected.contains(&item.id) {
            item.result = Some("skipped".to_string());
            item.result_reason = Some(if item.selectable {
                "未勾选，未执行".to_string()
            } else {
                item.reason
                    .clone()
                    .unwrap_or_else(|| "不可勾选，未执行".to_string())
            });
            continue;
        }
        if !matches!(item.action.as_str(), "install" | "update" | "remove")
            || item.status != "ready"
        {
            item.result = Some("skipped".to_string());
            item.result_reason = Some(
                item.reason
                    .clone()
                    .unwrap_or_else(|| "该项当前不可执行".to_string()),
            );
            continue;
        }
        let key = item.config_path.clone().unwrap_or_default();
        match group_keys.iter().position(|candidate| candidate == &key) {
            Some(group) => grouped[group].push(index),
            None => {
                group_keys.push(key);
                grouped.push(vec![index]);
            }
        }
    }

    let local = mcp_library::read_local_file(&service.data_dir())?;
    let mut records = read_records(&service.data_dir())?;
    for (group_index, indices) in grouped.into_iter().enumerate() {
        let path = PathBuf::from(&group_keys[group_index]);
        let expected_observed = output.items[indices[0]].observed.clone();
        if observed_file(&path) != expected_observed {
            for index in indices {
                output.items[index].result = Some("failed".to_string());
                output.items[index].result_reason =
                    Some("执行前配置文件已变化，未写入".to_string());
            }
            continue;
        }
        let original_bytes = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let original_text = match String::from_utf8(original_bytes.clone().unwrap_or_default()) {
            Ok(text) => text,
            Err(_) => {
                for index in indices {
                    output.items[index].result = Some("failed".to_string());
                    output.items[index].result_reason =
                        Some("配置文件不是有效 UTF-8，未写入".to_string());
                }
                continue;
            }
        };
        let mut text = original_text.clone();
        let mut record_changes: Vec<(usize, Option<McpInstallRecord>)> = Vec::new();
        let mut completed = Vec::new();
        let mut config_changed = false;
        for index in indices {
            let item = output.items[index].clone();
            if matches!(item.action.as_str(), "install" | "update") {
                let Some(server) = mcp_library::find_stored(stored, &item.server).cloned() else {
                    output.items[index].result = Some("failed".to_string());
                    output.items[index].result_reason =
                        Some(format!("资源库中没有名为「{}」的 MCP 服务", item.server));
                    continue;
                };
                let outcome = (|| -> AppResult<String> {
                    let resolved = if server.origin == SELF_ORIGIN {
                        config_from_stored(&server)?
                    } else {
                        mcp_library::resolve_server_for_write(service, &server.name)?
                    };
                    let dialect = dialect_for_item(service, &item)
                        .ok_or_else(|| AppError::Message("无法确定 MCP 配置格式".to_string()))?;
                    mcp_config_edit::upsert(dialect, &text, &server.name, &resolved)
                        .map_err(AppError::Message)
                })();
                match outcome {
                    Ok(next_text) => match record_for_item(service, &item, &server, &local, &next_text) {
                        Ok(record) => {
                            text = next_text;
                            record_changes.push((index, Some(record)));
                            completed.push(index);
                            config_changed = true;
                        }
                        Err(error) => {
                            output.items[index].result = Some("failed".to_string());
                            output.items[index].result_reason = Some(error.to_string());
                        }
                    },
                    Err(error) => {
                        output.items[index].result = Some("failed".to_string());
                        output.items[index].result_reason = Some(error.to_string());
                    }
                }
            } else {
                let outcome = (|| -> Result<Option<String>, String> {
                    let Some(dialect) = dialect_for_item(service, &item) else {
                        return Err("无法确定 MCP 配置格式".to_string());
                    };
                    if mcp_config_edit::read(dialect, &text, &item.server)?.is_none() {
                        Ok(None)
                    } else {
                        mcp_config_edit::remove(dialect, &text, &item.server).map(Some)
                    }
                })();
                match outcome {
                    Ok(Some(next_text)) => {
                        text = next_text;
                        record_changes.push((index, None));
                        completed.push(index);
                        config_changed = true;
                    }
                    Ok(None) => {
                        record_changes.push((index, None));
                        completed.push(index);
                    }
                    Err(error) => {
                        output.items[index].result = Some("failed".to_string());
                        output.items[index].result_reason = Some(error);
                    }
                }
            }
        }
        if completed.is_empty() {
            continue;
        }
        if config_changed {
            if let Err(error) = crate::library::fail_point("mcp-distribution:write")
                .and_then(|()| atomic_write_bytes(&path, text.as_bytes()))
            {
                for index in completed {
                    output.items[index].result = Some("failed".to_string());
                    output.items[index].result_reason = Some(error.to_string());
                }
                continue;
            }
        }
        let mut group_records = records.clone();
        for (index, change) in &record_changes {
            match change {
                Some(record) => {
                    group_records.installs.retain(|existing| {
                        !(existing.server.to_lowercase() == record.server.to_lowercase()
                            && existing.agent_id == record.agent_id
                            && existing.config_path == record.config_path)
                    });
                    group_records.installs.push(record.clone());
                }
                None => {
                    let item = &output.items[*index];
                    let agent_id = item.agent_id.clone().unwrap_or_default();
                    let config_path = item.config_path.clone().unwrap_or_default();
                    group_records.installs.retain(|existing| {
                        !(existing.server.to_lowercase() == item.server.to_lowercase()
                            && existing.agent_id == agent_id
                            && existing.config_path == config_path)
                    });
                }
            }
        }
        if let Err(error) = write_records(&service.data_dir(), &group_records) {
            let restore_error = if config_changed {
                restore_original_file(&path, &original_bytes).err()
            } else {
                None
            };
            let reason = match restore_error {
                Some(restore_error) => {
                    format!("写入记录失败，且配置文件恢复失败：{error}；{restore_error}")
                }
                None => format!("写入失败，配置文件已恢复原样：{error}"),
            };
            for index in completed {
                output.items[index].result = Some("failed".to_string());
                output.items[index].result_reason = Some(reason.clone());
            }
            continue;
        }
        records = group_records;
        for index in completed {
            output.items[index].result = Some("succeeded".to_string());
            output.items[index].result_reason = None;
        }
    }

    let mut summary = McpDistributionSummary {
        succeeded: 0,
        skipped: 0,
        failed: 0,
    };
    for item in &output.items {
        match item.result.as_deref() {
            Some("succeeded") => summary.succeeded += 1,
            Some("failed") => summary.failed += 1,
            _ => summary.skipped += 1,
        }
    }
    output.summary = Some(summary);
    Ok(output)
}

fn print_human(output: &McpDistributionOutput) {
    for group in &output.groups {
        println!("{}", group.target_name);
        for id in &group.items {
            let Some(item) = output.items.iter().find(|item| &item.id == id) else {
                continue;
            };
            if output.executed {
                let result = match item.result.as_deref() {
                    Some("succeeded") => "成功",
                    Some("failed") => "失败",
                    _ => "跳过",
                };
                println!("  {result} {}：{}", item.id, item.cause);
            } else {
                let checked = if item.default_selected { "[x]" } else { "[ ]" };
                let status = match item.status.as_str() {
                    "pendingFill" => "待补填",
                    "blocked" => "已阻止",
                    "unchanged" => "已是最新",
                    _ => "可执行",
                };
                println!(
                    "  {checked} {} {} {status}：{}",
                    item.id, item.action, item.cause
                );
            }
            let reason = if output.executed {
                item.result_reason.as_ref()
            } else {
                item.reason.as_ref()
            };
            if let Some(reason) = reason {
                println!("    {}", crate::external_view::error_text(reason));
            }
        }
    }
    if output.executed {
        if let Some(summary) = &output.summary {
            println!(
                "汇总：成功 {}，跳过 {}，失败 {}",
                summary.succeeded, summary.skipped, summary.failed
            );
        }
    } else {
        println!("预览编号：{}", output.preview_id);
        println!(
            "确认方式：重复同样参数并加 --preview-id {}",
            output.preview_id
        );
    }
}

pub fn preview_mcp_distribution(
    service: &AppService,
    targets: &[String],
    removes: &[String],
) -> AppResult<McpDistributionOutput> {
    let mut target_pairs = Vec::new();
    for value in targets {
        target_pairs.push(parse_pair(Some(value), "--target")?);
    }
    let mut remove_pairs = Vec::new();
    for value in removes {
        remove_pairs.push(parse_pair(Some(value), "--remove")?);
    }
    let locations = LegacyLocations::from_env()?;
    let stored = mcp_library::list_stored_servers(&service.data_dir())?;
    generate_preview(service, &locations, &stored, &target_pairs, &remove_pairs)
}

pub fn confirm_mcp_distribution(
    service: &AppService,
    targets: &[String],
    removes: &[String],
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<McpDistributionOutput> {
    let mut target_pairs = Vec::new();
    for value in targets {
        target_pairs.push(parse_pair(Some(value), "--target")?);
    }
    let mut remove_pairs = Vec::new();
    for value in removes {
        remove_pairs.push(parse_pair(Some(value), "--remove")?);
    }
    let locations = LegacyLocations::from_env()?;
    let stored = mcp_library::list_stored_servers(&service.data_dir())?;
    let preview = generate_preview(service, &locations, &stored, &target_pairs, &remove_pairs)?;
    let selected = check_confirmation(&preview, preview_id, select, deselect)?;
    execute_preview(service, &stored, preview, &selected)
}

/// 把本程序的 MCP 服务写进各 Harness 时用的条目名；它不进资源库。
pub const SELF_SERVER: &str = "skills-manager";
const SELF_ORIGIN: &str = "self";

/// 本程序的 MCP 服务：当前程序加 `mcp` 参数，没有密钥。
fn self_server() -> AppResult<StoredServer> {
    let program = std::env::current_exe()?;
    Ok(StoredServer {
        format_version: 1,
        name: SELF_SERVER.to_string(),
        transport: "stdio".to_string(),
        command: Some(program.to_string_lossy().to_string()),
        args: vec!["mcp".to_string()],
        env: BTreeMap::new(),
        url: None,
        headers: BTreeMap::new(),
        secrets: Vec::new(),
        local_paths: Vec::new(),
        origin: SELF_ORIGIN.to_string(),
        added_at: String::new(),
    })
}

fn self_pairs(targets: &[String]) -> Vec<PairRequest> {
    targets
        .iter()
        .map(|target| PairRequest {
            server: SELF_SERVER.to_string(),
            target: target.clone(),
        })
        .collect()
}

/// 只读预览：把本程序接入或移出所选 Harness。规则与其他 MCP 分发相同，别人写的同名条目不覆盖。
pub fn preview_self_registration(
    service: &AppService,
    targets: &[String],
    removes: &[String],
) -> AppResult<McpDistributionOutput> {
    let locations = LegacyLocations::from_env()?;
    let stored = [self_server()?];
    let (targets, removes) = (self_pairs(targets), self_pairs(removes));
    generate_preview(service, &locations, &stored, &targets, &removes)
}

pub fn confirm_self_registration(
    service: &AppService,
    targets: &[String],
    removes: &[String],
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<McpDistributionOutput> {
    let preview = preview_self_registration(service, targets, removes)?;
    let selected = check_confirmation(&preview, preview_id, select, deselect)?;
    execute_preview(service, &[self_server()?], preview, &selected)
}

fn pair_arguments(pairs: &[PairRequest]) -> Vec<String> {
    pairs
        .iter()
        .map(|pair| format!("{}={}", pair.server, pair.target))
        .collect()
}

pub fn cli_library_mcp_distribute(args: &[String]) -> AppResult<()> {
    let request = parse_cli(args)?;
    let service = AppService::new()?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::McpDistribute {
        targets: pair_arguments(&request.targets),
        removes: pair_arguments(&request.removes),
        choice: crate::cli::cli_choice(request.preview_id, request.select, request.deselect),
    };
    let ctx = crate::change_gate::Ctx::new(&locations, Some(&service));
    let show = || {
        print_human(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(output) = crate::cli::submit_with(&ctx, &op, request.json, show)? else {
        return Ok(());
    };
    if request.json {
        crate::cli::print_json(&output)?;
    } else {
        print_human(&output);
    }
    Ok(())
}
