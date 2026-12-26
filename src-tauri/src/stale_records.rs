//! 旧版本机状态（`state.json`）里目标已不存在的安装记录：只标出「记录已失效」，
//! 用户确认后才清理，清理前先原样备份；不碰任何 Harness 目录。

use crate::{
    distribution::check_preview_id,
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

const LABEL: &str = "记录已失效";
/// `state.json` 里的两类旧记录：键名、说明、技能名所在字段。
const KINDS: [(&str, &str, &str); 2] = [
    ("managedTargets", "旧版分发目标", "skillKey"),
    ("installs", "旧版安装记录", "skillId"),
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleRecord {
    pub id: String,
    pub kind: String,
    pub kind_name: String,
    pub skill: String,
    pub agent_id: String,
    pub harness_name: String,
    pub path: String,
    pub label: String,
    pub reason: String,
    pub selectable: bool,
    pub default_selected: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleRecordsPreview {
    pub executed: bool,
    pub preview_id: String,
    pub items: Vec<StaleRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<usize>,
    /// 清理前的 `state.json` 原样备份。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

fn state_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("state.json")
}

fn read_state(loc: &LegacyLocations) -> AppResult<Option<(Vec<u8>, Value)>> {
    let bytes = match fs::read(state_path(loc)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::Message(format!("无法读取 state.json：{error}"))),
    };
    let state = serde_json::from_slice(&bytes)
        .map_err(|error| AppError::Message(format!("state.json 无法解析：{error}")))?;
    Ok(Some((bytes, state)))
}

/// 目标确实不在了。读不了、或所在磁盘没接上时不能断定，不算失效；链接还在也不算。
pub(crate) fn target_is_gone(path: &str) -> bool {
    let path = Path::new(path);
    if !path.is_absolute() {
        return false;
    }
    let volume: PathBuf = path
        .components()
        .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        .collect();
    volume.exists()
        && fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

fn harness_name(state: &Value, agent_id: &str) -> String {
    let saved = state["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| agent["id"].as_str() == Some(agent_id))
        .and_then(|agent| agent["name"].as_str())
        .filter(|name| !name.trim().is_empty());
    match saved {
        Some(name) => name.to_string(),
        None => {
            let kind = agent_id.split_once(':').map_or(agent_id, |(kind, _)| kind);
            crate::library_install::target_display_name(kind)
        }
    }
}

fn text<'a>(record: &'a Value, key: &str) -> &'a str {
    record[key].as_str().unwrap_or_default()
}

fn record_id(kind: &str, record: &Value) -> AppResult<String> {
    let fingerprint = crate::hash::stable_fingerprint(&(kind, record))?;
    Ok(format!("st-{}", &fingerprint[..16]))
}

fn find(state: &Value) -> AppResult<Vec<StaleRecord>> {
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for (kind, kind_name, skill_key) in KINDS {
        for record in state[kind].as_array().into_iter().flatten() {
            let path = text(record, "targetPath");
            if !target_is_gone(path) {
                continue;
            }
            let id = record_id(kind, record)?;
            if !seen.insert(id.clone()) {
                continue;
            }
            let agent_id = text(record, "agentId");
            items.push(StaleRecord {
                id,
                kind: kind.to_string(),
                kind_name: kind_name.to_string(),
                skill: text(record, skill_key).to_string(),
                agent_id: agent_id.to_string(),
                harness_name: harness_name(state, agent_id),
                path: path.to_string(),
                label: LABEL.to_string(),
                reason: "这个位置已经没有内容；记录不再起作用，也不会据此重新分发".to_string(),
                selectable: true,
                default_selected: false,
            });
        }
    }
    Ok(items)
}

fn preview_of(state: Option<&Value>) -> AppResult<StaleRecordsPreview> {
    let items = state.map(find).transpose()?.unwrap_or_default();
    let fingerprint = crate::hash::stable_fingerprint(&(1u32, &items))?;
    Ok(StaleRecordsPreview {
        executed: false,
        preview_id: format!("st-{}", &fingerprint[..32]),
        items,
        removed: None,
        backup: None,
    })
}

/// 只读列出全部失效记录；一项都不默认勾选。
pub fn preview(loc: &LegacyLocations) -> AppResult<StaleRecordsPreview> {
    let state = read_state(loc)?;
    preview_of(state.as_ref().map(|(_, state)| state))
}

/// 执行前的校验：预览编号与勾选项；返回要清理的项。
pub(crate) fn check(
    preview: &StaleRecordsPreview,
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<BTreeSet<String>> {
    check_preview_id(Some(&preview_id.to_string()), &preview.preview_id)?;
    if let Some(unknown) = select
        .iter()
        .chain(deselect)
        .find(|id| !preview.items.iter().any(|item| &item.id == *id))
    {
        return Err(AppError::Message(format!("失效记录不存在：{unknown}")));
    }
    Ok(select
        .iter()
        .filter(|id| !deselect.contains(id))
        .cloned()
        .collect())
}

fn back_up(loc: &LegacyLocations, bytes: &[u8]) -> AppResult<PathBuf> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = loc
        .data_dir
        .join("backups")
        .join("stale-records")
        .join(format!(
            "{}-{}",
            chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
            &id[..8]
        ));
    let path = dir.join("state.json");
    let write = || -> std::io::Result<bool> {
        fs::create_dir_all(&dir)?;
        fs::write(&path, bytes)?;
        Ok(fs::read(&path)? == bytes)
    };
    match write() {
        Ok(true) => Ok(path),
        Ok(false) => Err(AppError::Message(
            "备份 state.json 后内容不一致，没有清理任何记录".to_string(),
        )),
        Err(error) => Err(AppError::Message(format!(
            "无法备份 state.json，没有清理任何记录：{error}"
        ))),
    }
}

/// 先备份 `state.json`，再移除勾选的记录；其余内容保持原样。
pub fn clean(
    loc: &LegacyLocations,
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<StaleRecordsPreview> {
    let current = read_state(loc)?;
    let mut result = preview_of(current.as_ref().map(|(_, state)| state))?;
    let selected = check(&result, preview_id, select, deselect)?;
    let Some((bytes, mut state)) = current.filter(|_| !selected.is_empty()) else {
        return Err(AppError::Message("没有勾选要清理的记录".to_string()));
    };
    let mut removed = 0;
    for (kind, _, _) in KINDS {
        let Some(records) = state.get_mut(kind).and_then(Value::as_array_mut) else {
            continue;
        };
        let mut kept = Vec::with_capacity(records.len());
        for record in records.drain(..) {
            if selected.contains(&record_id(kind, &record)?) {
                removed += 1;
            } else {
                kept.push(record);
            }
        }
        *records = kept;
    }
    let backup = back_up(loc, &bytes)?;

    let path = state_path(loc);
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = path.with_extension(format!("json.{id}.tmp"));
    let written = fs::write(&temporary, serde_json::to_vec_pretty(&state)?)
        .map_err(AppError::from)
        .and_then(|()| {
            // 备份之后又被别的窗口改过：那次改动不在备份里，不能盖掉。
            if fs::read(&path)? != bytes {
                return Err(AppError::Message(
                    "state.json 刚刚被改动，没有清理任何记录，请重新预览".to_string(),
                ));
            }
            fs::rename(&temporary, &path).map_err(Into::into)
        });
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    result.executed = true;
    result.removed = Some(removed);
    result.backup = Some(backup.to_string_lossy().to_string());
    result.items.retain(|item| selected.contains(&item.id));
    Ok(result)
}
