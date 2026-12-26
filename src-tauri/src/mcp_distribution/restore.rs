//! 把一份配置恢复到备份时的内容，连同本程序当时的写入记录：恢复之后还能照常更新和移除。

use super::{execute::Store, *};
use crate::{
    mcp_backups::BackupInfo,
    mcp_config_file::{self, Opened},
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreview {
    pub id: String,
    pub preview_id: String,
    pub config_path: String,
    pub created_at: String,
    /// 恢复后会变化的 MCP 服务，只列名字。
    pub servers: ServerChanges,
    /// 现在的内容和备份一样。
    #[serde(skip)]
    pub unchanged: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ServerChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Restored {
    pub id: String,
    pub config_path: String,
    pub restored: bool,
    /// 恢复之前那份内容的备份编号。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

fn load(service: &AppService, id: &str) -> AppResult<(Store, BackupInfo, String)> {
    mcp_library::require_library(service)?;
    let store = Store::open(service)?;
    let (info, bytes) = store.backups.load(id)?;
    let text = String::from_utf8_lossy(&bytes).to_string();
    if !contained_in_isolation(Path::new(&info.config_path)) {
        return Err(AppError::Message(
            "配置文件路径不在隔离根目录内，未恢复".to_string(),
        ));
    }
    Ok((store, info, text))
}

/// 只读预览。
pub(crate) fn preview_restore(service: &AppService, id: &str) -> AppResult<RestorePreview> {
    let (_, info, text) = load(service, id)?;
    let current = mcp_config_file::read(Path::new(&info.config_path))?;
    let servers = |text: &str| -> AppResult<BTreeMap<String, String>> {
        let dialect = mcp_dialect::named(&info.format);
        let entries = dialect.and_then(|dialect| mcp_config_edit::read_all(dialect, text).ok());
        let shown = entries.unwrap_or_default().into_iter().map(|entry| {
            let fingerprint = crate::hash::stable_fingerprint(&entry.config)?;
            Ok((entry.config.name, fingerprint))
        });
        shown.collect()
    };
    let (before, after) = (
        servers(current.as_deref().unwrap_or_default())?,
        servers(&text)?,
    );
    let mut changes = ServerChanges::default();
    for name in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let list = match (before.get(name), after.get(name)) {
            (None, _) => &mut changes.added,
            (_, None) => &mut changes.removed,
            (before, after) if before != after => &mut changes.changed,
            _ => continue,
        };
        list.push(name.clone());
    }
    let binding = serde_json::json!({"id": info.id, "servers": changes});
    let fingerprint = crate::hash::stable_fingerprint(&binding)?;
    Ok(RestorePreview {
        id: info.id,
        preview_id: format!("mr-{}", &fingerprint[..32]),
        config_path: info.config_path,
        created_at: info.created_at,
        servers: changes,
        unchanged: current.is_some_and(|current| current == text),
    })
}

pub(crate) fn confirm_restore(
    service: &AppService,
    id: &str,
    preview_id: &str,
) -> AppResult<Restored> {
    let preview = preview_restore(service, id)?;
    if preview.preview_id != preview_id {
        return Err(AppError::Message(
            "预览之后 MCP 服务又变化了，未恢复；请重新预览".to_string(),
        ));
    }
    let (mut store, info, text) = load(service, id)?;
    let path = Path::new(&info.config_path);
    let agents = service.list_agents_with(true)?;
    let mut endpoints = agents
        .iter()
        .flat_map(|agent| mcp_spec::endpoints(agent).unwrap_or_default());
    let locked_by = endpoints.find_map(|endpoint| endpoint.locked_by(path));
    let opened = Opened::open(path, locked_by.as_deref())?;
    let mut records = store.records.clone();
    records
        .installs
        .retain(|record| record.config_path != info.config_path);
    records.installs.extend(info.records);
    let backup = store.commit(&opened, &info.format, &text, records)?;
    Ok(Restored {
        id: info.id,
        config_path: info.config_path,
        restored: true,
        backup,
    })
}

fn parse(args: &[String], usage: &str, wanted: usize) -> AppResult<(Vec<String>, bool)> {
    let (flags, values): (Vec<_>, Vec<_>) = args.iter().cloned().partition(|a| a.starts_with("--"));
    if values.len() != wanted || flags.iter().any(|flag| flag != "--json") {
        return Err(AppError::Message(format!("用法: skills-manager {usage}")));
    }
    Ok((values, !flags.is_empty()))
}

/// 列出改写工具配置前留下的备份，新的在前。
pub fn cli_library_mcp_backups(args: &[String]) -> AppResult<()> {
    let (_, json) = parse(args, "library-mcp-backups [--json]", 0)?;
    let list = Store::open(&AppService::new()?)?.backups.list()?;
    if json {
        let shown = |info: BackupInfo| {
            serde_json::json!({
                "id": info.id,
                "configPath": info.config_path,
                "createdAt": info.created_at,
            })
        };
        return crate::cli::print_json(&list.into_iter().map(shown).collect::<Vec<_>>());
    }
    for info in &list {
        println!("{}  {}  {}", info.id, info.created_at, info.config_path);
    }
    if list.is_empty() {
        println!("还没有备份：改写工具的 MCP 配置之前会自动留一份");
    }
    Ok(())
}

pub fn cli_library_mcp_restore(args: &[String]) -> AppResult<()> {
    let (mut id, json) = parse(args, "library-mcp-restore <备份编号> [--json]", 1)?;
    let service = AppService::new()?;
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::McpConfigRestore { id: id.remove(0) };
    let ctx = crate::change_gate::Ctx::new(&locations, Some(&service));
    let show = || {
        let preview = preview_restore(&service, &op.id)?;
        println!(
            "把 {} 恢复到 {} 的内容",
            preview.config_path, preview.created_at
        );
        let ServerChanges {
            added,
            removed,
            changed,
        } = preview.servers;
        for (label, names) in [("多出", added), ("去掉", removed), ("改变", changed)] {
            if !names.is_empty() {
                println!("  会{label} MCP 服务：{}", names.join("、"));
            }
        }
        Ok(())
    };
    let Some(done) = crate::cli::submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    if json {
        return crate::cli::print_json(&done);
    }
    match &done.backup {
        Some(backup) => println!("已恢复 {}；恢复前的内容备份为 {backup}", done.config_path),
        None => println!("{} 和备份一样，没有改动", done.config_path),
    }
    Ok(())
}
