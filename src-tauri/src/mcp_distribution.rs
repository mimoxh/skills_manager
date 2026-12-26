//! 工单 #25：MCP 资源库到 Harness 配置的分发预览与按编号确认执行。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
    library_install::contained_in_isolation,
    mcp_config_edit::{self, NormalizedMcpEntry},
    mcp_dialect::{self, Dialect},
    mcp_library::{self, config_from_stored, LocalFile, StoredServer},
    mcp_spec::{self, canonical_target},
    models::{AgentProfile, AgentType, McpServerConfig, McpTransport},
    service::AppService,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

mod execute;
mod plan;
mod restore;
use execute::execute;
use plan::{Planner, Step, Work};
pub use restore::{cli_library_mcp_backups, cli_library_mcp_restore, Restored};
pub(crate) use restore::{confirm_restore, preview_restore};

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
    /// 写之前要让本人知道的事。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// 会把真实密钥明文写进配置文件；有它时默认不勾选。只含字段名和变量名。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plaintext_fields: Vec<String>,
    pub observed: String,
    pub selectable: bool,
    pub default_selected: bool,
    /// 改写前那份配置的备份编号，可用 `library-mcp-restore` 恢复。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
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
    let name = |record: &McpInstallRecord| {
        let agent = agents.iter().find(|agent| agent.id == record.agent_id)?;
        let endpoints = crate::mcp_spec::endpoints(agent).ok()?;
        let endpoint = endpoints
            .into_iter()
            .find(|endpoint| endpoint.target == record.target);
        Some(endpoint.map_or_else(|| agent.name.clone(), |endpoint| endpoint.name))
    };
    Ok(installs
        .into_iter()
        .map(|record| McpInstallView {
            target_name: name(&record).unwrap_or_else(|| mcp_spec::target_name(&record.target)),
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

/// 只读预览，和执行每一项要用的内容。
fn generate_preview(
    service: &AppService,
    loc: &LegacyLocations,
    stored: &[StoredServer],
    target_pairs: &[PairRequest],
    remove_pairs: &[PairRequest],
) -> AppResult<(McpDistributionOutput, Vec<Option<Work>>)> {
    mcp_library::require_library(service)?;
    let (targets, removes) = normalize_request(loc, stored, target_pairs, remove_pairs)?;
    let planner = Planner::new(service, stored)?;
    let installs = targets.iter().map(|pair| planner.install(pair));
    let steps = installs.chain(removes.iter().map(|pair| planner.remove(pair)));
    let steps = steps.collect::<AppResult<Vec<Step>>>()?;
    let (items, works) = steps.into_iter().map(|step| (step.item, step.work)).unzip();
    Ok((finish_preview(&targets, &removes, items)?, works))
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
            if output.executed {
                if let Some(backup) = &item.backup {
                    println!("    原配置已加密备份：{backup}");
                }
                continue;
            }
            for note in item.warning.iter().chain(&item.notes) {
                println!("    注意：{note}");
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

fn pairs(values: &[String], flag: &str) -> AppResult<Vec<PairRequest>> {
    values
        .iter()
        .map(|value| parse_pair(Some(value), flag))
        .collect()
}

pub fn preview_mcp_distribution(
    service: &AppService,
    targets: &[String],
    removes: &[String],
) -> AppResult<McpDistributionOutput> {
    let stored = mcp_library::list_stored_servers(&service.data_dir())?;
    let (targets, removes) = (pairs(targets, "--target")?, pairs(removes, "--remove")?);
    let locations = LegacyLocations::from_env()?;
    Ok(generate_preview(service, &locations, &stored, &targets, &removes)?.0)
}

pub fn confirm_mcp_distribution(
    service: &AppService,
    targets: &[String],
    removes: &[String],
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<McpDistributionOutput> {
    let stored = mcp_library::list_stored_servers(&service.data_dir())?;
    let (targets, removes) = (pairs(targets, "--target")?, pairs(removes, "--remove")?);
    let locations = LegacyLocations::from_env()?;
    let (preview, works) = generate_preview(service, &locations, &stored, &targets, &removes)?;
    let selected = check_confirmation(&preview, preview_id, select, deselect)?;
    execute(service, preview, works, &selected)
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
    let (targets, removes) = (self_pairs(targets), self_pairs(removes));
    let locations = LegacyLocations::from_env()?;
    Ok(generate_preview(service, &locations, &[self_server()?], &targets, &removes)?.0)
}

pub fn confirm_self_registration(
    service: &AppService,
    targets: &[String],
    removes: &[String],
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<McpDistributionOutput> {
    let (targets, removes) = (self_pairs(targets), self_pairs(removes));
    let locations = LegacyLocations::from_env()?;
    let stored = [self_server()?];
    let (preview, works) = generate_preview(service, &locations, &stored, &targets, &removes)?;
    let selected = check_confirmation(&preview, preview_id, select, deselect)?;
    execute(service, preview, works, &selected)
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
