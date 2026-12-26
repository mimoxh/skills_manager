//! 执行勾选的项：同一个配置文件只写一次，先备份再替换；写不成或记不下来就恢复原样。

use super::{
    plan::{is_untouched, observe, Work},
    *,
};
use crate::{mcp_backups::Backups, mcp_config_file::Opened};

pub(super) fn execute(
    service: &AppService,
    mut output: McpDistributionOutput,
    works: Vec<Option<Work>>,
    selected: &BTreeSet<String>,
) -> AppResult<McpDistributionOutput> {
    let mut store = Store::open(service)?;
    let mut files: Vec<(PathBuf, Vec<(usize, Work)>)> = Vec::new();
    for (index, work) in works.into_iter().enumerate() {
        let item = &mut output.items[index];
        let chosen = selected.contains(&item.id);
        let Some(work) = work.filter(|_| chosen) else {
            let default = if item.selectable {
                "未勾选，未执行"
            } else {
                "该项当前不可执行"
            };
            item.result = Some("skipped".to_string());
            item.result_reason = Some(item.reason.clone().unwrap_or_else(|| default.to_string()));
            continue;
        };
        match files.iter_mut().find(|(path, _)| *path == work.path) {
            Some((_, works)) => works.push((index, work)),
            None => files.push((work.path.clone(), vec![(index, work)])),
        }
    }
    for (path, works) in files {
        let mut done = Vec::new();
        let written = write_file(&mut store, &mut output.items, &path, &works, &mut done);
        for index in done {
            let item = &mut output.items[index];
            match &written {
                Ok(backup) => {
                    item.result = Some("succeeded".to_string());
                    item.backup = backup.clone();
                }
                Err(error) => fail(item, error.to_string()),
            }
        }
        if let Err(error) = &written {
            for (index, _) in &works {
                let item = &mut output.items[*index];
                if item.result.is_none() {
                    fail(item, error.to_string());
                }
            }
            continue;
        }
        for (index, work) in &works {
            let item = &mut output.items[*index];
            let old = work
                .write
                .as_ref()
                .and_then(|write| write.moved_from.as_ref());
            if let (Some(old), Some("succeeded")) = (old, item.result.as_deref()) {
                if let Err(error) = clear_old_place(&store.backups, old, work.dialect) {
                    item.result_reason = Some(format!(
                        "已写入；旧位置 {} 的条目没能清掉：{error}",
                        old.config_path
                    ));
                }
            }
        }
    }
    let count = |result: &str| {
        let items = output.items.iter();
        items
            .filter(|item| item.result.as_deref() == Some(result))
            .count()
    };
    output.summary = Some(McpDistributionSummary {
        succeeded: count("succeeded"),
        skipped: count("skipped"),
        failed: count("failed"),
    });
    output.executed = true;
    Ok(output)
}

fn fail(item: &mut McpDistributionItem, reason: String) {
    item.result = Some("failed".to_string());
    item.result_reason = Some(reason);
}

fn same_place(a: &McpInstallRecord, b: &McpInstallRecord) -> bool {
    a.server.to_lowercase() == b.server.to_lowercase()
        && a.agent_id == b.agent_id
        && a.config_path == b.config_path
}

/// 改一个配置文件。`done` 收下改成了的项；单项改不成只影响它自己。返回备份编号。
fn write_file(
    store: &mut Store,
    items: &mut [McpDistributionItem],
    path: &Path,
    works: &[(usize, Work)],
    done: &mut Vec<usize>,
) -> AppResult<Option<String>> {
    let first = &works[0].1;
    let locked_by = works.iter().find_map(|(_, work)| work.locked_by.as_deref());
    let opened = Opened::open(path, locked_by)?;
    let original = opened.text()?;
    let mut text = original.clone().unwrap_or_default();
    let mut records = store.records.clone();
    for (index, work) in works {
        let item = &mut items[*index];
        match edit(item, work, original.as_deref(), &text) {
            Ok((next, record)) => {
                let moved = work
                    .write
                    .as_ref()
                    .and_then(|write| write.moved_from.as_ref());
                let gone = [work.record.as_ref(), record.as_ref(), moved];
                records
                    .installs
                    .retain(|other| !gone.iter().flatten().any(|gone| same_place(gone, other)));
                records.installs.extend(record);
                text = next;
                done.push(*index);
            }
            Err(reason) => fail(item, reason),
        }
    }
    if done.is_empty() {
        return Ok(None);
    }
    store.commit(&opened, first.dialect.name, &text, records)
}

/// 本机的备份和写入记录。
pub(super) struct Store {
    data_dir: PathBuf,
    pub backups: Backups,
    pub records: InstallRecords,
}

impl Store {
    pub fn open(service: &AppService) -> AppResult<Self> {
        let data_dir = service.data_dir();
        Ok(Self {
            backups: Backups::new(&data_dir, service.secrets.clone()),
            records: read_records(&data_dir)?,
            data_dir,
        })
    }

    /// 先写配置再写记录；记不下来就把配置恢复原样。返回备份编号，内容没变时没有。
    pub fn commit(
        &mut self,
        opened: &Opened,
        format: &str,
        text: &str,
        records: InstallRecords,
    ) -> AppResult<Option<String>> {
        let path = opened.path.to_string_lossy();
        let changed = opened.text()?.unwrap_or_default() != text;
        let mut backup = None;
        if changed {
            let mut current = self.records.installs.clone();
            current.retain(|record| record.config_path == path);
            backup = opened.save(&self.backups, format, &current, text)?;
        }
        if let Err(error) = write_records(&self.data_dir, &records) {
            let restored = if changed { opened.restore() } else { Ok(()) };
            return Err(AppError::Message(match restored {
                Ok(()) => format!("写入失败，配置文件已恢复原样：{error}"),
                Err(failed) => format!("写入记录失败，且配置文件恢复失败：{error}；{failed}"),
            }));
        }
        self.records = records;
        Ok(backup)
    }
}

/// 返回改过的全文，以及这个条目的新记录（移除时没有）。
fn edit(
    item: &McpDistributionItem,
    work: &Work,
    original: Option<&str>,
    text: &str,
) -> Result<(String, Option<McpInstallRecord>), String> {
    let fields = work
        .record
        .as_ref()
        .map(|record| record.secret_fields.as_slice());
    let observed = observe(work.dialect, original, &item.server, fields);
    if observed.map_err(|error| error.to_string())? != item.observed {
        return Err("执行前配置文件已变化，未写入".to_string());
    }
    let Some(write) = &work.write else {
        return Ok((
            mcp_config_edit::remove(work.dialect, text, &item.server)?,
            None,
        ));
    };
    let next = mcp_config_edit::upsert(work.dialect, text, &item.server, &write.config)?;
    let entry = mcp_config_edit::read(work.dialect, &next, &item.server)?;
    let entry = entry.ok_or("写入后的 MCP 条目无法读取")?;
    let entry = mcp_config_edit::normalized(work.dialect, &entry.config);
    let fingerprint = masked_entry_fingerprint(&entry, &write.secret_fields, work.dialect.name);
    let record = McpInstallRecord {
        server: item.server.clone(),
        target: item.target.clone(),
        agent_id: item.agent_id.clone().unwrap_or_default(),
        config_path: item.config_path.clone().unwrap_or_default(),
        format: work.dialect.name.to_string(),
        secret_fields: write.secret_fields.clone(),
        source_fingerprint: write.source_fingerprint.clone(),
        entry_fingerprint: fingerprint.map_err(|error| error.to_string())?,
        written_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    };
    Ok((next, Some(record)))
}

/// 清掉旧位置上由本程序写的条目；被人改过就留着。
fn clear_old_place(
    backups: &Backups,
    old: &McpInstallRecord,
    dialect: &'static Dialect,
) -> AppResult<()> {
    let opened = Opened::open(Path::new(&old.config_path), None)?;
    let text = opened.text()?.unwrap_or_default();
    let entry = mcp_config_edit::read(dialect, &text, &old.server).map_err(AppError::Message)?;
    let Some(entry) = entry else {
        return Ok(());
    };
    if !is_untouched(
        &mcp_config_edit::normalized(dialect, &entry.config),
        old,
        dialect,
    )? {
        return Err(AppError::Message("它在写入后被修改过".to_string()));
    }
    let next = mcp_config_edit::remove(dialect, &text, &old.server).map_err(AppError::Message)?;
    let records = std::slice::from_ref(old);
    opened.save(backups, dialect.name, records, &next).map(drop)
}
