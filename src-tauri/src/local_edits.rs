//! 工单 #19：本机修改的现场判定、状态存储与差异计算。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{revision_fingerprint, LegacyLocations},
    library_install::{record_matches_disk, InstallRecord},
    library_revisions::{revision_integrity, RevisionIntegrity},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalEditView {
    pub state: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_fingerprint: Option<String>,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeptLocalEdit {
    pub(crate) skill: String,
    pub(crate) target: String,
    pub(crate) agent_id: String,
    pub(crate) path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base_revision: Option<String>,
    pub(crate) fingerprint: String,
    pub(crate) kept_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedLocalEdit {
    pub(crate) skill: String,
    pub(crate) target: String,
    pub(crate) agent_id: String,
    pub(crate) draft_id: String,
    pub(crate) fingerprint: String,
    pub(crate) at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportedRevision {
    pub(crate) revision: String,
    pub(crate) draft_id: String,
    pub(crate) fingerprint: String,
    pub(crate) at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalEditBackup {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) skill: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
    pub(crate) original_path: String,
    pub(crate) path: String,
    pub(crate) fingerprint: String,
    pub(crate) created_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalEditsState {
    pub(crate) format_version: u32,
    #[serde(default)]
    pub(crate) kept: Vec<KeptLocalEdit>,
    #[serde(default)]
    pub(crate) saved: Vec<SavedLocalEdit>,
    #[serde(default)]
    pub(crate) imports: Vec<ImportedRevision>,
    #[serde(default)]
    pub(crate) backups: Vec<LocalEditBackup>,
}

pub(crate) fn local_edits_root(loc: &LegacyLocations) -> std::path::PathBuf {
    loc.data_dir.join("local-edits")
}

fn state_path(loc: &LegacyLocations) -> std::path::PathBuf {
    local_edits_root(loc).join("state.json")
}

pub(crate) fn read_state(loc: &LegacyLocations) -> AppResult<LocalEditsState> {
    match fs::read_to_string(state_path(loc)) {
        Ok(text) => {
            let mut state: LocalEditsState = serde_json::from_str(&text)
                .map_err(|error| AppError::Message(format!("本机修改状态无法解析：{error}")))?;
            if state.format_version == 0 {
                state.format_version = 1;
            }
            Ok(state)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(LocalEditsState {
            format_version: 1,
            ..LocalEditsState::default()
        }),
        Err(error) => Err(AppError::Message(format!("本机修改状态不可读：{error}"))),
    }
}

pub(crate) fn write_state(loc: &LegacyLocations, state: &LocalEditsState) -> AppResult<()> {
    fs::create_dir_all(local_edits_root(loc))?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = local_edits_root(loc).join(format!(".state.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_vec_pretty(state)?)
        .and_then(|()| fs::rename(&temporary, state_path(loc)));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(Into::into)
}

pub(crate) fn kept_entry<'a>(
    state: &'a LocalEditsState,
    skill: &str,
    agent_id: &str,
) -> Option<&'a KeptLocalEdit> {
    state
        .kept
        .iter()
        .find(|entry| entry.skill == skill && entry.agent_id == agent_id)
}

fn current_fingerprint(path: &str) -> Option<String> {
    revision_fingerprint(Path::new(path)).ok()
}

fn view(
    state: &str,
    label: &str,
    revision: Option<String>,
    fingerprint: Option<String>,
    options: &[&str],
) -> LocalEditView {
    LocalEditView {
        state: state.to_string(),
        label: label.to_string(),
        revision,
        current_fingerprint: fingerprint,
        options: options.iter().map(|option| (*option).to_string()).collect(),
    }
}

/// 对一条安装记录做现场判定；kept 优先，其余状态不落盘。
pub(crate) fn classify_record(
    loc: &LegacyLocations,
    state: &LocalEditsState,
    record: &InstallRecord,
) -> Option<LocalEditView> {
    if kept_entry(state, &record.skill, &record.agent_id).is_some() {
        return Some(view(
            "kept",
            "本机自管",
            Some(record.revision.clone()),
            current_fingerprint(&record.path),
            &["save", "replace"],
        ));
    }
    let path = Path::new(&record.path);
    if fs::symlink_metadata(path).is_err() {
        return Some(view(
            "missing",
            "安装目录不存在",
            Some(record.revision.clone()),
            None,
            &["replace"],
        ));
    }
    if record_matches_disk(record) {
        return None;
    }
    let fingerprint = current_fingerprint(&record.path);
    if matches!(record.method.as_str(), "link" | "junction") && path.is_symlink() {
        if let Some(link_target) = &record.link_target {
            let read_target = fs::read_link(path)
                .map(|target| target.to_string_lossy().to_string())
                .unwrap_or_default();
            if read_target == *link_target
                && revision_integrity(loc, &record.revision) == RevisionIntegrity::Mismatch
            {
                return Some(view(
                    "libraryModified",
                    "资源库已修改",
                    Some(record.revision.clone()),
                    fingerprint,
                    &["replace"],
                ));
            }
        }
    }
    Some(view(
        "localModified",
        "本机已修改",
        Some(record.revision.clone()),
        fingerprint,
        &["keep", "save", "replace"],
    ))
}

pub(crate) fn guarded_reason(state: &str) -> &'static str {
    match state {
        "kept" => "本机自管：已安装目录与安装记录不一致时也不会覆盖；如需恢复跟踪请使用 --replace",
        "localModified" => {
            "本机已修改：已安装目录与安装记录不一致，暂停同步和分发；可保留、存回或替换"
        }
        "libraryModified" => "资源库内容被直接修改：已安装目录与安装记录不一致，暂停同步和分发",
        "missing" => "安装目录已不存在：已安装目录与安装记录不一致，暂停同步和分发",
        _ => "已安装目录与安装记录不一致",
    }
}
