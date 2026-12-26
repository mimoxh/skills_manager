//! 工单 17：统一分发预览与按预览编号确认执行。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, revision_fingerprint, LegacyLocations},
    library::RevisionIndex,
    library_install::{
        contained_in_isolation, distributable_for, local_harnesses, place_for, plan_item,
        read_store, record_at, record_for_target, record_matches_disk, resolve_harness,
        revision_content_dir, target_display_name, write_store, InstallItem, InstallRecord,
    },
    library_revisions::read_index,
    local_copies::Check,
    variant_verification::canonical_target,
};
use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub struct DistributionRequest {
    pub skill: String,
    pub targets: Vec<String>,
    pub removes: Vec<String>,
    pub replaces: Vec<String>,
    pub choices: Vec<(String, String)>,
    pub preview_id: Option<String>,
    pub select: Vec<String>,
    pub deselect: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistributionGroup {
    pub target: String,
    pub target_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills_path: Option<String>,
    pub items: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistributionBackup {
    pub id: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistributionItem {
    pub id: String,
    pub action: String,
    pub cause: String,
    #[serde(flatten)]
    pub install: InstallItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<RevisionDiff>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_edit: Option<crate::local_edits::LocalEditView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<DistributionBackup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    pub observed: String,
    pub selectable: bool,
    pub default_selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistributionConflict {
    pub path: String,
    pub items: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistributionSummary {
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DistributionPreview {
    pub skill: String,
    pub executed: bool,
    pub preview_id: String,
    pub groups: Vec<DistributionGroup>,
    pub items: Vec<DistributionItem>,
    pub conflicts: Vec<DistributionConflict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<DistributionSummary>,
}

pub(crate) fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

pub(crate) fn observed_state(path: &Path, check: &Check) -> String {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return "absent".to_string();
    };
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path)
            .map(|target| target.to_string_lossy().to_string())
            .unwrap_or_default();
        format!("link:{target}")
    } else if meta.is_dir() {
        match check.fingerprint(path) {
            Ok(fingerprint) => format!("dir:{fingerprint}"),
            Err(error) => format!("dir:error:{error}"),
        }
    } else {
        "file".to_string()
    }
}

fn remove_item(
    loc: &LegacyLocations,
    skill_name: &str,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
    check: &Check,
) -> InstallItem {
    let mut item = InstallItem::empty(target);
    let harness = match resolve_harness(loc, harnesses, target) {
        Ok(harness) => harness,
        Err((harness, reason)) => {
            if let Some(harness) = harness {
                item.target_name = harness.target_name.clone();
                item.set_place(harness, None);
            }
            item.reason = Some(reason);
            return item;
        }
    };
    item.target_name = harness.target_name.clone();
    let place = place_for(harnesses, harness, &store.installs, skill_name);
    let recorded = record_at(&store.installs, skill_name, place);
    item.set_place(place, recorded);
    let Some(record) = recorded else {
        item.reason = Some(format!(
            "本程序没有在 {} 安装过 {skill_name}，无法移除",
            item.target_name
        ));
        return item;
    };
    item.variant = Some(record.variant.clone());
    item.selection = Some(record.selection.clone());
    item.mode = Some(record.mode.clone());
    item.version = Some(record.version.clone());
    item.path = Some(record.path.clone());
    if !record_matches_disk(record, check) {
        item.status = "blocked".to_string();
        item.reason = Some("已安装目录与安装记录不一致（可能被本机修改），暂不移除".to_string());
        return item;
    }
    let path = PathBuf::from(&record.path);
    if !contained_in_isolation(&path) {
        item.reason = Some("目标目录不在隔离根目录内，已跳过".to_string());
        return item;
    }
    item.status = "ready".to_string();
    item
}

fn revision_file_hashes(
    loc: &LegacyLocations,
    revision: &str,
) -> AppResult<BTreeMap<String, String>> {
    let path = revision_content_dir(loc, revision)
        .parent()
        .ok_or_else(|| AppError::Message("修订目录没有父目录".to_string()))?
        .join("revision.json");
    let text = fs::read_to_string(&path).map_err(|error| {
        AppError::Message(format!("修订清单不可读 {}：{error}", path.display()))
    })?;
    let index: RevisionIndex = serde_json::from_str(&text).map_err(|error| {
        AppError::Message(format!("修订清单无法解析 {}：{error}", path.display()))
    })?;
    Ok(index
        .files
        .into_iter()
        .map(|file| (file.path, file.sha256))
        .collect())
}

fn revision_diff(
    loc: &LegacyLocations,
    action: &str,
    from_revision: Option<&str>,
    to_revision: Option<&str>,
) -> AppResult<Option<RevisionDiff>> {
    let diff = match action {
        "install" => {
            let Some(to) = to_revision else {
                return Ok(None);
            };
            RevisionDiff {
                added: revision_file_hashes(loc, to)?.keys().cloned().collect(),
                removed: Vec::new(),
                modified: Vec::new(),
            }
        }
        "update" | "pin" | "rollback" => {
            let (Some(from), Some(to)) = (from_revision, to_revision) else {
                return Ok(None);
            };
            let from = revision_file_hashes(loc, from)?;
            let to = revision_file_hashes(loc, to)?;
            let mut added = Vec::new();
            let mut removed = Vec::new();
            let mut modified = Vec::new();
            for (path, sha) in &to {
                match from.get(path) {
                    None => added.push(path.clone()),
                    Some(old) if old != sha => modified.push(path.clone()),
                    _ => {}
                }
            }
            for path in from.keys() {
                if !to.contains_key(path) {
                    removed.push(path.clone());
                }
            }
            RevisionDiff {
                added,
                removed,
                modified,
            }
        }
        "remove" => {
            let Some(from) = from_revision else {
                return Ok(None);
            };
            RevisionDiff {
                added: Vec::new(),
                removed: revision_file_hashes(loc, from)?.keys().cloned().collect(),
                modified: Vec::new(),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(diff))
}

pub(crate) fn wrap_item(
    loc: &LegacyLocations,
    skill_name: &str,
    install: InstallItem,
    action: &str,
    cause: String,
    from_revision: Option<String>,
    check: &Check,
) -> AppResult<DistributionItem> {
    let selectable = install.status == "ready";
    let diff = revision_diff(
        loc,
        action,
        from_revision.as_deref(),
        install.revision.as_deref(),
    )?;
    Ok(DistributionItem {
        id: format!("{skill_name}@{}", install.target),
        action: action.to_string(),
        cause,
        observed: install
            .path
            .as_deref()
            .map(|path| observed_state(Path::new(path), check))
            .unwrap_or_else(|| "absent".to_string()),
        selectable,
        default_selected: selectable && !matches!(action, "remove" | "register"),
        method: if matches!(action, "install" | "update") {
            Some("link".to_string())
        } else {
            None
        },
        from_revision,
        diff,
        local_edit: None,
        backup: None,
        install,
        result: None,
    })
}

/// 接管待确认副本作为登记项进入分发预览；内容变化或副本缺失的阻断，勾选确认后才登记。
/// 给出 `only` 时只看这一个 Skill；返回值带上所属 Skill。
fn takeover_registration_items(
    loc: &LegacyLocations,
    only: Option<&str>,
    library: &crate::library::LibraryIndex,
    harnesses: &[crate::library_install::LocalHarness],
    check: &Check,
) -> AppResult<Vec<(String, DistributionItem)>> {
    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    let mut items: Vec<(String, DistributionItem)> = Vec::new();
    for record in crate::harness_takeover::list_takeovers(loc)?
        .into_iter()
        .filter(|record| record.awaits_registration())
        .filter(|record| only.is_none_or(|skill| skill == record.skill))
        .filter(|record| !hidden.contains(&record.harness))
    {
        let skill_name = record.skill.as_str();
        let harness = harnesses
            .iter()
            .find(|harness| harness.agent_id == record.harness);
        let (target, target_name) = match harness {
            Some(harness) => (harness.target.clone(), harness.target_name.clone()),
            None => (record.harness_type.clone(), record.harness_name.clone()),
        };
        let mut item = InstallItem::empty(&target);
        item.target_name = target_name.clone();
        item.agent_id = Some(record.harness.clone());
        if let Some(harness) = harness {
            item.set_place(harness, None);
            // 副本可能在这个工具的另一个目录里；登记的是它实际所在的那一个。
            let parent = Path::new(&record.path).parent();
            if let Some(root) = harness.reads.iter().find(|root| {
                root.kind == crate::harness::RootKind::Own && parent == Some(root.path.as_path())
            }) {
                item.skills_path = Some(root.path.to_string_lossy().to_string());
            }
        }
        item.path = Some(record.path.clone());
        item.variant = Some(record.variant.clone());
        item.version = Some(record.version.clone());
        item.revision = Some(record.revision.clone());
        if harness.is_none() {
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "本机未找到 Harness {}（{}），不能登记",
                record.harness_name, record.harness
            ));
        } else if !library.skills.iter().any(|skill| skill.name == skill_name) {
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "资源库中已没有 Skill「{skill_name}」，不能登记；副本保持不变"
            ));
        } else if fs::symlink_metadata(Path::new(&record.path)).is_err() {
            item.status = "blocked".to_string();
            item.reason = Some(format!("副本 {} 已不存在，不能登记", record.path));
        } else if !contained_in_isolation(Path::new(&record.path)) {
            item.reason = Some("目标目录不在隔离根目录内，已跳过".to_string());
        } else if let Some(reason) = crate::harness_takeover::cannot_manage_reason(
            Path::new(item.skills_path.as_deref().unwrap_or_default()),
            skill_name,
            Path::new(&record.path),
        ) {
            item.status = "blocked".to_string();
            item.reason = Some(reason);
        } else {
            match check.fingerprint(Path::new(&record.path)) {
                Ok(fingerprint) if fingerprint == record.fingerprint => {
                    item.status = "ready".to_string();
                }
                _ => {
                    item.status = "blocked".to_string();
                    item.reason = Some(format!(
                        "副本 {} 内容在接管后已变化，不能登记为本程序管理",
                        record.path
                    ));
                }
            }
        }
        let cause = format!(
            "接管登记：{} 中的 {} 已接管为 {}/{} {}，待确认；勾选后登记为本程序管理",
            target_name, record.path, record.skill, record.variant, record.version
        );
        let mut wrapped = wrap_item(loc, skill_name, item, "register", cause, None, check)?;
        let dir_name = Path::new(&record.path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| record.path.clone());
        let id = format!("{skill_name}@{target}#{dir_name}");
        let same = |id: &str| items.iter().any(|(_, item)| item.id == id);
        // 同一类 Harness 有多个目录时编号会撞，后面的加序号。
        wrapped.id = if same(&id) {
            (2..)
                .map(|number| format!("{id}#{number}"))
                .find(|id| !same(id))
                .unwrap_or(id)
        } else {
            id
        };
        items.push((record.skill.clone(), wrapped));
    }
    Ok(items)
}

/// 批量登记的一项：分发项加上所属 Skill。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationItem {
    pub skill: String,
    #[serde(flatten)]
    pub item: DistributionItem,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationPreview {
    pub executed: bool,
    pub preview_id: String,
    pub items: Vec<RegistrationItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<DistributionSummary>,
}

/// 只读列出全部接管待确认的副本；一项都不默认勾选，不能登记的写明原因。
pub fn preview_registrations(loc: &LegacyLocations) -> AppResult<RegistrationPreview> {
    registration_preview(loc, &Check::shown())
}

/// 供显示时可用缓存；登记执行前必须传 Check::Fresh。
fn registration_preview(loc: &LegacyLocations, check: &Check) -> AppResult<RegistrationPreview> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    // 先读一遍安装记录：读不出来时不给出可以确认的预览。
    crate::library_install::install_records(loc)?;
    let items: Vec<RegistrationItem> =
        takeover_registration_items(loc, None, &read_index(loc)?, &local_harnesses(loc), check)?
            .into_iter()
            .map(|(skill, item)| RegistrationItem { skill, item })
            .collect();
    let fingerprint = crate::hash::stable_fingerprint(&(1u32, &items))?;
    Ok(RegistrationPreview {
        executed: false,
        preview_id: format!("tr-{}", &fingerprint[..32]),
        items,
        summary: None,
    })
}

/// 登记执行前的校验：预览编号与勾选项；返回要登记的项。
pub(crate) fn check_registrations(
    preview: &RegistrationPreview,
    preview_id: Option<&String>,
    select: &[String],
    deselect: &[String],
) -> AppResult<BTreeSet<String>> {
    check_preview_id(preview_id, &preview.preview_id)?;
    let items: Vec<DistributionItem> = preview.items.iter().map(|row| row.item.clone()).collect();
    resolve_selection(&items, select, deselect)
}

/// 重新生成预览，编号一致后只登记勾选项；不动任何 Skill 目录。
pub fn confirm_registrations(
    loc: &LegacyLocations,
    preview_id: &str,
    select: &[String],
    deselect: &[String],
) -> AppResult<RegistrationPreview> {
    let mut preview = registration_preview(loc, &Check::Fresh)?;
    let selected = check_registrations(&preview, Some(&preview_id.to_string()), select, deselect)?;
    let mut entries: Vec<(String, DistributionItem)> = std::mem::take(&mut preview.items)
        .into_iter()
        .map(|row| (row.skill, row.item))
        .collect();
    preview.summary = Some(execute_selected(loc, &mut entries, &selected)?);
    preview.executed = true;
    preview.items = entries
        .into_iter()
        .map(|(skill, item)| RegistrationItem { skill, item })
        .collect();
    Ok(preview)
}

fn convert_local_diff(diff: crate::local_edits::LocalContentDiff) -> RevisionDiff {
    RevisionDiff {
        added: diff.added,
        removed: diff.removed,
        modified: diff.modified,
    }
}

/// 构造某个目标的替换项；ready 且非自管时附带 keepLocal 竞争项。
fn replace_preview_items(
    loc: &LegacyLocations,
    skill: &crate::library::LibrarySkill,
    skill_name: &str,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
    choices: &BTreeMap<String, String>,
    local_state: &crate::local_edits::LocalEditsState,
    check: &Check,
) -> AppResult<Vec<DistributionItem>> {
    let install = plan_item(loc, skill, harnesses, store, target, choices, check);
    let agent_id = install.agent_id.clone().unwrap_or_default();
    let record = store
        .installs
        .iter()
        .find(|record| record.skill == skill_name && record.agent_id == agent_id);
    let harness_path = install.skills_path.as_ref().map(|skills_path| {
        PathBuf::from(skills_path)
            .join(crate::library_install::sanitize_component(skill_name))
            .to_string_lossy()
            .to_string()
    });
    let path = install
        .path
        .clone()
        .or(harness_path)
        .or_else(|| record.map(|record| record.path.clone()));
    let mut install = install;
    if install.path.is_none() {
        install.path = path.clone();
    }
    let exists = path
        .as_deref()
        .is_some_and(|path| fs::symlink_metadata(Path::new(path)).is_ok());
    let kept = crate::local_edits::kept_entry(local_state, skill_name, &agent_id);
    let local_edit = if let Some(record) = record {
        crate::local_edits::classify_record(loc, local_state, record, check)
    } else {
        path.as_deref().map(|path| {
            crate::local_edits::unmanaged_view(
                if kept.is_some() { "kept" } else { "occupied" },
                kept.and_then(|entry| entry.base_revision.clone()),
                check.fingerprint(Path::new(path)).ok(),
            )
        })
    };
    let revision = install.revision.clone();
    let target_revision_missing = revision.is_none();
    let unmodified =
        record.is_some_and(|record| record_matches_disk(record, check)) && kept.is_none();
    if target_revision_missing {
        // 保留 plan_item 对变体缺失/多 Harness 的原始说明。
    } else if !exists {
        install.status = "skipped".to_string();
        install.reason = Some("替换目标不存在，不能替换".to_string());
    } else if unmodified {
        install.status = "skipped".to_string();
        install.reason = Some("没有本机修改，不能替换".to_string());
    } else {
        let revision = revision.clone().unwrap_or_default();
        if !distributable_for(loc, harnesses, record, &revision, target, check) {
            install.status = "blocked".to_string();
            install.reason = Some(format!(
                "目标修订未通过对 {} 的验证，不能替换",
                install.target_name
            ));
        } else {
            let links = crate::library::outside_symlinks(&revision_content_dir(loc, &revision))?;
            if links.is_empty() {
                install.status = "ready".to_string();
                install.reason = None;
            } else {
                install.status = "blocked".to_string();
                install.reason = Some("目标修订包含越界符号链接，不能替换".to_string());
            }
            install.outside_links = links;
        }
    }
    let from_revision = record
        .map(|record| record.revision.clone())
        .or_else(|| kept.and_then(|entry| entry.base_revision.clone()));
    let revision_text = install.revision.clone().unwrap_or_default();
    let cause = if revision_text.is_empty() {
        "替换：备份本机内容后恢复资源库跟踪".to_string()
    } else {
        format!("替换：备份本机内容后安装修订 {revision_text}，恢复资源库跟踪")
    };
    let mut wrapped = wrap_item(
        loc,
        skill_name,
        install,
        "replace",
        cause,
        from_revision,
        check,
    )?;
    wrapped.selectable = wrapped.install.status == "ready";
    wrapped.default_selected = false;
    wrapped.method = Some("link".to_string());
    wrapped.local_edit = local_edit.clone();
    if let (Some(path), Some(revision)) = (
        wrapped.install.path.clone(),
        wrapped.install.revision.clone(),
    ) {
        wrapped.diff =
            crate::local_edits::diff_for_replace(loc, &path, &revision).map(convert_local_diff);
    }
    let mut items = vec![wrapped];
    let replace_item = &items[0];
    if replace_item.install.status == "ready"
        && local_edit.as_ref().is_some_and(|view| view.state != "kept")
    {
        let mut local_install = replace_item.install.clone();
        local_install.revision = None;
        local_install.variant = None;
        local_install.version = None;
        let mut companion = wrap_item(
            loc,
            skill_name,
            local_install,
            "keepLocal",
            "保留本机内容：不再由资源库覆盖，之后可用替换恢复跟踪".to_string(),
            None,
            check,
        )?;
        companion.id = format!("{skill_name}@{target}#local");
        companion.selectable = true;
        companion.default_selected = false;
        companion.local_edit = local_edit;
        items.push(companion);
    }
    Ok(items)
}

struct NormalizedRequest {
    targets: Vec<String>,
    removes: Vec<String>,
    replaces: Vec<String>,
    choices: BTreeMap<String, String>,
}

fn normalized_request(
    loc: &LegacyLocations,
    req: &DistributionRequest,
    skill: &crate::library::LibrarySkill,
) -> AppResult<NormalizedRequest> {
    let mut targets = Vec::new();
    let mut seen_targets = BTreeSet::new();
    for target in &req.targets {
        let canonical = canonical_target(loc, target)?;
        if seen_targets.insert(canonical.clone()) {
            targets.push(canonical);
        }
    }
    let mut removes = Vec::new();
    let mut seen_removes = BTreeSet::new();
    for target in &req.removes {
        let canonical = canonical_target(loc, target)?;
        if seen_targets.contains(&canonical) {
            return Err(AppError::Message(format!(
                "同一目标不能同时出现在 --target 与 --remove 中：{canonical}"
            )));
        }
        if seen_removes.insert(canonical.clone()) {
            removes.push(canonical);
        }
    }
    let mut replaces = Vec::new();
    let mut seen_replaces = BTreeSet::new();
    for target in &req.replaces {
        let canonical = canonical_target(loc, target)?;
        if seen_targets.contains(&canonical) {
            return Err(AppError::Message(format!(
                "同一目标不能同时出现在 --target 与 --replace 中：{canonical}"
            )));
        }
        if seen_removes.contains(&canonical) {
            return Err(AppError::Message(format!(
                "同一目标不能同时出现在 --remove 与 --replace 中：{canonical}"
            )));
        }
        if seen_replaces.insert(canonical.clone()) {
            replaces.push(canonical);
        }
    }
    if targets.is_empty() && removes.is_empty() && replaces.is_empty() {
        return Err(AppError::Message(
            "用法: skills-manager library-distribute <Skill> (--target <目标>... | --remove <目标>... | --replace <目标>...) [--variant <目标>=<变体>]... [--preview-id <编号> [--select <项>]... [--deselect <项>]...] [--json]".to_string(),
        ));
    }

    let mut choices = BTreeMap::new();
    for (target, variant) in &req.choices {
        let canonical = canonical_target(loc, target)?;
        if !targets.contains(&canonical) && !replaces.contains(&canonical) {
            return Err(AppError::Message(format!(
                "--variant 指定的目标 {canonical} 不在 --target 中"
            )));
        }
        if !skill.variants.iter().any(|entry| &entry.name == variant) {
            return Err(AppError::Message(format!(
                "Skill {} 没有变体：{variant}",
                req.skill
            )));
        }
        if choices.insert(canonical, variant.clone()).is_some() {
            return Err(AppError::Message(format!("重复指定目标变体：{target}")));
        }
    }
    Ok(NormalizedRequest {
        targets,
        removes,
        replaces,
        choices,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewFingerprint<'a> {
    format_version: u32,
    skill: &'a str,
    targets: &'a [String],
    removes: &'a [String],
    replaces: &'a [String],
    choices: &'a BTreeMap<String, String>,
    items: &'a [DistributionItem],
    conflicts: &'a [DistributionConflict],
}

fn finish_preview(
    skill_name: &str,
    normalized: &NormalizedRequest,
    mut items: Vec<DistributionItem>,
) -> AppResult<DistributionPreview> {
    let mut by_path: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if item.selectable
            && matches!(
                item.action.as_str(),
                "install" | "update" | "replace" | "keepLocal"
            )
        {
            if let Some(path) = &item.install.path {
                by_path.entry(path.clone()).or_default().push(index);
            }
        }
    }
    let mut conflicts = Vec::new();
    for (path, indexes) in by_path {
        if indexes.len() < 2 {
            continue;
        }
        let ids: Vec<String> = indexes
            .iter()
            .map(|index| items[*index].id.clone())
            .collect();
        let sources = indexes
            .iter()
            .map(|index| {
                let item = &items[*index];
                if item.action == "keepLocal" {
                    "本机内容".to_string()
                } else {
                    format!(
                        "{} / {} / {}",
                        item.install.target_name,
                        item.install.variant.as_deref().unwrap_or(""),
                        item.install.revision.as_deref().unwrap_or("")
                    )
                }
            })
            .collect::<Vec<_>>()
            .join("；");
        for index in &indexes {
            let item = &mut items[*index];
            item.default_selected = false;
            let addition = format!("同一目录 {path} 有多个来源（{sources}），必须选择其一");
            item.install.reason = Some(match item.install.reason.take() {
                Some(reason) => format!("{reason}；{addition}"),
                None => addition,
            });
        }
        conflicts.push(DistributionConflict { path, items: ids });
    }

    let mut groups = Vec::new();
    for target in normalized
        .targets
        .iter()
        .chain(normalized.removes.iter())
        .chain(normalized.replaces.iter())
    {
        let target_items: Vec<&DistributionItem> = items
            .iter()
            .filter(|item| item.install.target == *target)
            .collect();
        groups.push(DistributionGroup {
            target: target.clone(),
            target_name: target_items
                .first()
                .map(|item| item.install.target_name.clone())
                .unwrap_or_else(|| target_display_name(target)),
            agent_id: target_items
                .first()
                .and_then(|item| item.install.agent_id.clone()),
            skills_path: target_items
                .first()
                .and_then(|item| item.install.skills_path.clone()),
            items: target_items.iter().map(|item| item.id.clone()).collect(),
        });
    }

    let mut covered: BTreeSet<String> = normalized
        .targets
        .iter()
        .chain(normalized.removes.iter())
        .chain(normalized.replaces.iter())
        .cloned()
        .collect();
    for item in &items {
        if covered.insert(item.install.target.clone()) {
            groups.push(DistributionGroup {
                target: item.install.target.clone(),
                target_name: item.install.target_name.clone(),
                agent_id: item.install.agent_id.clone(),
                skills_path: item.install.skills_path.clone(),
                items: items
                    .iter()
                    .filter(|entry| entry.install.target == item.install.target)
                    .map(|entry| entry.id.clone())
                    .collect(),
            });
        }
    }

    let fingerprint = crate::hash::stable_fingerprint(&PreviewFingerprint {
        format_version: 1,
        skill: skill_name,
        targets: &normalized.targets,
        removes: &normalized.removes,
        replaces: &normalized.replaces,
        choices: &normalized.choices,
        items: &items,
        conflicts: &conflicts,
    })?;
    Ok(DistributionPreview {
        skill: skill_name.to_string(),
        executed: false,
        preview_id: format!("dp-{}", &fingerprint[..32]),
        groups,
        items,
        conflicts,
        summary: None,
    })
}

/// 几个工具共用同一个目录时，同一处只执行一次：后面的并到第一项。
/// 内容不同的不合并，仍由目录冲突要求选择其一。
pub(crate) fn merge_same_place(items: &mut Vec<DistributionItem>) {
    let mut first: BTreeMap<(String, String, Option<String>), String> = BTreeMap::new();
    let mut merged = BTreeSet::new();
    for item in items.iter_mut() {
        let Some(path) = item.install.path.clone().filter(|_| item.selectable) else {
            continue;
        };
        if item.action == "keepLocal" {
            continue;
        }
        let key = (path, item.action.clone(), item.install.revision.clone());
        let Some(name) = first.get(&key) else {
            first.insert(key, item.install.target_name.clone());
            continue;
        };
        item.install.status = "skipped".to_string();
        item.install.reason = Some(format!("和 {name} 共用共享目录，随那一项一起变更，不重复执行"));
        item.selectable = false;
        item.default_selected = false;
        merged.insert(item.install.target.clone());
    }
    items.retain(|item| {
        item.action != "keepLocal" || !merged.contains(&item.install.target)
    });
}

/// 同一次请求里还有工具要用共享目录里的这一份时，不能从另一个工具移除它。
fn block_needed_removes(items: &mut [DistributionItem], targets: &[String]) {
    let needed: BTreeMap<String, String> = items
        .iter()
        .filter(|item| item.action != "remove" && targets.contains(&item.install.target))
        .filter_map(|item| {
            Some((item.install.path.clone()?, item.install.target_name.clone()))
        })
        .collect();
    for item in items.iter_mut().filter(|item| item.action == "remove" && item.selectable) {
        let Some(name) = item.install.path.as_ref().and_then(|path| needed.get(path)) else {
            continue;
        };
        item.install.status = "blocked".to_string();
        item.install.reason = Some(format!(
            "{name} 仍要用共享目录里的这一份，不能只从 {} 移除",
            item.install.target_name
        ));
        item.selectable = false;
        item.default_selected = false;
    }
}

/// 生成一个目标上的安装/保持/更新项；分发预览与批量更新共用同一判定。
pub(crate) fn target_item(
    loc: &LegacyLocations,
    skill: &crate::library::LibrarySkill,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
    choices: &BTreeMap<String, String>,
    check: &Check,
) -> AppResult<DistributionItem> {
    let install = plan_item(loc, skill, harnesses, store, target, choices, check);
    let record = install
        .agent_id
        .as_ref()
        .and_then(|agent_id| {
            store
                .installs
                .iter()
                .find(|record| record.skill == skill.name && &record.agent_id == agent_id)
        })
        .cloned();
    let (action, cause, from_revision) = if let Some(record) = record {
        if install.revision.as_deref() != Some(record.revision.as_str()) {
            (
                "update",
                format!(
                    "更新：变体 {} 的推荐修订已从 {} 变为 {}",
                    record.variant,
                    record.revision,
                    recommended_text(&install)
                ),
                Some(record.revision.clone()),
            )
        } else {
            (
                "keep",
                format!("保持：{} 已安装 {}", install.target_name, skill.name),
                Some(record.revision.clone()),
            )
        }
    } else {
        (
            "install",
            format!("新安装：{} 尚未安装 {}", install.target_name, skill.name),
            None,
        )
    };
    wrap_item(
        loc,
        &skill.name,
        install,
        action,
        cause,
        from_revision,
        check,
    )
}

fn apply_local_edit_guards(
    loc: &LegacyLocations,
    store: &crate::library_install::InstallStore,
    local_state: &crate::local_edits::LocalEditsState,
    items: &mut [DistributionItem],
    skill: &str,
    record_matches: impl Fn(&InstallRecord, &DistributionItem) -> bool,
    check: &Check,
) {
    for item in items {
        if matches!(item.action.as_str(), "replace" | "keepLocal") {
            continue;
        }
        let Some(agent_id) = item.install.agent_id.as_deref() else {
            continue;
        };
        let Some(record) = store
            .installs
            .iter()
            .find(|record| record_matches(record, item))
        else {
            if let Some(kept) = crate::local_edits::kept_entry(local_state, skill, agent_id) {
                let fingerprint = item
                    .install
                    .path
                    .as_deref()
                    .and_then(|path| check.fingerprint(Path::new(path)).ok());
                let local_edit = crate::local_edits::unmanaged_view(
                    "kept",
                    kept.base_revision.clone(),
                    fingerprint,
                );
                let guarded = crate::local_edits::guarded_reason(
                    &local_edit.state,
                    skill,
                    &item.install.target,
                    None,
                    false,
                );
                item.install.status = "skipped".to_string();
                item.install.reason = Some(match item.install.reason.take() {
                    Some(reason) => format!("{reason}；{guarded}"),
                    None => guarded,
                });
                item.selectable = false;
                item.default_selected = false;
                item.local_edit = Some(local_edit);
            }
            continue;
        };
        let Some(local_edit) = crate::local_edits::classify_record(loc, local_state, record, check)
        else {
            continue;
        };
        let guarded = crate::local_edits::guarded_reason(
            &local_edit.state,
            skill,
            &item.install.target,
            local_edit.revision.as_deref(),
            local_edit.options.iter().any(|option| option == "restore"),
        );
        let original_action = item.action.clone();
        if local_edit.state == "kept" {
            item.action = "keep".to_string();
            if original_action == "remove" {
                item.install.status = "blocked".to_string();
                item.install.reason = Some(
                    "本机自管：本机自管的内容不会被移除；如需恢复跟踪请使用 --replace".to_string(),
                );
            } else {
                item.install.status = "skipped".to_string();
                item.install.reason = Some(guarded.clone());
            }
        } else {
            item.install.status = "blocked".to_string();
            item.install.reason = Some(guarded.clone());
        }
        item.selectable = false;
        item.default_selected = false;
        item.local_edit = Some(local_edit);
    }
}

/// 只读生成统一分发预览；不写 Harness、资源库或安装记录。
pub fn preview_distribution(
    loc: &LegacyLocations,
    req: &DistributionRequest,
) -> AppResult<DistributionPreview> {
    distribution_preview(loc, req, &Check::Fresh)
}

/// 供显示时可用缓存；分发执行前必须传 Check::Fresh。
pub(crate) fn distribution_preview(
    loc: &LegacyLocations,
    req: &DistributionRequest,
    check: &Check,
) -> AppResult<DistributionPreview> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let Some(skill) = index.skills.iter().find(|skill| skill.name == req.skill) else {
        if let Some(display) =
            crate::library_deletions::deleted_skill_display(loc, &index, &req.skill)
        {
            return preview_deleted_distribution(loc, req, &display, check);
        }
        return Err(AppError::Message(format!(
            "资源库中不存在 Skill：{}",
            req.skill
        )));
    };
    let normalized = normalized_request(loc, req, skill)?;
    let harnesses = local_harnesses(loc);
    let store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "安装记录格式版本不受支持：{}",
            store.format_version
        )));
    }

    let mut items = Vec::new();
    for target in &normalized.targets {
        items.push(target_item(
            loc,
            skill,
            &harnesses,
            &store,
            target,
            &normalized.choices,
            check,
        )?);
    }
    for target in &normalized.removes {
        let install = remove_item(loc, &req.skill, &harnesses, &store, target, check);
        let from_revision = install
            .agent_id
            .as_ref()
            .and_then(|agent_id| {
                store
                    .installs
                    .iter()
                    .find(|record| record.skill == req.skill && &record.agent_id == agent_id)
            })
            .map(|record| record.revision.clone());
        items.push(wrap_item(
            loc,
            &req.skill,
            install.clone(),
            "remove",
            format!("移除：请求从 {} 移除 {}", install.target_name, req.skill),
            from_revision,
            check,
        )?);
    }
    let local_state = crate::local_edits::read_state(loc)?;
    for target in &normalized.replaces {
        items.extend(replace_preview_items(
            loc,
            skill,
            &req.skill,
            &harnesses,
            &store,
            target,
            &normalized.choices,
            &local_state,
            check,
        )?);
    }
    apply_local_edit_guards(
        loc,
        &store,
        &local_state,
        &mut items,
        &req.skill,
        |record, item| {
            record.skill == req.skill
                && Some(record.agent_id.as_str()) == item.install.agent_id.as_deref()
        },
        check,
    );
    for item in &mut items {
        if item.local_edit.is_some() || matches!(item.action.as_str(), "replace" | "keepLocal") {
            continue;
        }
        let Some(revision) = item.install.revision.clone() else {
            continue;
        };
        if check.integrity(loc, &revision) != crate::library_revisions::RevisionIntegrity::Mismatch
        {
            continue;
        }
        let content = revision_content_dir(loc, &revision);
        let fingerprint = check.fingerprint(&content).ok();
        let view = crate::local_edits::library_modified_view(loc, &revision, fingerprint, check);
        let reason = crate::local_edits::guarded_reason(
            "libraryModified",
            &req.skill,
            &item.install.target,
            Some(&revision),
            view.options.iter().any(|option| option == "restore"),
        );
        item.install.reason = Some(match item.install.reason.take() {
            Some(existing) if !existing.starts_with("资源库内容被直接修改：") => {
                format!("{reason}；{existing}")
            }
            Some(existing) => existing,
            None => reason,
        });
        item.selectable = false;
        item.default_selected = false;
        item.local_edit = Some(view);
    }
    items.extend(
        takeover_registration_items(loc, Some(&req.skill), &index, &harnesses, check)?
            .into_iter()
            .map(|(_, item)| item),
    );
    block_needed_removes(&mut items, &normalized.targets);
    merge_same_place(&mut items);
    finish_preview(&req.skill, &normalized, items)
}

/// 已删除 Skill 的分发预览：只对安装记录覆盖的目标生成移除项；不带目标时覆盖全部已安装目标。
fn preview_deleted_distribution(
    loc: &LegacyLocations,
    req: &DistributionRequest,
    display: &str,
    check: &Check,
) -> AppResult<DistributionPreview> {
    if !req.targets.is_empty() || !req.choices.is_empty() {
        return Err(AppError::Message(format!(
            "Skill {display} 已从资源库删除，只能用 --remove 移除本机安装"
        )));
    }
    let store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "安装记录格式版本不受支持：{}",
            store.format_version
        )));
    }
    let harnesses = local_harnesses(loc);
    let normalized_name = crate::util::normalize_title(display);
    let mut removes = Vec::new();
    let mut seen = BTreeSet::new();
    for target in &req.removes {
        let canonical = canonical_target(loc, target)?;
        if seen.insert(canonical.clone()) {
            removes.push(canonical);
        }
    }
    if removes.is_empty() {
        let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
        let mut installed = BTreeSet::new();
        for record in &store.installs {
            if crate::util::normalize_title(&record.skill) == normalized_name
                && !hidden.contains(&record.agent_id)
            {
                installed.insert(record.target.clone());
            }
        }
        removes = installed.into_iter().collect();
    }
    let normalized = NormalizedRequest {
        targets: Vec::new(),
        removes,
        replaces: Vec::new(),
        choices: BTreeMap::new(),
    };
    let mut items = Vec::new();
    for target in &normalized.removes {
        let record_skill = store
            .installs
            .iter()
            .find(|record| crate::util::normalize_title(&record.skill) == normalized_name)
            .map(|record| record.skill.clone());
        let record = record_skill
            .as_deref()
            .and_then(|skill| record_for_target(loc, &store.installs, skill, target));
        let record_skill = record
            .as_ref()
            .map(|record| record.skill.clone())
            .unwrap_or_else(|| display.to_string());
        let install = remove_item(loc, &record_skill, &harnesses, &store, target, check);
        let from_revision = record.map(|record| record.revision.clone());
        items.push(wrap_item(
            loc,
            display,
            install.clone(),
            "remove",
            format!(
                "卸载建议：{display} 已从资源库删除；Harness 中的安装保持不变，勾选确认后才移除"
            ),
            from_revision,
            check,
        )?);
    }
    let local_state = crate::local_edits::read_state(loc)?;
    apply_local_edit_guards(
        loc,
        &store,
        &local_state,
        &mut items,
        display,
        |record, item| {
            Some(record.agent_id.as_str()) == item.install.agent_id.as_deref()
                && crate::util::normalize_title(&record.skill) == normalized_name
        },
        check,
    );
    for item in &mut items {
        let Some(local_edit) = item.local_edit.as_mut() else {
            continue;
        };
        let record = store.installs.iter().find(|record| {
            Some(record.agent_id.as_str()) == item.install.agent_id.as_deref()
                && crate::util::normalize_title(&record.skill) == normalized_name
        });
        let record_skill = record
            .map(|record| record.skill.clone())
            .unwrap_or_else(|| display.to_string());
        if let Some((reason, options)) = crate::local_edits::deleted_skill_guard(
            &local_edit.state,
            &record_skill,
            &item.install.target,
            record.is_some(),
        ) {
            item.install.reason = Some(reason);
            local_edit.options = options;
        }
    }
    merge_same_place(&mut items);
    finish_preview(display, &normalized, items)
}

fn recommended_text(item: &InstallItem) -> String {
    item.revision.clone().unwrap_or_default()
}

struct Placement {
    staging: PathBuf,
    method: String,
    link_target: Option<String>,
}

fn validate_linked_placement(staging: &Path, source: &Path, revision: &str) -> AppResult<()> {
    let actual = fs::canonicalize(staging)?;
    let expected = fs::canonicalize(source)?;
    if actual != expected {
        return Err(AppError::Message(format!(
            "链接目标校验不一致：预期 {}，实际 {}",
            expected.display(),
            actual.display()
        )));
    }
    let fingerprint = revision_fingerprint(source)?;
    if fingerprint != revision {
        return Err(AppError::Message(format!(
            "链接源指纹校验不一致：预期 {revision}，实际 {fingerprint}"
        )));
    }
    Ok(())
}

fn cleanup_staging(path: &Path) {
    let _ = crate::hash::remove_dir_or_symlink(path);
}

fn stage_placement(
    loc: &LegacyLocations,
    skills_path: &Path,
    revision: &str,
) -> AppResult<Placement> {
    fs::create_dir_all(skills_path)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging = skills_path.join(format!(".skills-manager-install-{}", &id[..8]));
    let source = revision_content_dir(loc, revision);
    let result = (|| -> AppResult<Placement> {
        if contained_in_isolation(&source) {
            let attempts: [(&str, &str, fn(&Path, &Path) -> std::io::Result<()>); 2] = [
                ("link", "distribution:link", crate::hash::create_dir_symlink),
                (
                    "junction",
                    "distribution:junction",
                    crate::hash::create_dir_junction,
                ),
            ];
            for (method, fail_point, create) in attempts {
                if crate::library::fail_point(fail_point).is_err() {
                    continue;
                }
                if create(&source, &staging).is_err() {
                    continue;
                }
                if validate_linked_placement(&staging, &source, revision).is_ok() {
                    return Ok(Placement {
                        staging: staging.clone(),
                        method: method.to_string(),
                        link_target: Some(source.to_string_lossy().to_string()),
                    });
                }
                cleanup_staging(&staging);
            }
        }
        crate::library::copy_content_tree(&source, &staging)?;
        let fingerprint = revision_fingerprint(&staging)?;
        if fingerprint != revision {
            return Err(AppError::Message(format!(
                "副本指纹校验不一致：预期 {revision}，实际 {fingerprint}"
            )));
        }
        Ok(Placement {
            staging: staging.clone(),
            method: "copy".to_string(),
            link_target: None,
        })
    })();
    if result.is_err() {
        cleanup_staging(&staging);
    }
    result
}

fn install_placed(
    loc: &LegacyLocations,
    item: &DistributionItem,
    revision: &str,
) -> AppResult<(Placement, Option<String>)> {
    let skills_path = PathBuf::from(item.install.skills_path.as_deref().unwrap_or_default());
    let target = PathBuf::from(item.install.path.as_deref().unwrap_or_default());
    let placement = stage_placement(loc, &skills_path, revision)?;
    if fs::symlink_metadata(&target).is_ok() {
        cleanup_staging(&placement.staging);
        return Ok((
            placement,
            Some("目标目录已存在且不是本程序从资源库安装的，已保留并跳过".to_string()),
        ));
    }
    if let Err(error) = fs::rename(&placement.staging, &target) {
        cleanup_staging(&placement.staging);
        return Err(error.into());
    }
    Ok((placement, None))
}

fn update_placed(
    loc: &LegacyLocations,
    item: &DistributionItem,
    revision: &str,
) -> AppResult<(Placement, PathBuf)> {
    let skills_path = PathBuf::from(item.install.skills_path.as_deref().unwrap_or_default());
    let target = PathBuf::from(item.install.path.as_deref().unwrap_or_default());
    let placement = stage_placement(loc, &skills_path, revision)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let old = skills_path.join(format!(".skills-manager-old-{}", &id[..8]));
    fs::rename(&target, &old).map_err(|error| {
        cleanup_staging(&placement.staging);
        AppError::from(error)
    })?;
    if let Err(error) = crate::library::fail_point("distribution:update-swap") {
        let _ = fs::rename(&old, &target);
        cleanup_staging(&placement.staging);
        return Err(error);
    }
    if let Err(error) = fs::rename(&placement.staging, &target) {
        let _ = fs::rename(&old, &target);
        cleanup_staging(&placement.staging);
        return Err(error.into());
    }
    Ok((placement, old))
}

fn remove_copy(item: &DistributionItem) -> AppResult<PathBuf> {
    let target = PathBuf::from(item.install.path.as_deref().unwrap_or_default());
    let parent = target
        .parent()
        .ok_or_else(|| AppError::Message("移除目标没有父目录".to_string()))?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let trash = parent.join(format!(".skills-manager-remove-{}", &id[..8]));
    fs::rename(&target, &trash)?;
    Ok(trash)
}

enum AppliedChange {
    /// 接管登记：没有动文件，只在登记表里标记过。
    Registered {
        agent_id: String,
        path: String,
    },
    Installed {
        target: PathBuf,
    },
    Replaced {
        target: PathBuf,
        old: PathBuf,
    },
    Removed {
        target: PathBuf,
        trash: PathBuf,
    },
}

struct ItemExecution {
    record: Option<InstallRecord>,
    remove_record: bool,
    applied: Option<AppliedChange>,
    clear_kept: bool,
}

struct CompletedChange {
    index: usize,
    applied: Option<AppliedChange>,
    clear_kept: bool,
}

fn execute_item(
    loc: &LegacyLocations,
    skill: &str,
    item: &mut DistributionItem,
) -> Option<ItemExecution> {
    let target_path = PathBuf::from(item.install.path.as_deref().unwrap_or_default());
    if observed_state(&target_path, &Check::Fresh) != item.observed {
        item.install.status = "skipped".to_string();
        item.install.reason = Some("目标目录在确认时发生变化，未执行，请重新预览".to_string());
        item.result = Some("skipped".to_string());
        return None;
    }
    let revision = item.install.revision.clone();
    let mut placement = None;
    let mut metadata_record = None;
    let mut applied = None;
    let outcome = match item.action.as_str() {
        "install" => {
            let revision = revision.clone().unwrap_or_default();
            match install_placed(loc, item, &revision) {
                Ok((placed, None)) => {
                    placement = Some(placed);
                    applied = Some(AppliedChange::Installed {
                        target: target_path.clone(),
                    });
                    Ok("installed")
                }
                Ok((_placed, Some(reason))) => {
                    item.install.status = "skipped".to_string();
                    item.install.reason = Some(reason);
                    item.result = Some("skipped".to_string());
                    return None;
                }
                Err(error) => Err(error),
            }
        }
        "update" => {
            let revision = revision.clone().unwrap_or_default();
            match update_placed(loc, item, &revision) {
                Ok((placed, old)) => {
                    placement = Some(placed);
                    applied = Some(AppliedChange::Replaced {
                        target: target_path.clone(),
                        old,
                    });
                    Ok("updated")
                }
                Err(error) => Err(error),
            }
        }
        "pin" | "rollback" => {
            let done_status = if item.action == "pin" {
                "pinned"
            } else {
                "rolledBack"
            };
            if item.from_revision.as_deref() == item.install.revision.as_deref() {
                let agent_id = item.install.agent_id.clone().unwrap_or_default();
                match read_store(loc).and_then(|store| {
                    store
                        .installs
                        .into_iter()
                        .find(|record| record.skill == skill && record.agent_id == agent_id)
                        .ok_or_else(|| {
                            AppError::Message(format!(
                                "安装记录不存在，无法固定：{skill} / {agent_id}"
                            ))
                        })
                }) {
                    Ok(mut record) => {
                        record.mode = "pinned".to_string();
                        metadata_record = Some(record);
                        Ok(done_status)
                    }
                    Err(error) => Err(error),
                }
            } else {
                let revision = revision.clone().unwrap_or_default();
                match update_placed(loc, item, &revision) {
                    Ok((placed, old)) => {
                        placement = Some(placed);
                        applied = Some(AppliedChange::Replaced {
                            target: target_path.clone(),
                            old,
                        });
                        Ok(done_status)
                    }
                    Err(error) => Err(error),
                }
            }
        }
        "unpin" => {
            let agent_id = item.install.agent_id.clone().unwrap_or_default();
            match read_store(loc).and_then(|store| {
                store
                    .installs
                    .into_iter()
                    .find(|record| record.skill == skill && record.agent_id == agent_id)
                    .ok_or_else(|| {
                        AppError::Message(format!(
                            "安装记录不存在，无法取消固定：{skill} / {agent_id}"
                        ))
                    })
            }) {
                Ok(mut record) => {
                    record.mode = "follow".to_string();
                    metadata_record = Some(record);
                    Ok("unpinned")
                }
                Err(error) => Err(error),
            }
        }
        "keepLocal" => {
            let agent_id = item.install.agent_id.clone().unwrap_or_default();
            let path = item.install.path.clone().unwrap_or_default();
            crate::local_edits::mark_kept(
                loc,
                skill,
                &item.install.target,
                &agent_id,
                &path,
                item.from_revision.clone(),
            )
            .map(|()| "kept")
        }
        "replace" => {
            let agent_id = item.install.agent_id.clone().unwrap_or_default();
            let path = item.install.path.clone().unwrap_or_default();
            match crate::local_edits::backup_install_content(
                loc,
                skill,
                &item.install.target,
                &agent_id,
                &path,
                item.from_revision.clone(),
            ) {
                Ok(backup) => {
                    item.backup = Some(DistributionBackup {
                        id: backup.id,
                        path: backup.path,
                    });
                    let revision = revision.clone().unwrap_or_default();
                    match update_placed(loc, item, &revision) {
                        Ok((placed, old)) => {
                            placement = Some(placed);
                            applied = Some(AppliedChange::Replaced {
                                target: target_path.clone(),
                                old,
                            });
                            Ok("replaced")
                        }
                        Err(error) => Err(error),
                    }
                }
                Err(error) => Err(error),
            }
        }
        "remove" => match remove_copy(item) {
            Ok(trash) => {
                applied = Some(AppliedChange::Removed {
                    target: target_path.clone(),
                    trash,
                });
                Ok("removed")
            }
            Err(error) => Err(error),
        },
        "register" => {
            let agent_id = item.install.agent_id.clone().unwrap_or_default();
            let path = item.install.path.clone().unwrap_or_default();
            crate::library::fail_point(&format!("takeover-register:{skill}"))
                .and_then(|()| {
                    crate::harness_takeover::confirm_registration(loc, &agent_id, &path)
                })
                .map(|_record| {
                    applied = Some(AppliedChange::Registered { agent_id, path });
                    "registered"
                })
        }
        action => Err(AppError::Message(format!("未知分发动作：{action}"))),
    };
    match outcome {
        Ok(status) => {
            item.install.status = status.to_string();
            item.install.reason = None;
            item.result = Some("succeeded".to_string());
            if item.action == "remove" {
                return Some(ItemExecution {
                    record: None,
                    remove_record: true,
                    applied,
                    clear_kept: false,
                });
            }
            if item.action == "keepLocal" {
                return Some(ItemExecution {
                    record: None,
                    remove_record: false,
                    applied,
                    clear_kept: false,
                });
            }
            if let Some(record) = metadata_record {
                item.install.mode = Some(record.mode.clone());
                return Some(ItemExecution {
                    record: Some(record),
                    remove_record: false,
                    applied,
                    clear_kept: false,
                });
            }
            let method = placement
                .as_ref()
                .map(|placement| placement.method.clone())
                .unwrap_or_else(|| "copy".to_string());
            let link_target = placement
                .as_ref()
                .and_then(|placement| placement.link_target.clone());
            if matches!(
                item.action.as_str(),
                "install" | "update" | "pin" | "rollback" | "replace"
            ) {
                item.method = Some(method.clone());
            }
            let revision = item.install.revision.clone().unwrap_or_default();
            // 共享目录里的一份不属于哪一个工具；只记下是为谁装的。
            let requested = item.install.target.clone();
            let shared = crate::models::AgentType::Shared.as_str();
            let (target, target_name, requested_by) = if item.install.shared_root {
                let requested_by = if requested == shared || item.action == "register" {
                    Vec::new()
                } else {
                    vec![requested]
                };
                (shared.to_string(), target_display_name(shared), requested_by)
            } else {
                (requested, item.install.target_name.clone(), Vec::new())
            };
            Some(ItemExecution {
                record: Some(InstallRecord {
                    skill: skill.to_string(),
                    target,
                    target_name,
                    requested_by,
                    agent_id: item.install.agent_id.clone().unwrap_or_default(),
                    variant: item.install.variant.clone().unwrap_or_default(),
                    selection: item.install.selection.clone().unwrap_or_default(),
                    mode: item
                        .install
                        .mode
                        .clone()
                        .unwrap_or_else(|| "follow".to_string()),
                    version: item.install.version.clone().unwrap_or_default(),
                    fingerprint: revision.clone(),
                    revision,
                    method,
                    link_target,
                    path: item.install.path.clone().unwrap_or_default(),
                    installed_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
                }),
                remove_record: false,
                applied,
                clear_kept: item.action == "replace",
            })
        }
        Err(error) => {
            item.install.status = "failed".to_string();
            item.install.reason = Some(match item.action.as_str() {
                "update" => format!("更新失败：{error}"),
                "pin" => format!("固定失败：{error}"),
                "rollback" => format!("回退失败：{error}"),
                "unpin" => format!("取消固定失败：{error}"),
                "remove" => format!("移除失败：{error}"),
                "register" => format!("登记失败：{error}"),
                "replace" => match item.backup.as_ref() {
                    Some(backup) => format!(
                        "替换失败：{error}；替换前的本机内容备份保留在 {}（备份 {}）",
                        backup.path, backup.id
                    ),
                    None => format!("替换失败：{error}"),
                },
                "keepLocal" => format!("保留本机内容失败：{error}"),
                _ => format!("安装失败：{error}"),
            });
            item.result = Some("failed".to_string());
            None
        }
    }
}

fn cleanup_path(change: &AppliedChange) -> Option<&Path> {
    match change {
        AppliedChange::Installed { .. } | AppliedChange::Registered { .. } => None,
        AppliedChange::Replaced { old, .. } => Some(old),
        AppliedChange::Removed { trash, .. } => Some(trash),
    }
}

fn cleanup_completed(entries: &mut [(String, DistributionItem)], completed: &[CompletedChange]) {
    for change in completed {
        let Some(path) = change.applied.as_ref().and_then(cleanup_path) else {
            continue;
        };
        if let Err(error) = crate::hash::remove_dir_or_symlink(path) {
            entries[change.index].1.install.reason = Some(format!(
                "已完成，但未能清理临时目录 {}：{error}",
                path.display()
            ));
        }
    }
}

fn rollback_applied(
    loc: &LegacyLocations,
    change: &AppliedChange,
) -> Result<(), (String, PathBuf)> {
    match change {
        AppliedChange::Registered { agent_id, path } => {
            crate::harness_takeover::undo_registration(loc, agent_id, path)
                .map_err(|error| (error.to_string(), PathBuf::from(path)))
        }
        AppliedChange::Installed { target } => crate::hash::remove_dir_or_symlink(target)
            .map_err(|error| (error.to_string(), target.clone())),
        AppliedChange::Replaced { target, old } => {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let parent = target.parent().unwrap_or_else(|| Path::new(""));
            let undo = parent.join(format!(".skills-manager-undo-{}", &id[..8]));
            if let Err(error) = fs::rename(target, &undo) {
                return Err((error.to_string(), target.clone()));
            }
            if let Err(error) = fs::rename(old, target) {
                let _ = fs::rename(&undo, target);
                return Err((error.to_string(), old.clone()));
            }
            crate::hash::remove_dir_or_symlink(&undo)
                .map_err(|error| (error.to_string(), undo.clone()))
        }
        AppliedChange::Removed { target, trash } => {
            fs::rename(trash, target).map_err(|error| (error.to_string(), trash.clone()))
        }
    }
}

fn rollback_completed(
    loc: &LegacyLocations,
    entries: &mut [(String, DistributionItem)],
    completed: &[CompletedChange],
    write_error: &AppError,
) {
    let write_error = write_error.to_string();
    for change in completed.iter().rev() {
        let item = &mut entries[change.index].1;
        let reason = match change
            .applied
            .as_ref()
            .map(|applied| rollback_applied(loc, applied))
        {
            None | Some(Ok(())) => {
                format!("安装记录写入失败，已恢复到操作前的内容：{write_error}")
            }
            Some(Err((error, residual))) => format!(
                "安装记录写入失败，恢复失败：{error}，残留 {}",
                residual.display()
            ),
        };
        let reason = match item.backup.as_ref() {
            Some(backup) => format!(
                "{reason}；替换前的本机内容备份保留在 {}（备份 {}）",
                backup.path, backup.id
            ),
            None => reason,
        };
        item.install.status = "failed".to_string();
        item.install.reason = Some(reason);
        item.result = Some("failed".to_string());
    }
}

/// 执行勾选项并更新安装记录；统一分发与固定/更新操作共用。
pub(crate) fn execute_selected(
    loc: &LegacyLocations,
    entries: &mut [(String, DistributionItem)],
    selected: &BTreeSet<String>,
) -> AppResult<DistributionSummary> {
    let mut store = read_store(loc)?;
    let mut changed = false;
    let mut completed = Vec::new();
    for (index, (skill, item)) in entries.iter_mut().enumerate() {
        if !item.selectable {
            item.result = Some("skipped".to_string());
            continue;
        }
        if !selected.contains(&item.id) {
            item.install.status = "skipped".to_string();
            item.install.reason = Some("未勾选，未执行".to_string());
            item.result = Some("skipped".to_string());
            continue;
        }
        let agent_id = item.install.agent_id.clone().unwrap_or_default();
        if let Some(execution) = execute_item(loc, skill, item) {
            let ItemExecution {
                record,
                remove_record,
                applied,
                clear_kept,
            } = execution;
            let record_changed = record.is_some() || remove_record;
            if let Some(mut record) = record {
                if let Some(existing) = store.installs.iter().find(|existing| {
                    existing.skill == record.skill && existing.agent_id == record.agent_id
                }) {
                    // 换内容不改变这份安装算在谁名下、是为谁装的。
                    record.target = existing.target.clone();
                    record.target_name = existing.target_name.clone();
                    record.requested_by = existing.requested_by.clone();
                }
                store.installs.retain(|existing| {
                    !(existing.skill == record.skill && existing.agent_id == record.agent_id)
                });
                store.installs.push(record);
                changed = true;
            }
            if remove_record {
                store.installs.retain(|existing| {
                    !(existing.skill == *skill && existing.agent_id == agent_id)
                });
                changed = true;
            }
            if record_changed {
                completed.push(CompletedChange {
                    index,
                    applied,
                    clear_kept,
                });
            }
        }
    }
    if changed {
        store
            .installs
            .sort_by(|a, b| (&a.skill, &a.agent_id).cmp(&(&b.skill, &b.agent_id)));
        match write_store(loc, &store) {
            Ok(()) => {
                cleanup_completed(entries, &completed);
                for change in &completed {
                    if matches!(change.applied, Some(AppliedChange::Removed { .. })) {
                        let install = &entries[change.index].1.install;
                        let _ = crate::harness_takeover::forget_registration(
                            loc,
                            install.agent_id.as_deref().unwrap_or_default(),
                            install.path.as_deref().unwrap_or_default(),
                        );
                    }
                    if change.clear_kept {
                        let (skill, item) = &entries[change.index];
                        let _ = crate::local_edits::clear_kept(
                            loc,
                            skill,
                            item.install.agent_id.as_deref().unwrap_or_default(),
                        );
                    }
                }
            }
            Err(error) => rollback_completed(loc, entries, &completed, &error),
        }
    }
    let succeeded = entries
        .iter()
        .filter(|(_, item)| item.result.as_deref() == Some("succeeded"))
        .count();
    let skipped = entries
        .iter()
        .filter(|(_, item)| item.result.as_deref() == Some("skipped"))
        .count();
    let failed = entries
        .iter()
        .filter(|(_, item)| item.result.as_deref() == Some("failed"))
        .count();
    Ok(DistributionSummary {
        succeeded,
        skipped,
        failed,
    })
}

/// 校验 select/deselect 并计算最终勾选集；统一分发与版本操作共用。
pub(crate) fn resolve_selection(
    items: &[DistributionItem],
    select: &[String],
    deselect: &[String],
) -> AppResult<BTreeSet<String>> {
    let ids: BTreeSet<String> = items.iter().map(|item| item.id.clone()).collect();
    for id in select.iter().chain(deselect.iter()) {
        if !ids.contains(id) {
            return Err(AppError::Message(format!("分发项不存在：{id}")));
        }
    }
    for id in select {
        let item = items
            .iter()
            .find(|item| &item.id == id)
            .expect("已校验存在");
        if !item.selectable {
            return Err(AppError::Message(format!("分发项不可执行，不能选择：{id}")));
        }
    }
    for id in deselect {
        let item = items
            .iter()
            .find(|item| &item.id == id)
            .expect("已校验存在");
        if !item.selectable {
            return Err(AppError::Message(format!(
                "分发项不可执行，不能取消选择：{id}"
            )));
        }
    }
    Ok(items
        .iter()
        .filter(|item| item.default_selected)
        .map(|item| item.id.clone())
        .chain(select.iter().cloned())
        .collect::<BTreeSet<_>>()
        .difference(&deselect.iter().cloned().collect())
        .cloned()
        .collect())
}

pub(crate) fn check_preview_id(expected: Option<&String>, actual: &str) -> AppResult<()> {
    let expected = expected.ok_or_else(|| AppError::Message("缺少 --preview-id".to_string()))?;
    if expected != actual {
        return Err(AppError::Message(format!(
            "预览生成后目标目录或资源库发生了变化，预览编号已失效，需要重新确认；新的预览编号：{actual}"
        )));
    }
    Ok(())
}

/// 执行前的全部校验：预览编号、勾选项与目录冲突；返回要执行的项。
pub(crate) fn check_confirmation(
    preview: &DistributionPreview,
    req: &DistributionRequest,
) -> AppResult<BTreeSet<String>> {
    check_preview_id(req.preview_id.as_ref(), &preview.preview_id)?;
    let selected = resolve_selection(&preview.items, &req.select, &req.deselect)?;
    for conflict in &preview.conflicts {
        let chosen: Vec<&String> = conflict
            .items
            .iter()
            .filter(|id| selected.contains(*id))
            .collect();
        if chosen.len() != 1 {
            return Err(AppError::Message(format!(
                "目录 {} 有多个来源，必须选择其一才能继续：{}",
                conflict.path,
                conflict
                    .items
                    .iter()
                    .map(|id| format!("--select {id}"))
                    .collect::<Vec<_>>()
                    .join(" 或 ")
            )));
        }
    }
    Ok(selected)
}

/// 用同一组参数重新生成预览，编号一致后只执行勾选项。
pub fn confirm_distribution(
    loc: &LegacyLocations,
    req: &DistributionRequest,
) -> AppResult<DistributionPreview> {
    let mut preview = distribution_preview(loc, req, &Check::Fresh)?;
    let selected = check_confirmation(&preview, req)?;

    preview.executed = true;
    let skill = preview.skill.clone();
    let mut entries: Vec<(String, DistributionItem)> = std::mem::take(&mut preview.items)
        .into_iter()
        .map(|item| (skill.clone(), item))
        .collect();
    let summary = execute_selected(loc, &mut entries, &selected)?;
    preview.items = entries.into_iter().map(|(_, item)| item).collect();
    preview.summary = Some(summary);
    Ok(preview)
}
