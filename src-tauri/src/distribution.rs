//! 工单 17：统一分发预览与按预览编号确认执行。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, revision_fingerprint, LegacyLocations},
    library::RevisionIndex,
    library_install::{
        contained_in_isolation, local_harnesses, plan_item, read_store, record_matches_disk,
        revision_content_dir, target_display_name, unsupported_harness, write_store, InstallItem,
        InstallRecord,
    },
    library_revisions::read_index,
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

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

pub(crate) fn observed_state(path: &Path) -> String {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return "absent".to_string();
    };
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path)
            .map(|target| target.to_string_lossy().to_string())
            .unwrap_or_default();
        format!("link:{target}")
    } else if meta.is_dir() {
        match revision_fingerprint(path) {
            Ok(fingerprint) => format!("dir:{fingerprint}"),
            Err(error) => format!("dir:error:{error}"),
        }
    } else {
        "file".to_string()
    }
}

fn empty_install_item(target: &str) -> InstallItem {
    InstallItem {
        target: target.to_string(),
        target_name: target_display_name(target),
        agent_id: None,
        skills_path: None,
        path: None,
        status: "skipped".to_string(),
        variant: None,
        selection: None,
        mode: None,
        version: None,
        revision: None,
        candidates: Vec::new(),
        reason: None,
        hints: Vec::new(),
        outside_links: Vec::new(),
    }
}

fn remove_item(
    skill_name: &str,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
) -> InstallItem {
    let target_name = target_display_name(target);
    let mut item = empty_install_item(target);
    let matching: Vec<_> = harnesses
        .iter()
        .filter(|harness| harness.target == target)
        .collect();
    if matching.is_empty() {
        item.reason = Some(format!("本机未配置 {target_name}"));
        return item;
    }
    if matching.len() > 1 {
        let ids = matching
            .iter()
            .map(|harness| harness.agent_id.as_str())
            .collect::<Vec<_>>()
            .join("、");
        item.reason = Some(format!(
            "本机有多个 {target_name}，请保留一个或稍后再试：{ids}"
        ));
        return item;
    }
    let harness = matching[0];
    item.target_name = harness.target_name.clone();
    item.agent_id = Some(harness.agent_id.clone());
    item.skills_path = Some(harness.skills_path.clone());
    if unsupported_harness(&harness.agent_type) {
        item.reason = Some("该 Harness 需要专用安装方式，暂不支持".to_string());
        return item;
    }
    let Some(record) = store
        .installs
        .iter()
        .find(|record| record.skill == skill_name && record.agent_id == harness.agent_id)
    else {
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
    if !record_matches_disk(record) {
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
            .map(|path| observed_state(Path::new(path)))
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
        install,
        result: None,
    })
}

/// 接管待确认副本作为登记项进入分发预览；内容变化或副本缺失的阻断，勾选确认后才登记。
fn takeover_registration_items(
    loc: &LegacyLocations,
    skill_name: &str,
    harnesses: &[crate::library_install::LocalHarness],
) -> AppResult<Vec<DistributionItem>> {
    let mut items = Vec::new();
    for record in crate::harness_takeover::list_takeovers(loc)?
        .into_iter()
        .filter(|record| record.status == "pending" && record.skill == skill_name)
    {
        let harness = harnesses
            .iter()
            .find(|harness| harness.agent_id == record.harness);
        let (target, target_name, agent_id, skills_path) = match harness {
            Some(harness) => (
                harness.target.clone(),
                harness.target_name.clone(),
                harness.agent_id.clone(),
                Some(harness.skills_path.clone()),
            ),
            None => (
                record.harness_type.clone(),
                record.harness_name.clone(),
                record.harness.clone(),
                None,
            ),
        };
        let mut item = InstallItem {
            target: target.clone(),
            target_name: target_name.clone(),
            agent_id: Some(agent_id),
            skills_path,
            path: Some(record.path.clone()),
            status: "skipped".to_string(),
            variant: Some(record.variant.clone()),
            selection: None,
            mode: None,
            version: Some(record.version.clone()),
            revision: Some(record.revision.clone()),
            candidates: Vec::new(),
            reason: None,
            hints: Vec::new(),
            outside_links: Vec::new(),
        };
        if harness.is_none() {
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "本机未找到 Harness {}（{}），不能登记",
                record.harness_name, record.harness
            ));
        } else if fs::symlink_metadata(Path::new(&record.path)).is_err() {
            item.status = "blocked".to_string();
            item.reason = Some(format!("副本 {} 已不存在，不能登记", record.path));
        } else if !contained_in_isolation(Path::new(&record.path)) {
            item.reason = Some("目标目录不在隔离根目录内，已跳过".to_string());
        } else {
            match revision_fingerprint(Path::new(&record.path)) {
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
        let mut wrapped = wrap_item(loc, skill_name, item, "register", cause, None)?;
        let dir_name = Path::new(&record.path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| record.path.clone());
        wrapped.id = format!("{skill_name}@{target}#{dir_name}");
        items.push(wrapped);
    }
    Ok(items)
}

struct NormalizedRequest {
    targets: Vec<String>,
    removes: Vec<String>,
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
    if targets.is_empty() && removes.is_empty() {
        return Err(AppError::Message(
            "用法: skills-manager library-distribute <Skill> (--target <目标>... | --remove <目标>...) [--variant <目标>=<变体>]... [--preview-id <编号> [--select <项>]... [--deselect <项>]...] [--json]".to_string(),
        ));
    }

    let mut choices = BTreeMap::new();
    for (target, variant) in &req.choices {
        let canonical = canonical_target(loc, target)?;
        if !targets.contains(&canonical) {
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
        if item.selectable && matches!(item.action.as_str(), "install" | "update") {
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
                format!(
                    "{} / {} / {}",
                    item.install.target_name,
                    item.install.variant.as_deref().unwrap_or(""),
                    item.install.revision.as_deref().unwrap_or("")
                )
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
    for target in normalized.targets.iter().chain(normalized.removes.iter()) {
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

/// 生成一个目标上的安装/保持/更新项；分发预览与批量更新共用同一判定。
pub(crate) fn target_item(
    loc: &LegacyLocations,
    skill: &crate::library::LibrarySkill,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
    choices: &BTreeMap<String, String>,
) -> AppResult<DistributionItem> {
    let install = plan_item(loc, skill, harnesses, store, target, choices);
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
    wrap_item(loc, &skill.name, install, action, cause, from_revision)
}

/// 只读生成统一分发预览；不写 Harness、资源库或安装记录。
pub fn preview_distribution(
    loc: &LegacyLocations,
    req: &DistributionRequest,
) -> AppResult<DistributionPreview> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let Some(skill) = index
        .skills
        .iter()
        .find(|skill| skill.name == req.skill)
    else {
        if let Some(display) = crate::library_deletions::deleted_skill_display(loc, &index, &req.skill)
        {
            return preview_deleted_distribution(loc, req, &display);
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
        )?);
    }
    for target in &normalized.removes {
        let install = remove_item(&req.skill, &harnesses, &store, target);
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
        )?);
    }
    items.extend(takeover_registration_items(loc, &req.skill, &harnesses)?);
    finish_preview(&req.skill, &normalized, items)
}

/// 已删除 Skill 的分发预览：只对安装记录覆盖的目标生成移除项；不带目标时覆盖全部已安装目标。
fn preview_deleted_distribution(
    loc: &LegacyLocations,
    req: &DistributionRequest,
    display: &str,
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
        let mut installed = BTreeSet::new();
        for record in &store.installs {
            if crate::util::normalize_title(&record.skill) == normalized_name {
                installed.insert(record.target.clone());
            }
        }
        removes = installed.into_iter().collect();
    }
    let normalized = NormalizedRequest {
        targets: Vec::new(),
        removes,
        choices: BTreeMap::new(),
    };
    let mut items = Vec::new();
    for target in &normalized.removes {
        let record = store.installs.iter().find(|record| {
            record.target == *target && crate::util::normalize_title(&record.skill) == normalized_name
        });
        let record_skill = record
            .map(|record| record.skill.clone())
            .unwrap_or_else(|| display.to_string());
        let install = remove_item(&record_skill, &harnesses, &store, target);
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
        )?);
    }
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
    Installed { target: PathBuf },
    Replaced { target: PathBuf, old: PathBuf },
    Removed { target: PathBuf, trash: PathBuf },
}

struct ItemExecution {
    record: Option<InstallRecord>,
    remove_record: bool,
    applied: Option<AppliedChange>,
}

struct CompletedChange {
    index: usize,
    applied: Option<AppliedChange>,
}

fn execute_item(
    loc: &LegacyLocations,
    skill: &str,
    item: &mut DistributionItem,
) -> Option<ItemExecution> {
    let target_path = PathBuf::from(item.install.path.as_deref().unwrap_or_default());
    if observed_state(&target_path) != item.observed {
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
            crate::harness_takeover::confirm_registration(loc, &agent_id, &path)
                .map(|_record| "registered")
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
                });
            }
            if item.action == "register" {
                return Some(ItemExecution {
                    record: None,
                    remove_record: false,
                    applied,
                });
            }
            if let Some(record) = metadata_record {
                item.install.mode = Some(record.mode.clone());
                return Some(ItemExecution {
                    record: Some(record),
                    remove_record: false,
                    applied,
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
                "install" | "update" | "pin" | "rollback"
            ) {
                item.method = Some(method.clone());
            }
            let revision = item.install.revision.clone().unwrap_or_default();
            Some(ItemExecution {
                record: Some(InstallRecord {
                    skill: skill.to_string(),
                    target: item.install.target.clone(),
                    target_name: item.install.target_name.clone(),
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
                _ => format!("安装失败：{error}"),
            });
            item.result = Some("failed".to_string());
            None
        }
    }
}

fn cleanup_path(change: &AppliedChange) -> Option<&Path> {
    match change {
        AppliedChange::Installed { .. } => None,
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

fn rollback_applied(change: &AppliedChange) -> Result<(), (String, PathBuf)> {
    match change {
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
    entries: &mut [(String, DistributionItem)],
    completed: &[CompletedChange],
    write_error: &AppError,
) {
    let write_error = write_error.to_string();
    for change in completed.iter().rev() {
        let item = &mut entries[change.index].1;
        let reason = match change.applied.as_ref().map(rollback_applied) {
            None | Some(Ok(())) => {
                format!("安装记录写入失败，已恢复到操作前的内容：{write_error}")
            }
            Some(Err((error, residual))) => format!(
                "安装记录写入失败，恢复失败：{error}，残留 {}",
                residual.display()
            ),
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
            } = execution;
            let record_changed = record.is_some() || remove_record;
            if let Some(record) = record {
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
                completed.push(CompletedChange { index, applied });
            }
        }
    }
    if changed {
        store
            .installs
            .sort_by(|a, b| (&a.skill, &a.agent_id).cmp(&(&b.skill, &b.agent_id)));
        match write_store(loc, &store) {
            Ok(()) => cleanup_completed(entries, &completed),
            Err(error) => rollback_completed(entries, &completed, &error),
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

/// 用同一组参数重新生成预览，编号一致后只执行勾选项。
pub fn confirm_distribution(
    loc: &LegacyLocations,
    req: &DistributionRequest,
) -> AppResult<DistributionPreview> {
    let mut preview = preview_distribution(loc, req)?;
    let expected = req
        .preview_id
        .as_ref()
        .ok_or_else(|| AppError::Message("缺少 --preview-id".to_string()))?;
    if expected != &preview.preview_id {
        return Err(AppError::Message(format!(
            "预览生成后目标目录或资源库发生了变化，预览编号已失效，需要重新确认；新的预览编号：{}",
            preview.preview_id
        )));
    }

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
