//! 工单 18：本机安装的固定与批量更新预览/确认。

use crate::{
    distribution::{
        execute_selected, observed_state, resolve_selection, target_item, wrap_item,
        DistributionGroup, DistributionItem, DistributionSummary,
    },
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, LegacyLocations},
    library_install::{
        block_outside_links, contained_in_isolation, local_harnesses, read_store,
        record_matches_disk, target_display_name, unsupported_harness, InstallItem, InstallRecord,
    },
    library_recommend::{compare_versions, effective_recommendation},
    library_revisions::{read_index, revision_distributable_to},
    variant_verification::canonical_target,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionOperation {
    Update,
    Pin,
    Unpin,
    Rollback,
}

pub struct VersionRequest {
    pub operation: VersionOperation,
    pub skills: Vec<String>,
    pub targets: Vec<String>,
    pub version: Option<String>,
    pub revision: Option<String>,
    pub preview_id: Option<String>,
    pub select: Vec<String>,
    pub deselect: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionPreview {
    pub operation: VersionOperation,
    pub executed: bool,
    pub preview_id: String,
    pub skills: Vec<String>,
    pub groups: Vec<DistributionGroup>,
    pub items: Vec<DistributionItem>,
    #[serde(skip)]
    pub item_skills: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<DistributionSummary>,
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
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

fn unique(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn normalized_targets(loc: &LegacyLocations, targets: &[String]) -> AppResult<Vec<String>> {
    let mut out = Vec::new();
    for target in targets {
        out.push(canonical_target(loc, target)?);
    }
    Ok(unique(out))
}

fn validate_request(req: &VersionRequest) -> AppResult<()> {
    if req.version.is_some() && req.revision.is_some() {
        return Err(AppError::Message(
            "--version 与 --revision 只能指定一个".to_string(),
        ));
    }
    match req.operation {
        VersionOperation::Update => {
            if req.version.is_some() || req.revision.is_some() {
                return Err(AppError::Message(
                    "library-update 不支持 --version/--revision".to_string(),
                ));
            }
        }
        VersionOperation::Pin | VersionOperation::Rollback => {
            if req.skills.len() != 1 || req.targets.is_empty() {
                let command = if req.operation == VersionOperation::Pin {
                    "library-pin"
                } else {
                    "library-rollback"
                };
                return Err(AppError::Message(format!(
                    "用法: skills-manager {command} <Skill> --target <目标>... [--version <版本> | --revision <修订>] [--preview-id <编号>] [--json]"
                )));
            }
            if req.operation == VersionOperation::Rollback
                && req.version.is_none()
                && req.revision.is_none()
            {
                return Err(AppError::Message(
                    "library-rollback 必须指定 --version <版本> 或 --revision <修订>".to_string(),
                ));
            }
        }
        VersionOperation::Unpin => {
            if req.version.is_some() || req.revision.is_some() {
                return Err(AppError::Message(
                    "library-unpin 不支持 --version/--revision".to_string(),
                ));
            }
            if req.skills.len() != 1 || req.targets.is_empty() {
                return Err(AppError::Message(
                    "用法: skills-manager library-unpin <Skill> --target <目标>... [--preview-id <编号>] [--json]"
                        .to_string(),
                ));
            }
        }
    }
    Ok(())
}

struct VersionedItem {
    install: InstallItem,
    from_version: Option<String>,
    from_revision: Option<String>,
}

fn record_item_base(
    loc: &LegacyLocations,
    skill_name: &str,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
    verb: &str,
) -> (InstallItem, Option<InstallRecord>) {
    let target_name = target_display_name(target);
    let mut item = empty_install_item(target);
    let matching: Vec<_> = harnesses
        .iter()
        .filter(|harness| harness.target == target)
        .collect();
    if matching.is_empty() {
        item.reason = Some(crate::library_install::unconfigured_reason(loc, target));
        return (item, None);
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
        return (item, None);
    }
    let harness = matching[0];
    item.target_name = harness.target_name.clone();
    item.agent_id = Some(harness.agent_id.clone());
    item.skills_path = Some(harness.skills_path.clone());
    if unsupported_harness(&harness.agent_type) {
        item.reason = Some("该 Harness 需要专用安装方式，暂不支持".to_string());
        return (item, None);
    }
    let Some(record) = store
        .installs
        .iter()
        .find(|record| record.skill == skill_name && record.agent_id == harness.agent_id)
        .cloned()
    else {
        item.reason = Some(format!(
            "本程序没有在 {} 安装过 {skill_name}，无法{verb}",
            item.target_name
        ));
        return (item, None);
    };
    item.variant = Some(record.variant.clone());
    item.selection = Some(record.selection.clone());
    item.mode = Some(record.mode.clone());
    item.version = Some(record.version.clone());
    item.revision = Some(record.revision.clone());
    item.path = Some(record.path.clone());
    (item, Some(record))
}

fn resolve_requested_revision(
    item: &mut InstallItem,
    skill: &crate::library::LibrarySkill,
    record: &InstallRecord,
    requested_version: Option<&str>,
    requested_revision: Option<&str>,
) -> Option<(String, String)> {
    if requested_version.is_none() && requested_revision.is_none() {
        return Some((record.version.clone(), record.revision.clone()));
    }
    let Some(variant) = skill
        .variants
        .iter()
        .find(|variant| variant.name == record.variant)
    else {
        item.status = "blocked".to_string();
        item.reason = Some(format!("资源库中没有变体 {}", record.variant));
        return None;
    };
    if let Some(revision) = requested_revision {
        for version in &variant.versions {
            if version
                .revisions
                .iter()
                .any(|entry| entry.revision == revision)
            {
                return Some((version.version.clone(), revision.to_string()));
            }
        }
        item.status = "blocked".to_string();
        item.reason = Some(format!("变体 {} 中没有修订 {revision}", variant.name));
        return None;
    }
    let version = requested_version.expect("版本与修订必有一个");
    let Some(entry) = variant
        .versions
        .iter()
        .find(|entry| entry.version == version)
    else {
        item.status = "blocked".to_string();
        item.reason = Some(format!("变体 {} 中没有版本 {version}", variant.name));
        return None;
    };
    if entry.revisions.len() != 1 {
        let revisions = entry
            .revisions
            .iter()
            .map(|revision| revision.revision.as_str())
            .collect::<Vec<_>>()
            .join("、");
        item.status = "blocked".to_string();
        item.reason = Some(format!(
            "版本 {version} 有多个修订（{revisions}），请用 --revision 指定"
        ));
        return None;
    }
    Some((entry.version.clone(), entry.revisions[0].revision.clone()))
}

fn content_switch_blocked(
    loc: &LegacyLocations,
    item: &mut InstallItem,
    record: &InstallRecord,
    revision: &str,
    operation: VersionOperation,
) -> bool {
    let (inconsistent, verb) = match operation {
        VersionOperation::Pin => ("暂不固定", "不固定"),
        VersionOperation::Rollback => ("暂不回退", "不回退"),
        _ => unreachable!("只有固定/回退会切换内容"),
    };
    if !record_matches_disk(record) {
        item.status = "blocked".to_string();
        let local_reason = crate::local_edits::read_state(loc)
            .ok()
            .and_then(|state| crate::local_edits::classify_record(loc, &state, record))
            .map(|view| {
                crate::local_edits::guarded_reason(
                    &view.state,
                    &record.skill,
                    &record.target,
                    view.revision.as_deref(),
                    view.options.iter().any(|option| option == "restore"),
                )
            });
        item.reason = Some(match local_reason {
            Some(reason) => format!("{reason}；{inconsistent}"),
            None => format!("已安装目录与安装记录不一致（可能被本机修改），{inconsistent}"),
        });
        return true;
    }
    if block_outside_links(loc, item, revision, verb) {
        return true;
    }
    if !contained_in_isolation(Path::new(&record.path)) {
        item.reason = Some("目标目录不在隔离根目录内，已跳过".to_string());
        return true;
    }
    false
}

fn versioned_install_item(
    loc: &LegacyLocations,
    skill: &crate::library::LibrarySkill,
    operation: VersionOperation,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
    requested_version: Option<&str>,
    requested_revision: Option<&str>,
) -> VersionedItem {
    let verb = match operation {
        VersionOperation::Pin => "固定",
        VersionOperation::Rollback => "回退",
        _ => unreachable!("只有固定/回退使用版本项"),
    };
    let (item, record) = record_item_base(loc, &skill.name, harnesses, store, target, verb);
    let Some(record) = record else {
        return VersionedItem {
            install: item,
            from_version: None,
            from_revision: None,
        };
    };
    let from_version = record.version.clone();
    let from_revision = record.revision.clone();
    let mut planned = VersionedItem {
        install: item,
        from_version: Some(from_version.clone()),
        from_revision: Some(from_revision.clone()),
    };
    let item = &mut planned.install;
    let Some((target_version, target_revision)) =
        resolve_requested_revision(item, skill, &record, requested_version, requested_revision)
    else {
        return planned;
    };
    item.version = Some(target_version.clone());
    item.revision = Some(target_revision.clone());

    let gate_verb = match operation {
        VersionOperation::Pin => "不能固定",
        VersionOperation::Rollback => "不能回退",
        _ => unreachable!(),
    };
    if !revision_distributable_to(loc, &target_revision, target) {
        item.status = "blocked".to_string();
        item.reason = Some(format!(
            "修订 {target_revision} 未通过 {} 的验证（或修订不完整），{gate_verb}",
            item.target_name
        ));
        return planned;
    }

    match operation {
        VersionOperation::Pin => {
            if target_revision == record.revision {
                if record.mode == "pinned" {
                    item.status = "alreadyInstalled".to_string();
                    item.reason = Some(format!(
                        "已固定在 {}（{}）",
                        record.version, record.revision
                    ));
                } else {
                    item.status = "ready".to_string();
                }
                return planned;
            }
            if content_switch_blocked(loc, item, &record, &target_revision, operation) {
                return planned;
            }
            item.mode = Some("pinned".to_string());
            item.status = "ready".to_string();
        }
        VersionOperation::Rollback => {
            if target_revision == record.revision {
                item.status = "blocked".to_string();
                item.reason = Some("已经是该修订，无需回退".to_string());
                return planned;
            }
            if compare_versions(&target_version, &record.version) == Ordering::Greater {
                item.status = "blocked".to_string();
                item.reason = Some(format!(
                    "{target_version} 比当前版本 {} 新，回退只能回到旧版本；固定到较新版本请用 library-pin",
                    record.version
                ));
                return planned;
            }
            if content_switch_blocked(loc, item, &record, &target_revision, operation) {
                return planned;
            }
            item.mode = Some("pinned".to_string());
            item.status = "ready".to_string();
        }
        _ => unreachable!(),
    }
    planned
}

fn wrap_versioned_item(
    loc: &LegacyLocations,
    skill_name: &str,
    operation: VersionOperation,
    planned: VersionedItem,
) -> AppResult<DistributionItem> {
    let same_revision = planned.from_revision == planned.install.revision;
    if operation == VersionOperation::Pin && same_revision {
        let install = planned.install;
        let selectable = install.status == "ready";
        let revision = install.revision.clone().unwrap_or_default();
        let version = install.version.clone().unwrap_or_default();
        let cause = format!(
            "固定：{} 上的 {skill_name} 固定在 {version}（{revision}），不改动 Harness 内容",
            install.target_name
        );
        return Ok(DistributionItem {
            id: format!("{skill_name}@{}", install.target),
            action: "pin".to_string(),
            cause,
            observed: install
                .path
                .as_deref()
                .map(|path| observed_state(Path::new(path)))
                .unwrap_or_else(|| "absent".to_string()),
            selectable,
            default_selected: selectable,
            method: None,
            from_revision: install.revision.clone(),
            diff: None,
            local_edit: None,
            backup: None,
            install,
            result: None,
        });
    }
    let from_version = planned.from_version.unwrap_or_default();
    let from_revision_text = planned
        .from_revision
        .clone()
        .unwrap_or_else(|| "（无）".to_string());
    let to_version = planned.install.version.clone().unwrap_or_default();
    let to_revision = planned.install.revision.clone().unwrap_or_default();
    let target_name = planned.install.target_name.clone();
    let (action, cause) = match operation {
        VersionOperation::Pin => (
            "pin",
            format!(
                "固定：把 {target_name} 上的 {skill_name} 从 {from_version}（{from_revision_text}）切换并固定在 {to_version}（{to_revision}）"
            ),
        ),
        VersionOperation::Rollback => (
            "rollback",
            format!(
                "回退：把 {target_name} 上的 {skill_name} 从 {from_version}（{from_revision_text}）回退到 {to_version}（{to_revision}），回退后自动固定"
            ),
        ),
        _ => unreachable!(),
    };
    let mut wrapped = wrap_item(
        loc,
        skill_name,
        planned.install,
        action,
        cause,
        planned.from_revision,
    )?;
    if wrapped.selectable {
        wrapped.method = Some("link".to_string());
    }
    Ok(wrapped)
}

fn unpin_item(
    loc: &LegacyLocations,
    skill: &crate::library::LibrarySkill,
    harnesses: &[crate::library_install::LocalHarness],
    store: &crate::library_install::InstallStore,
    target: &str,
) -> DistributionItem {
    let (mut install, record) = record_item_base(loc, &skill.name, harnesses, store, target, "取消固定");
    let recommendation = record.as_ref().and_then(|record| {
        skill
            .variants
            .iter()
            .find(|variant| variant.name == record.variant)
            .and_then(effective_recommendation)
    });
    let recommendation_text = match (&record, &recommendation) {
        (Some(record), Some(recommended)) if recommended.revision == record.revision => {
            "当前已是推荐版本".to_string()
        }
        (Some(_), Some(recommended)) => format!(
            "推荐版本为 {}（{}），之后会出现更新建议，可用 library-update 预览更新",
            recommended.version, recommended.revision
        ),
        _ => "当前没有推荐版本".to_string(),
    };
    let cause = format!(
        "取消固定：{} 上的 {} 恢复跟随推荐；{recommendation_text}",
        install.target_name, skill.name
    );
    if let Some(record) = record {
        if record.mode == "pinned" {
            install.status = "ready".to_string();
            install.mode = Some("follow".to_string());
        } else {
            install.status = "alreadyInstalled".to_string();
            install.reason = Some("未固定，已在跟随推荐".to_string());
        }
    }
    let selectable = install.status == "ready";
    DistributionItem {
        id: format!("{}@{}", skill.name, install.target),
        action: "unpin".to_string(),
        cause,
        observed: install
            .path
            .as_deref()
            .map(|path| observed_state(Path::new(path)))
            .unwrap_or_else(|| "absent".to_string()),
        selectable,
        default_selected: selectable,
        method: None,
        from_revision: install.revision.clone(),
        diff: None,
        local_edit: None,
        backup: None,
        install,
        result: None,
    }
}

fn missing_skill_item(skill_name: &str, target: &str) -> DistributionItem {
    let mut install = empty_install_item(target);
    install.reason = Some(format!("Skill {skill_name} 已不在资源库中，跳过"));
    DistributionItem {
        id: format!("{skill_name}@{target}"),
        action: "keep".to_string(),
        cause: format!("保持：Skill {skill_name} 已不在资源库中"),
        observed: "absent".to_string(),
        selectable: false,
        default_selected: false,
        method: None,
        from_revision: None,
        diff: None,
        local_edit: None,
        backup: None,
        install,
        result: None,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VersionFingerprint<'a> {
    format_version: u32,
    operation: VersionOperation,
    skills: &'a [String],
    targets: &'a [String],
    version: &'a Option<String>,
    revision: &'a Option<String>,
    items: &'a [DistributionItem],
}

fn finish_preview(
    req: &VersionRequest,
    skills: Vec<String>,
    targets: Vec<String>,
    items: Vec<DistributionItem>,
    item_skills: Vec<String>,
) -> AppResult<VersionPreview> {
    debug_assert_eq!(items.len(), item_skills.len());
    let mut groups = Vec::new();
    let mut seen = BTreeSet::new();
    for item in &items {
        if !seen.insert(item.install.target.clone()) {
            continue;
        }
        let target = item.install.target.clone();
        groups.push(DistributionGroup {
            target: target.clone(),
            target_name: item.install.target_name.clone(),
            agent_id: item.install.agent_id.clone(),
            skills_path: item.install.skills_path.clone(),
            items: items
                .iter()
                .filter(|entry| entry.install.target == target)
                .map(|entry| entry.id.clone())
                .collect(),
        });
    }
    let fingerprint = crate::hash::stable_fingerprint(&VersionFingerprint {
        format_version: 1,
        operation: req.operation,
        skills: &skills,
        targets: &targets,
        version: &req.version,
        revision: &req.revision,
        items: &items,
    })?;
    Ok(VersionPreview {
        operation: req.operation,
        executed: false,
        preview_id: format!("vp-{}", &fingerprint[..32]),
        skills,
        groups,
        items,
        item_skills,
        summary: None,
    })
}

/// 只读生成固定/批量更新预览；不写 Harness、资源库或安装记录。
pub fn preview_versions(loc: &LegacyLocations, req: &VersionRequest) -> AppResult<VersionPreview> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    validate_request(req)?;
    let index = read_index(loc)?;
    let harnesses = local_harnesses(loc);
    let store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "安装记录格式版本不受支持：{}",
            store.format_version
        )));
    }
    let skills = unique(req.skills.clone());
    for skill in &skills {
        if !index.skills.iter().any(|entry| &entry.name == skill) {
            return Err(AppError::Message(format!("资源库中不存在 Skill：{skill}")));
        }
    }
    let targets = normalized_targets(loc, &req.targets)?;

    let mut item_skills = Vec::new();
    let items = match req.operation {
        VersionOperation::Update => {
            let skill_filter: BTreeSet<_> = skills.iter().collect();
            let target_filter: BTreeSet<_> = targets.iter().collect();
            let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
            let mut records = store.installs.clone();
            records.retain(|record| !hidden.contains(&record.agent_id));
            records.sort_by(|a, b| (&a.skill, &a.target).cmp(&(&b.skill, &b.target)));
            let mut items = Vec::new();
            let choices = BTreeMap::new();
            for record in records {
                if !skill_filter.is_empty() && !skill_filter.contains(&record.skill) {
                    continue;
                }
                if !target_filter.is_empty() && !target_filter.contains(&record.target) {
                    continue;
                }
                let skill_name = record.skill.clone();
                let Some(skill) = index.skills.iter().find(|skill| skill.name == record.skill)
                else {
                    items.push(missing_skill_item(&record.skill, &record.target));
                    item_skills.push(skill_name);
                    continue;
                };
                items.push(target_item(
                    loc,
                    skill,
                    &harnesses,
                    &store,
                    &record.target,
                    &choices,
                )?);
                item_skills.push(skill_name);
            }
            items
        }
        VersionOperation::Pin | VersionOperation::Rollback => {
            let skill_name = skills.first().expect("固定/回退已校验单个 Skill");
            let skill = index
                .skills
                .iter()
                .find(|skill| &skill.name == skill_name)
                .expect("已校验 Skill 存在");
            let mut items = Vec::new();
            for target in &targets {
                let planned = versioned_install_item(
                    loc,
                    skill,
                    req.operation,
                    &harnesses,
                    &store,
                    target,
                    req.version.as_deref(),
                    req.revision.as_deref(),
                );
                items.push(wrap_versioned_item(
                    loc,
                    skill_name,
                    req.operation,
                    planned,
                )?);
                item_skills.push(skill_name.clone());
            }
            items
        }
        VersionOperation::Unpin => {
            let skill_name = skills.first().expect("取消固定已校验单个 Skill");
            let skill = index
                .skills
                .iter()
                .find(|skill| &skill.name == skill_name)
                .expect("已校验 Skill 存在");
            let mut items = Vec::new();
            for target in &targets {
                items.push(unpin_item(loc, skill, &harnesses, &store, target));
                item_skills.push(skill_name.clone());
            }
            items
        }
    };
    finish_preview(req, skills, targets, items, item_skills)
}

/// 执行前的全部校验：预览编号与勾选项；返回要执行的项。
pub(crate) fn check_confirmation(
    preview: &VersionPreview,
    req: &VersionRequest,
) -> AppResult<BTreeSet<String>> {
    crate::distribution::check_preview_id(req.preview_id.as_ref(), &preview.preview_id)?;
    resolve_selection(&preview.items, &req.select, &req.deselect)
}

/// 用同一组参数重新生成预览，编号一致后只执行勾选项。
pub fn confirm_versions(loc: &LegacyLocations, req: &VersionRequest) -> AppResult<VersionPreview> {
    let mut preview = preview_versions(loc, req)?;
    let selected = check_confirmation(&preview, req)?;

    preview.executed = true;
    let item_skills = std::mem::take(&mut preview.item_skills);
    let mut entries: Vec<(String, DistributionItem)> = item_skills
        .into_iter()
        .zip(std::mem::take(&mut preview.items))
        .collect();
    let summary = execute_selected(loc, &mut entries, &selected)?;
    let (executed_skills, executed_items): (Vec<String>, Vec<DistributionItem>) =
        entries.into_iter().unzip();
    preview.item_skills = executed_skills;
    preview.items = executed_items;
    preview.summary = Some(summary);
    Ok(preview)
}
