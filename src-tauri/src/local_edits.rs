//! 工单 #19：本机修改的现场判定、状态存储与差异计算。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{revision_fingerprint, LegacyLocations},
    library_install::{record_matches_disk, InstallRecord},
    library_revisions::RevisionIntegrity,
    local_copies::Check,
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

fn current_fingerprint(path: &str, check: &Check) -> Option<String> {
    check.fingerprint(Path::new(path)).ok()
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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoreSource {
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
}

fn remote_revisions(loc: &LegacyLocations) -> Vec<String> {
    let Ok(text) = fs::read_to_string(loc.data_dir.join("library-sync.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    value["remoteRevisions"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 恢复修订内容的可靠来源：先是完好的 copy 安装，再是远端对象。
pub(crate) fn restore_sources(
    loc: &LegacyLocations,
    records: &[InstallRecord],
    revision: &str,
    check: &Check,
) -> Vec<RestoreSource> {
    let mut sources = Vec::new();
    for record in records
        .iter()
        .filter(|record| {
            record.revision == revision && record.method == "copy" && record.fingerprint == revision
        })
        .filter(|record| record_matches_disk(record, check))
    {
        sources.push(RestoreSource {
            kind: "install".to_string(),
            id: Some(format!("{}@{}", record.skill, record.target)),
            path: Some(record.path.clone()),
        });
    }
    if remote_revisions(loc).iter().any(|item| item == revision) {
        sources.push(RestoreSource {
            kind: "remote".to_string(),
            id: None,
            path: None,
        });
    }
    sources
}

pub(crate) fn library_modified_view(
    loc: &LegacyLocations,
    revision: &str,
    fingerprint: Option<String>,
    check: &Check,
) -> LocalEditView {
    let records = crate::library_install::install_records(loc).unwrap_or_default();
    let restorable = !restore_sources(loc, &records, revision, check).is_empty();
    let options = if restorable {
        vec!["import".to_string(), "restore".to_string()]
    } else {
        vec!["import".to_string()]
    };
    LocalEditView {
        state: "libraryModified".to_string(),
        label: "资源库内容被直接修改".to_string(),
        revision: Some(revision.to_string()),
        current_fingerprint: fingerprint,
        options,
    }
}

/// 对一条安装记录做现场判定；kept 优先，其余状态不落盘。
pub(crate) fn classify_record(
    loc: &LegacyLocations,
    state: &LocalEditsState,
    record: &InstallRecord,
    check: &Check,
) -> Option<LocalEditView> {
    if kept_entry(state, &record.skill, &record.agent_id).is_some() {
        return Some(view(
            "kept",
            "本机自管",
            Some(record.revision.clone()),
            current_fingerprint(&record.path, check),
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
    if record_matches_disk(record, check) {
        return None;
    }
    let fingerprint = current_fingerprint(&record.path, check);
    if matches!(record.method.as_str(), "link" | "junction") && path.is_symlink() {
        if let Some(link_target) = &record.link_target {
            let read_target = fs::read_link(path)
                .map(|target| target.to_string_lossy().to_string())
                .unwrap_or_default();
            if read_target == *link_target
                && check.integrity(loc, &record.revision) == RevisionIntegrity::Mismatch
            {
                return Some(library_modified_view(
                    loc,
                    &record.revision,
                    fingerprint,
                    check,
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

pub(crate) fn guarded_reason(
    state: &str,
    skill: &str,
    target: &str,
    revision: Option<&str>,
    restorable: bool,
) -> String {
    match state {
        "kept" => format!(
            "本机自管：已按你的选择保留本机内容，不再被分发覆盖；如需恢复跟踪，用 library-distribute {skill} --replace {target} 替换"
        ),
        "localModified" => format!(
            "本机已修改：已安装目录与安装记录不一致，暂停分发与更新；可选择保留（library-local-keep {skill} --target {target}）、存回（library-local-save {skill} --target {target}）或替换（library-distribute {skill} --replace {target}）"
        ),
        "libraryModified" => {
            if let Some(revision) = revision {
                let restore = if restorable {
                    format!("，或 library-revision-restore {revision} 恢复原状")
                } else {
                    String::new()
                };
                format!(
                    "资源库内容被直接修改：修订 {revision} 的内容与指纹不符（可能经链接安装在 Harness 中被修改），已安装目录与安装记录不一致，暂停同步和分发；可用 library-revision-import {revision} 导入为新修订{restore}"
                )
            } else {
                "资源库内容被直接修改：已安装目录与安装记录不一致，暂停同步和分发".to_string()
            }
        }
        "missing" => "安装目录已不存在：已安装目录与安装记录不一致，暂停同步和分发".to_string(),
        _ => "已安装目录与安装记录不一致".to_string(),
    }
}

/// 回收站与历史恢复的影响项：安装处于本机修改保护中时，标明状态与原因，
/// 并把下一步改为处理本机修改；这类项不会被直接分发或更新。
pub(crate) fn annotate_guarded_impact(
    loc: &LegacyLocations,
    record: &InstallRecord,
    impact: &mut serde_json::Value,
) {
    let Ok(state) = read_state(loc) else {
        return;
    };
    let Some(local_edit) = classify_record(loc, &state, record, &Check::Fresh) else {
        return;
    };
    impact["reason"] = serde_json::json!(guarded_reason(
        &local_edit.state,
        &record.skill,
        &record.target,
        local_edit.revision.as_deref(),
        local_edit.options.iter().any(|option| option == "restore"),
    ));
    impact["next"] = serde_json::json!(format!("library-local-edits --skill {}", record.skill));
    impact["localEdit"] = serde_json::json!(local_edit);
}

/// 已删除 Skill 的本机已修改项：资源库已无修订可替换，只给保留、存回或自行删除。
pub(crate) fn deleted_skill_modified_reason(skill: &str, target: &str) -> String {
    format!(
        "本机已修改：已安装目录与安装记录不一致，暂停卸载；该 Skill 已从资源库删除，不能替换。可选择保留本机修改（library-local-keep {skill} --target {target}）、存回为草稿（library-local-save {skill} --target {target}），或不再需要时在 Harness 中自行删除该目录"
    )
}

/// 已删除 Skill 不能再替换：本机已修改与本机自管项改用只含可行选项的理由与选项。
pub(crate) fn deleted_skill_guard(
    state: &str,
    skill: &str,
    target: &str,
    has_record: bool,
) -> Option<(String, Vec<String>)> {
    let kept_prefix =
        "本机自管：本机自管的内容不会被移除；该 Skill 已从资源库删除，不能替换恢复跟踪。";
    match state {
        "localModified" => Some((
            deleted_skill_modified_reason(skill, target),
            vec!["keep".to_string(), "save".to_string()],
        )),
        "kept" if has_record => Some((
            format!("{kept_prefix}可用 library-local-save {skill} --target {target} 存回为草稿，或不再需要时在 Harness 中自行删除该目录"),
            vec!["save".to_string()],
        )),
        "kept" => Some((
            format!("{kept_prefix}不再需要时可在 Harness 中自行删除该目录"),
            Vec::new(),
        )),
        _ => None,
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
    let records = crate::library_install::install_records(loc)?;
    let record = crate::library_install::record_for_target(loc, &records, skill, &target)
        .ok_or_else(|| AppError::Message(format!("没有 {skill} 在 {target} 的安装记录")))?;
    let mut state = read_state(loc)?;
    let Some(view) = classify_record(loc, &state, &record, &Check::Fresh) else {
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
    let records = crate::library_install::install_records(loc)?;
    let record = crate::library_install::record_for_target(loc, &records, skill, &target)
        .ok_or_else(|| AppError::Message(format!("没有 {skill} 在 {target} 的安装记录")))?;
    let mut state = read_state(loc)?;
    let Some(view) = classify_record(loc, &state, &record, &Check::Fresh) else {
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
    pub(crate) revisions: Vec<LocalEditRevisionEntry>,
    pub(crate) backups: Vec<LocalEditBackup>,
}

pub(crate) fn disk_file_hashes(path: &Path) -> AppResult<BTreeMap<String, String>> {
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

/// 清除指定位置的自管标记（若存在）。
pub(crate) fn clear_kept(loc: &LegacyLocations, skill: &str, agent_id: &str) -> AppResult<()> {
    let mut state = read_state(loc)?;
    let before = state.kept.len();
    state
        .kept
        .retain(|entry| !(entry.skill == skill && entry.agent_id == agent_id));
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

#[allow(clippy::too_many_arguments)]
fn backup_content(
    loc: &LegacyLocations,
    kind: &str,
    skill: &str,
    target: Option<String>,
    agent: Option<String>,
    original_path: &str,
    content_path: &Path,
    revision: Option<String>,
) -> AppResult<LocalEditBackup> {
    let fingerprint = revision_fingerprint(content_path).map_err(backup_failure)?;
    let id = new_backup_id();
    let backup_dir = backup_root(loc).join(&id);
    let content_dir = backup_dir.join("content");
    let backup = LocalEditBackup {
        id,
        kind: kind.to_string(),
        skill: skill.to_string(),
        target,
        agent_id: agent,
        revision,
        original_path: original_path.to_string(),
        path: content_dir.to_string_lossy().to_string(),
        fingerprint: fingerprint.clone(),
        created_at: now_text(),
    };
    let result = (|| -> AppResult<()> {
        crate::library::fail_point("local-edit:backup")?;
        fs::create_dir_all(&content_dir)?;
        crate::library::copy_content_tree(
            &crate::hash::resolve_dir_source(content_path),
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

/// 在替换前逐字节复制本机内容并记录备份；失败时清掉半成品目录。
pub(crate) fn backup_install_content(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
    agent: &str,
    path: &str,
    revision: Option<String>,
) -> AppResult<LocalEditBackup> {
    backup_content(
        loc,
        "install",
        skill,
        Some(target.to_string()),
        Some(agent.to_string()),
        path,
        Path::new(path),
        revision,
    )
}

fn backup_revision_content(
    loc: &LegacyLocations,
    skill: &str,
    revision: &str,
    content: &Path,
) -> AppResult<LocalEditBackup> {
    backup_content(
        loc,
        "revision",
        skill,
        None,
        None,
        &content.to_string_lossy(),
        content,
        Some(revision.to_string()),
    )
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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalEditRevisionEntry {
    pub(crate) revision: String,
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) version: String,
    pub(crate) state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) current_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diff: Option<LocalContentDiff>,
    pub(crate) affected_installs: Vec<String>,
    pub(crate) restore_sources: Vec<RestoreSource>,
    pub(crate) restorable: bool,
    pub(crate) reason: String,
    pub(crate) options: Vec<String>,
    pub(crate) imported_drafts: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct RevisionOwner {
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) version: String,
}

pub(crate) fn find_revision_owner(
    index: &crate::library::LibraryIndex,
    revision: &str,
) -> Option<RevisionOwner> {
    index.skills.iter().find_map(|skill| {
        skill.variants.iter().find_map(|variant| {
            variant.versions.iter().find_map(|version| {
                version
                    .revisions
                    .iter()
                    .any(|entry| entry.revision == revision)
                    .then(|| RevisionOwner {
                        skill: skill.name.clone(),
                        variant: variant.name.clone(),
                        version: version.version.clone(),
                    })
            })
        })
    })
}

fn diff_revision_current(loc: &LegacyLocations, revision: &str) -> Option<LocalContentDiff> {
    let original = revision_file_hashes(loc, revision).ok()?;
    let content = crate::library_install::revision_content_dir(loc, revision);
    let disk = disk_file_hashes(&content).ok()?;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    for (path, sha) in &disk {
        match original.get(path) {
            None => added.push(path.clone()),
            Some(old) if old != sha => modified.push(path.clone()),
            _ => {}
        }
    }
    for path in original.keys() {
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

fn revision_reason(revision: &str, restorable: bool) -> String {
    if restorable {
        format!(
            "可用 library-revision-import {revision} 导入为新修订，或 library-revision-restore {revision} 恢复原状"
        )
    } else {
        format!("没有可靠来源可以恢复原状；可用 library-revision-import {revision} 导入为新修订")
    }
}

fn revision_entry(
    loc: &LegacyLocations,
    state: &LocalEditsState,
    records: &[InstallRecord],
    owner: RevisionOwner,
    revision: &str,
    check: &Check,
) -> LocalEditRevisionEntry {
    let content = crate::library_install::revision_content_dir(loc, revision);
    let fingerprint = check.fingerprint(&content).ok();
    let mut affected: Vec<String> = records
        .iter()
        .filter(|record| {
            record.revision == revision && matches!(record.method.as_str(), "link" | "junction")
        })
        .map(|record| format!("{}@{}", record.skill, record.target))
        .collect();
    affected.sort();
    let sources = restore_sources(loc, records, revision, check);
    let restorable = !sources.is_empty();
    let imported_drafts = state
        .imports
        .iter()
        .filter(|entry| entry.revision == revision)
        .map(|entry| entry.draft_id.clone())
        .collect();
    LocalEditRevisionEntry {
        revision: revision.to_string(),
        skill: owner.skill,
        variant: owner.variant,
        version: owner.version,
        state: "libraryModified".to_string(),
        current_fingerprint: fingerprint,
        diff: diff_revision_current(loc, revision),
        affected_installs: affected,
        restore_sources: sources,
        restorable,
        reason: revision_reason(revision, restorable),
        options: if restorable {
            vec!["import".to_string(), "restore".to_string()]
        } else {
            vec!["import".to_string()]
        },
        imported_drafts,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RevisionImportOutcome {
    pub(crate) status: String,
    pub(crate) draft: crate::library_drafts::DraftDetail,
}

/// 把被直接修改的修订内容导入为待验证草稿；修订与 Harness 均不写。
pub(crate) fn import_modified_revision(
    loc: &LegacyLocations,
    revision: &str,
) -> AppResult<RevisionImportOutcome> {
    let revision = crate::variant_verification::normalize_revision(revision)?;
    let index = crate::library_revisions::read_index(loc)?;
    if find_revision_owner(&index, &revision).is_none() {
        return Err(AppError::Message(format!("修订不存在：{revision}")));
    }
    match crate::library_revisions::revision_integrity(loc, &revision) {
        crate::library_revisions::RevisionIntegrity::Ok => {
            return Err(AppError::Message(format!(
                "修订 {revision} 未被修改，不能导入"
            )))
        }
        crate::library_revisions::RevisionIntegrity::Missing => {
            return Err(AppError::Message(format!("修订不存在：{revision}")))
        }
        crate::library_revisions::RevisionIntegrity::Mismatch => {}
    }
    let content = crate::library_install::revision_content_dir(loc, &revision);
    let fingerprint = revision_fingerprint(&content)?;
    let draft =
        crate::library_drafts::create_from_local_edit(loc, &content, &fingerprint, &revision)?;
    let mut state = read_state(loc)?;
    state.imports.push(ImportedRevision {
        revision,
        draft_id: draft.id.clone(),
        fingerprint,
        at: now_text(),
    });
    write_state(loc, &state)?;
    Ok(RevisionImportOutcome {
        status: "imported".to_string(),
        draft,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoreAffectedInstall {
    pub(crate) id: String,
    pub(crate) target: String,
    pub(crate) target_name: String,
    pub(crate) path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RevisionRestorePreview {
    pub(crate) revision: String,
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) version: String,
    pub(crate) executed: bool,
    pub(crate) preview_id: String,
    pub(crate) state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) current_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diff: Option<LocalContentDiff>,
    pub(crate) restorable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<RestoreSource>,
    pub(crate) restore_sources: Vec<RestoreSource>,
    pub(crate) affected: Vec<RestoreAffectedInstall>,
    pub(crate) backup_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) backup: Option<LocalEditBackup>,
}

fn revision_dir(loc: &LegacyLocations, revision: &str) -> std::path::PathBuf {
    crate::library_install::revision_content_dir(loc, revision)
        .parent()
        .expect("revision content 一定有父目录")
        .to_path_buf()
}

/// 生成修订恢复预览；本身只读。
pub(crate) fn preview_revision_restore(
    loc: &LegacyLocations,
    revision: &str,
) -> AppResult<RevisionRestorePreview> {
    let revision = crate::variant_verification::normalize_revision(revision)?;
    let index = crate::library_revisions::read_index(loc)?;
    let Some(owner) = find_revision_owner(&index, &revision) else {
        return Err(AppError::Message(format!("修订不存在：{revision}")));
    };
    match crate::library_revisions::revision_integrity(loc, &revision) {
        crate::library_revisions::RevisionIntegrity::Ok => {
            return Err(AppError::Message(format!(
                "修订完好，不需要恢复：{revision}"
            )))
        }
        crate::library_revisions::RevisionIntegrity::Missing => {
            return Err(AppError::Message(format!("修订不存在：{revision}")))
        }
        crate::library_revisions::RevisionIntegrity::Mismatch => {}
    }
    let records = crate::library_install::install_records(loc)?;
    let content = crate::library_install::revision_content_dir(loc, &revision);
    let current_fingerprint = revision_fingerprint(&content).ok();
    let sources = restore_sources(loc, &records, &revision, &Check::Fresh);
    let restorable = !sources.is_empty();
    let mut affected: Vec<RestoreAffectedInstall> = records
        .iter()
        .filter(|record| {
            record.revision == revision && matches!(record.method.as_str(), "link" | "junction")
        })
        .map(|record| RestoreAffectedInstall {
            id: format!("{}@{}", record.skill, record.target),
            target: record.target.clone(),
            target_name: record.target_name.clone(),
            path: record.path.clone(),
        })
        .collect();
    affected.sort_by(|a, b| a.id.cmp(&b.id));
    let source = sources.first().cloned();
    let fingerprint = crate::hash::stable_fingerprint(&serde_json::json!({
        "revision": revision,
        "currentFingerprint": current_fingerprint,
        "restoreSources": sources,
        "source": source,
        "affected": affected,
    }))?;
    Ok(RevisionRestorePreview {
        revision: revision.clone(),
        skill: owner.skill,
        variant: owner.variant,
        version: owner.version,
        executed: false,
        preview_id: format!("rp-{}", &fingerprint[..32]),
        state: "libraryModified".to_string(),
        current_fingerprint,
        diff: diff_revision_current(loc, &revision),
        restorable,
        reason: (!restorable).then(|| revision_reason(&revision, false)),
        source,
        restore_sources: sources,
        affected,
        backup_root: backup_root(loc).to_string_lossy().to_string(),
        status: None,
        backup: None,
    })
}

fn cleanup_restore_staging(staging_root: &Path) {
    let _ = crate::revision_guard::remove_tree(staging_root);
    if let Some(parent) = staging_root.parent() {
        if parent
            .read_dir()
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false)
        {
            let _ = fs::remove_dir(parent);
        }
    }
}

fn execute_revision_restore(
    loc: &LegacyLocations,
    preview: &RevisionRestorePreview,
) -> AppResult<LocalEditBackup> {
    let source = preview
        .source
        .clone()
        .ok_or_else(|| AppError::Message(revision_reason(&preview.revision, false)))?;
    let staging_id = new_backup_id();
    let staging_root = loc
        .data_dir
        .join("library/.staging")
        .join(format!("restore-{staging_id}"));
    let staged_content = staging_root.join("content");
    let mut source_content = staged_content.clone();
    let result = (|| -> AppResult<()> {
        match source.kind.as_str() {
            "install" => {
                fs::create_dir_all(&staged_content)?;
                let path = source
                    .path
                    .as_deref()
                    .ok_or_else(|| AppError::Message("install 恢复来源缺少路径".to_string()))?;
                crate::library::copy_content_tree(
                    &crate::hash::resolve_dir_source(Path::new(path)),
                    &staged_content,
                )?;
            }
            "remote" => {
                let staged_revision = staging_root.join("rev");
                crate::library_sync::fetch_remote_revision(
                    loc,
                    &preview.revision,
                    &staged_revision,
                )?;
                source_content = staged_revision.join("content");
            }
            other => return Err(AppError::Message(format!("未知恢复来源：{other}"))),
        }
        let fingerprint = revision_fingerprint(&source_content)?;
        if fingerprint != preview.revision {
            return Err(AppError::Message(format!(
                "恢复来源指纹校验不一致：预期 {}，实际 {fingerprint}",
                preview.revision
            )));
        }
        Ok(())
    })();
    if let Err(error) = result {
        cleanup_restore_staging(&staging_root);
        return Err(error);
    }

    let content = crate::library_install::revision_content_dir(loc, &preview.revision);
    let backup = match backup_revision_content(loc, &preview.skill, &preview.revision, &content) {
        Ok(backup) => backup,
        Err(error) => {
            cleanup_restore_staging(&staging_root);
            return Err(error);
        }
    };
    let revision_dir = revision_dir(loc, &preview.revision);
    let old = revision_dir.join(format!(
        "{}{staging_id}",
        crate::revision_guard::OLD_CONTENT_PREFIX
    ));
    let swap = (|| -> AppResult<()> {
        // 换内容时与同步、清理和启动时的补保护互斥；此前的失败不得留下任何文件（含锁文件），所以到这里才取锁。
        let _lock_file = crate::library_sync::lock_library_sync(loc)?;
        if revision_fingerprint(&content).ok() != preview.current_fingerprint {
            return Err(AppError::Message(
                "修订内容在恢复期间发生了变化，未做替换，请重新预览".to_string(),
            ));
        }
        fs::rename(&content, &old)?;
        let placed = crate::library::fail_point("revision-restore:swap")
            .and_then(|()| Ok(fs::rename(&source_content, &content)?));
        if let Err(error) = placed {
            let _ = fs::rename(&old, &content);
            return Err(error);
        }
        // 换上之后才能保护：受保护的目录在 macOS/Linux 上不能移到别的上级目录。
        let _ = crate::revision_guard::protect_revision(&revision_dir);
        // 新内容已经生效；旧内容没删干净不算恢复失败，下次启动再清理。
        if crate::library::fail_point("revision-restore:cleanup").is_ok() {
            let _ = crate::revision_guard::remove_tree(&old);
        }
        Ok(())
    })();
    cleanup_restore_staging(&staging_root);
    swap?;
    Ok(backup)
}

/// 重新生成恢复预览并确认执行；编号不符或不可恢复时零写入。
/// 执行恢复前的全部校验：预览编号与可用来源。
pub(crate) fn check_restore(preview: &RevisionRestorePreview, preview_id: &str) -> AppResult<()> {
    if preview.preview_id != preview_id {
        return Err(AppError::Message(format!(
            "预览生成后修订内容或恢复来源发生了变化，预览编号已失效，需要重新确认；新的预览编号：{}",
            preview.preview_id
        )));
    }
    if !preview.restorable {
        return Err(AppError::Message(revision_reason(&preview.revision, false)));
    }
    Ok(())
}

pub(crate) fn confirm_revision_restore(
    loc: &LegacyLocations,
    revision: &str,
    preview_id: &str,
) -> AppResult<RevisionRestorePreview> {
    let mut preview = preview_revision_restore(loc, revision)?;
    check_restore(&preview, preview_id)?;
    let backup = execute_revision_restore(loc, &preview)
        .map_err(|error| AppError::Message(format!("恢复失败：{error}")))?;
    preview.executed = true;
    preview.status = Some("restored".to_string());
    preview.backup = Some(backup);
    Ok(preview)
}

/// 只读列出非一致安装；revisions/backups 的完整画面随后续切片填入同一结构。
pub(crate) fn list_local_edits(
    loc: &LegacyLocations,
    skill_filter: Option<&str>,
) -> AppResult<LocalEditsListing> {
    let state = read_state(loc)?;
    let records = crate::library_install::install_records(loc)?;
    let index = crate::library_revisions::read_index(loc)?;
    let check = Check::shown();
    let library_skills: std::collections::BTreeSet<String> = index
        .skills
        .iter()
        .map(|skill| crate::util::normalize_title(&skill.name))
        .collect();
    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    let mut installs = Vec::new();
    for record in &records {
        if hidden.contains(&record.agent_id) {
            continue;
        }
        if skill_filter.is_some_and(|skill| skill != record.skill) {
            continue;
        }
        let Some(view) = classify_record(loc, &state, &record, &check) else {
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
        let deleted_guard = if library_skills.contains(&crate::util::normalize_title(&record.skill))
        {
            None
        } else {
            deleted_skill_guard(&view.state, &record.skill, &record.target, true)
        };
        let (reason, options) = match deleted_guard {
            Some((reason, options)) => (reason, options),
            None => (
                guarded_reason(
                    &view.state,
                    &record.skill,
                    &record.target,
                    view.revision.as_deref(),
                    view.options.iter().any(|option| option == "restore"),
                ),
                view.options.clone(),
            ),
        };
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
            reason,
            current_fingerprint: view.current_fingerprint.clone(),
            diff: diff_against_revision(loc, &record),
            options,
            saved_drafts,
            kept_at,
        });
    }
    for kept in state
        .kept
        .iter()
        .filter(|entry| skill_filter.is_none_or(|skill| skill == entry.skill))
    {
        if records
            .iter()
            .any(|record| record.skill == kept.skill && record.agent_id == kept.agent_id)
        {
            continue;
        }
        let fingerprint = current_fingerprint(&kept.path, &check);
        let view = unmanaged_view("kept", kept.base_revision.clone(), fingerprint);
        let saved_drafts = state
            .saved
            .iter()
            .filter(|entry| entry.skill == kept.skill && entry.agent_id == kept.agent_id)
            .map(|entry| entry.draft_id.clone())
            .collect();
        let deleted_guard = if library_skills.contains(&crate::util::normalize_title(&kept.skill)) {
            None
        } else {
            deleted_skill_guard(&view.state, &kept.skill, &kept.target, false)
        };
        let (reason, options) = match deleted_guard {
            Some((reason, options)) => (reason, options),
            None => (
                guarded_reason(&view.state, &kept.skill, &kept.target, None, false),
                view.options.clone(),
            ),
        };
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
            reason,
            current_fingerprint: view.current_fingerprint.clone(),
            diff: None,
            options,
            saved_drafts,
            kept_at: Some(kept.kept_at.clone()),
        });
    }
    installs.sort_by(|a, b| a.id.cmp(&b.id));
    let mut revisions = Vec::new();
    for skill in &index.skills {
        if skill_filter.is_some_and(|filter| filter != skill.name.as_str()) {
            continue;
        }
        for variant in &skill.variants {
            for version in &variant.versions {
                for library_revision in &version.revisions {
                    if check.integrity(loc, &library_revision.revision)
                        != crate::library_revisions::RevisionIntegrity::Mismatch
                    {
                        continue;
                    }
                    revisions.push(revision_entry(
                        loc,
                        &state,
                        &records,
                        RevisionOwner {
                            skill: skill.name.clone(),
                            variant: variant.name.clone(),
                            version: version.version.clone(),
                        },
                        &library_revision.revision,
                        &check,
                    ));
                }
            }
        }
    }
    revisions.sort_by(|a, b| a.revision.cmp(&b.revision));
    Ok(LocalEditsListing {
        installs,
        revisions,
        backups: state.backups,
    })
}
