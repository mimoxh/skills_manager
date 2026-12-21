//! 工单 #19：本机修改的现场判定、状态存储与差异计算。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{revision_fingerprint, LegacyLocations},
    library_install::{record_matches_disk, InstallRecord},
    library_revisions::{revision_integrity, RevisionIntegrity},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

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
            &[],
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
                    "资源库内容被直接修改",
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

pub(crate) fn guarded_reason(state: &str, skill: &str, target: &str) -> String {
    match state {
        "kept" => format!(
            "本机自管：已按你的选择保留本机内容，不再被分发覆盖；如需恢复跟踪，用 library-distribute {skill} --replace {target} 替换"
        ),
        "localModified" => format!(
            "本机已修改：已安装目录与安装记录不一致，暂停分发与更新；可选择保留（library-local-keep {skill} --target {target}）、存回（library-local-save {skill} --target {target}）或替换（library-distribute {skill} --replace {target}）"
        ),
        "libraryModified" => {
            "资源库内容被直接修改：已安装目录与安装记录不一致，暂停同步和分发".to_string()
        }
        "missing" => "安装目录已不存在：已安装目录与安装记录不一致，暂停同步和分发".to_string(),
        _ => "已安装目录与安装记录不一致".to_string(),
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeepLocalEditOutcome {
    pub(crate) status: String,
    pub(crate) skill: String,
    pub(crate) target: String,
    pub(crate) agent_id: String,
    pub(crate) kept_at: String,
}

/// 把本机已修改的一项转为本机自管；除 data/local-edits/state.json 外不写任何位置。
pub(crate) fn keep_local_edit(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
) -> AppResult<KeepLocalEditOutcome> {
    let target = crate::variant_verification::canonical_target(loc, target)?;
    let record = crate::library_install::install_records(loc)?
        .into_iter()
        .find(|record| record.skill == skill && record.target == target)
        .ok_or_else(|| AppError::Message(format!("没有 {skill} 在 {target} 的安装记录")))?;
    let mut state = read_state(loc)?;
    let Some(view) = classify_record(loc, &state, &record) else {
        return Err(AppError::Message(format!(
            "{skill} 在 {target} 没有本机修改，不能保留为本机自管"
        )));
    };
    if view.state != "localModified" {
        return Err(AppError::Message(format!(
            "{skill} 在 {target} 没有可保留的本机修改（当前状态：{}）",
            view.label
        )));
    }
    let fingerprint = view
        .current_fingerprint
        .clone()
        .ok_or_else(|| AppError::Message("无法计算本机内容指纹，未做任何改动".to_string()))?;
    let kept_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    state
        .kept
        .retain(|entry| !(entry.skill == record.skill && entry.agent_id == record.agent_id));
    state.kept.push(KeptLocalEdit {
        skill: record.skill.clone(),
        target: record.target.clone(),
        agent_id: record.agent_id.clone(),
        path: record.path.clone(),
        base_revision: Some(record.revision.clone()),
        fingerprint,
        kept_at: kept_at.clone(),
    });
    state
        .kept
        .sort_by(|a, b| (&a.skill, &a.agent_id).cmp(&(&b.skill, &b.agent_id)));
    write_state(loc, &state)?;
    Ok(KeepLocalEditOutcome {
        status: "kept".to_string(),
        skill: record.skill,
        target: record.target,
        agent_id: record.agent_id,
        kept_at,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveLocalEditOutcome {
    pub(crate) status: String,
    pub(crate) draft: crate::library_drafts::DraftDetail,
}

/// 把本机修改或本机自管内容复制成待验证草稿；Harness 与资源库均不写。
pub(crate) fn save_local_edit(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
) -> AppResult<SaveLocalEditOutcome> {
    let target = crate::variant_verification::canonical_target(loc, target)?;
    let record = crate::library_install::install_records(loc)?
        .into_iter()
        .find(|record| record.skill == skill && record.target == target)
        .ok_or_else(|| AppError::Message(format!("没有 {skill} 在 {target} 的安装记录")))?;
    let mut state = read_state(loc)?;
    let Some(view) = classify_record(loc, &state, &record) else {
        return Err(AppError::Message(format!(
            "{skill} 在 {target} 没有本机修改，不能存回"
        )));
    };
    if !matches!(view.state.as_str(), "localModified" | "kept") {
        return Err(AppError::Message(format!(
            "{skill} 在 {target} 没有可存回的本机修改（当前状态：{}）",
            view.label
        )));
    }
    let source = Path::new(&record.path);
    let fingerprint = revision_fingerprint(source)?;
    let draft =
        crate::library_drafts::create_from_local_edit(loc, source, &fingerprint, &record.revision)?;
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    state.saved.push(SavedLocalEdit {
        skill: record.skill.clone(),
        target: record.target.clone(),
        agent_id: record.agent_id.clone(),
        draft_id: draft.id.clone(),
        fingerprint: fingerprint.clone(),
        at,
    });
    state.saved.sort_by(|a, b| {
        (&a.skill, &a.agent_id, &a.draft_id).cmp(&(&b.skill, &b.agent_id, &b.draft_id))
    });
    write_state(loc, &state)?;
    Ok(SaveLocalEditOutcome {
        status: "saved".to_string(),
        draft,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalContentDiff {
    pub(crate) added: Vec<String>,
    pub(crate) removed: Vec<String>,
    pub(crate) modified: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalEditInstallEntry {
    pub(crate) id: String,
    pub(crate) skill: String,
    pub(crate) target: String,
    pub(crate) target_name: String,
    pub(crate) agent_id: String,
    pub(crate) path: String,
    pub(crate) method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
    pub(crate) state: String,
    pub(crate) label: String,
    pub(crate) reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) current_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diff: Option<LocalContentDiff>,
    pub(crate) options: Vec<String>,
    pub(crate) saved_drafts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kept_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalEditsListing {
    pub(crate) installs: Vec<LocalEditInstallEntry>,
    pub(crate) revisions: Vec<serde_json::Value>,
    pub(crate) backups: Vec<LocalEditBackup>,
}

fn disk_file_hashes(path: &Path) -> AppResult<BTreeMap<String, String>> {
    let root = crate::hash::resolve_dir_source(path);
    let skip_git = |entry: &walkdir::DirEntry| {
        !(entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git")
    };
    let mut files = BTreeMap::new();
    for entry in walkdir::WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(skip_git)
    {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        if entry.path() == root {
            continue;
        }
        let bytes = if entry.file_type().is_symlink() {
            fs::read_link(entry.path())?
                .to_string_lossy()
                .as_bytes()
                .to_vec()
        } else if entry.file_type().is_file() {
            fs::read(entry.path())?
        } else {
            continue;
        };
        let relative = entry
            .path()
            .strip_prefix(&root)
            .map_err(|error| AppError::Message(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        files.insert(relative, crate::legacy_migration::sha256_bytes(&bytes));
    }
    Ok(files)
}

fn revision_file_hashes(
    loc: &LegacyLocations,
    revision: &str,
) -> AppResult<BTreeMap<String, String>> {
    let path = crate::library_install::revision_content_dir(loc, revision)
        .parent()
        .ok_or_else(|| AppError::Message("修订目录没有父目录".to_string()))?
        .join("revision.json");
    let text = fs::read_to_string(&path).map_err(|error| {
        AppError::Message(format!("修订清单不可读 {}：{error}", path.display()))
    })?;
    let index: crate::library::RevisionIndex = serde_json::from_str(&text).map_err(|error| {
        AppError::Message(format!("修订清单无法解析 {}：{error}", path.display()))
    })?;
    Ok(index
        .files
        .into_iter()
        .map(|file| (file.path, file.sha256))
        .collect())
}

fn diff_against_revision(
    loc: &LegacyLocations,
    record: &InstallRecord,
) -> Option<LocalContentDiff> {
    let revision = revision_file_hashes(loc, &record.revision).ok()?;
    let disk = disk_file_hashes(Path::new(&record.path)).ok()?;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    for (path, sha) in &disk {
        match revision.get(path) {
            None => added.push(path.clone()),
            Some(old) if old != sha => modified.push(path.clone()),
            _ => {}
        }
    }
    for path in revision.keys() {
        if !disk.contains_key(path) {
            removed.push(path.clone());
        }
    }
    Some(LocalContentDiff {
        added,
        removed,
        modified,
    })
}

fn backup_root(loc: &LegacyLocations) -> std::path::PathBuf {
    local_edits_root(loc).join("backups")
}

fn now_text() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn new_backup_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// 清除指定目标的自管标记（若存在）。
pub(crate) fn clear_kept(loc: &LegacyLocations, skill: &str, target: &str) -> AppResult<()> {
    let mut state = read_state(loc)?;
    let before = state.kept.len();
    state
        .kept
        .retain(|entry| !(entry.skill == skill && entry.target == target));
    if state.kept.len() != before {
        write_state(loc, &state)?;
    }
    Ok(())
}

/// 无安装记录但路径已占用时的现场视图。
pub(crate) fn unmanaged_view(
    state: &str,
    base_revision: Option<String>,
    current_fingerprint: Option<String>,
) -> LocalEditView {
    if state == "kept" {
        view(
            "kept",
            "本机自管",
            base_revision,
            current_fingerprint,
            &["replace"],
        )
    } else {
        view(
            "occupied",
            "目录已被其他来源占用",
            base_revision,
            current_fingerprint,
            &["keep", "replace"],
        )
    }
}

/// 记录显式选择保留本机内容；供分发预览中的 keepLocal 使用。
pub(crate) fn mark_kept(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
    agent: &str,
    path: &str,
    base_revision: Option<String>,
) -> AppResult<()> {
    let fingerprint = revision_fingerprint(Path::new(path))?;
    let kept_at = now_text();
    let mut state = read_state(loc)?;
    state
        .kept
        .retain(|entry| !(entry.skill == skill && entry.agent_id == agent));
    state.kept.push(KeptLocalEdit {
        skill: skill.to_string(),
        target: target.to_string(),
        agent_id: agent.to_string(),
        path: path.to_string(),
        base_revision,
        fingerprint,
        kept_at,
    });
    state
        .kept
        .sort_by(|a, b| (&a.skill, &a.agent_id).cmp(&(&b.skill, &b.agent_id)));
    write_state(loc, &state)
}

fn backup_failure(error: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("备份本机内容失败：{error}"))
}

/// 在替换前逐字节复制本机内容并记录备份；失败时清掉半成品目录。
pub(crate) fn backup_install_content(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
    agent: &str,
    path: &str,
    revision: Option<String>,
) -> AppResult<LocalEditBackup> {
    let fingerprint = revision_fingerprint(Path::new(path)).map_err(backup_failure)?;
    let id = new_backup_id();
    let backup_dir = backup_root(loc).join(&id);
    let content_dir = backup_dir.join("content");
    let backup = LocalEditBackup {
        id,
        kind: "install".to_string(),
        skill: skill.to_string(),
        target: Some(target.to_string()),
        agent_id: Some(agent.to_string()),
        revision,
        original_path: path.to_string(),
        path: content_dir.to_string_lossy().to_string(),
        fingerprint: fingerprint.clone(),
        created_at: now_text(),
    };
    let result = (|| -> AppResult<()> {
        crate::library::fail_point("local-edit:backup")?;
        fs::create_dir_all(&content_dir)?;
        crate::library::copy_content_tree(
            &crate::hash::resolve_dir_source(Path::new(path)),
            &content_dir,
        )?;
        if revision_fingerprint(&content_dir)? != fingerprint {
            return Err(AppError::Message(
                "备份指纹与本机内容指纹不一致".to_string(),
            ));
        }
        let mut state = read_state(loc)?;
        state.backups.push(backup.clone());
        write_state(loc, &state)
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&backup_dir);
        return Err(backup_failure(error));
    }
    Ok(backup)
}

/// 替换预览所需的差异：方向为本机内容相对目标修订。
pub(crate) fn diff_for_replace(
    loc: &LegacyLocations,
    path: &str,
    target_revision: &str,
) -> Option<LocalContentDiff> {
    let revision = revision_file_hashes(loc, target_revision).ok()?;
    let disk = disk_file_hashes(Path::new(path)).ok()?;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    for (path, sha) in &revision {
        match disk.get(path) {
            None => added.push(path.clone()),
            Some(current) if current != sha => modified.push(path.clone()),
            _ => {}
        }
    }
    for path in disk.keys() {
        if !revision.contains_key(path) {
            removed.push(path.clone());
        }
    }
    Some(LocalContentDiff {
        added,
        removed,
        modified,
    })
}

/// 只读列出非一致安装；revisions/backups 的完整画面随后续切片填入同一结构。
pub(crate) fn list_local_edits(
    loc: &LegacyLocations,
    skill: Option<&str>,
) -> AppResult<LocalEditsListing> {
    let state = read_state(loc)?;
    let records = crate::library_install::install_records(loc)?;
    let mut installs = Vec::new();
    for record in &records {
        if skill.is_some_and(|skill| skill != record.skill) {
            continue;
        }
        let Some(view) = classify_record(loc, &state, &record) else {
            continue;
        };
        let kept_at =
            kept_entry(&state, &record.skill, &record.agent_id).map(|entry| entry.kept_at.clone());
        let saved_drafts = state
            .saved
            .iter()
            .filter(|entry| entry.skill == record.skill && entry.agent_id == record.agent_id)
            .map(|entry| entry.draft_id.clone())
            .collect();
        installs.push(LocalEditInstallEntry {
            id: format!("{}@{}", record.skill, record.target),
            skill: record.skill.clone(),
            target: record.target.clone(),
            target_name: record.target_name.clone(),
            agent_id: record.agent_id.clone(),
            path: record.path.clone(),
            method: record.method.clone(),
            revision: Some(record.revision.clone()),
            state: view.state.clone(),
            label: view.label.clone(),
            reason: guarded_reason(&view.state, &record.skill, &record.target),
            current_fingerprint: view.current_fingerprint.clone(),
            diff: diff_against_revision(loc, &record),
            options: view.options,
            saved_drafts,
            kept_at,
        });
    }
    for kept in state
        .kept
        .iter()
        .filter(|entry| skill.is_none_or(|skill| skill == entry.skill))
    {
        if records
            .iter()
            .any(|record| record.skill == kept.skill && record.agent_id == kept.agent_id)
        {
            continue;
        }
        let fingerprint = current_fingerprint(&kept.path);
        let view = unmanaged_view("kept", kept.base_revision.clone(), fingerprint);
        let saved_drafts = state
            .saved
            .iter()
            .filter(|entry| entry.skill == kept.skill && entry.agent_id == kept.agent_id)
            .map(|entry| entry.draft_id.clone())
            .collect();
        installs.push(LocalEditInstallEntry {
            id: format!("{}@{}", kept.skill, kept.target),
            skill: kept.skill.clone(),
            target: kept.target.clone(),
            target_name: crate::library_install::target_display_name(&kept.target),
            agent_id: kept.agent_id.clone(),
            path: kept.path.clone(),
            method: "unmanaged".to_string(),
            revision: None,
            state: view.state.clone(),
            label: view.label.clone(),
            reason: guarded_reason(&view.state, &kept.skill, &kept.target),
            current_fingerprint: view.current_fingerprint.clone(),
            diff: None,
            options: view.options,
            saved_drafts,
            kept_at: Some(kept.kept_at.clone()),
        });
    }
    installs.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(LocalEditsListing {
        installs,
        revisions: Vec::new(),
        backups: state.backups,
    })
}
