//! 工单 18：本机安装的固定与批量更新预览/确认。

use crate::{
    distribution::{
        execute_selected, observed_state, target_item, DistributionGroup, DistributionItem,
        DistributionSummary,
    },
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, LegacyLocations},
    library_install::{
        local_harnesses, read_store, target_display_name, unsupported_harness, InstallItem,
    },
    library_revisions::{read_index, revision_distributable_to},
    variant_verification::canonical_target,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
    match req.operation {
        VersionOperation::Update | VersionOperation::Pin => {}
        _ => {
            return Err(AppError::Message(
                "取消固定与回退将在后续切片实现".to_string(),
            ))
        }
    }
    if req.version.is_some() || req.revision.is_some() {
        return Err(AppError::Message(
            "本切片暂不支持 --version/--revision".to_string(),
        ));
    }
    if req.operation == VersionOperation::Pin {
        if req.skills.len() != 1 || req.targets.is_empty() {
            return Err(AppError::Message(
                "用法: skills-manager library-pin <Skill> --target <目标>... [--preview-id <编号>] [--json]"
                    .to_string(),
            ));
        }
    }
    Ok(())
}

fn pin_install_item(
    loc: &LegacyLocations,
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
            "本程序没有在 {} 安装过 {skill_name}，无法固定",
            item.target_name
        ));
        return item;
    };
    item.variant = Some(record.variant.clone());
    item.selection = Some(record.selection.clone());
    item.mode = Some(record.mode.clone());
    item.version = Some(record.version.clone());
    item.revision = Some(record.revision.clone());
    item.path = Some(record.path.clone());
    if !revision_distributable_to(loc, &record.revision, target) {
        item.status = "blocked".to_string();
        item.reason = Some(format!(
            "修订 {} 未通过 {} 的验证（或修订不完整），不能固定",
            record.revision, item.target_name
        ));
        return item;
    }
    if record.mode == "pinned" {
        item.status = "alreadyInstalled".to_string();
        item.reason = Some(format!(
            "已固定在 {}（{}）",
            record.version, record.revision
        ));
        return item;
    }
    item.status = "ready".to_string();
    item
}

fn wrap_pin_item(skill_name: &str, install: InstallItem) -> DistributionItem {
    let selectable = install.status == "ready";
    let revision = install.revision.clone().unwrap_or_default();
    let version = install.version.clone().unwrap_or_default();
    let cause = format!(
        "固定：{} 上的 {skill_name} 固定在 {version}（{revision}），不改动 Harness 内容",
        install.target_name
    );
    DistributionItem {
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
) -> AppResult<VersionPreview> {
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

    let items = match req.operation {
        VersionOperation::Update => {
            let skill_filter: BTreeSet<_> = skills.iter().collect();
            let target_filter: BTreeSet<_> = targets.iter().collect();
            let mut records = store.installs.clone();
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
                let Some(skill) = index.skills.iter().find(|skill| skill.name == record.skill)
                else {
                    items.push(missing_skill_item(&record.skill, &record.target));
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
            }
            items
        }
        VersionOperation::Pin => {
            let skill = skills.first().expect("固定已校验单个 Skill");
            targets
                .iter()
                .map(|target| {
                    wrap_pin_item(
                        skill,
                        pin_install_item(loc, skill, &harnesses, &store, target),
                    )
                })
                .collect()
        }
        _ => unreachable!("validate_request 已拒绝其他操作"),
    };
    finish_preview(req, skills, targets, items)
}

/// 用同一组参数重新生成预览，编号一致后只执行勾选项。
pub fn confirm_versions(loc: &LegacyLocations, req: &VersionRequest) -> AppResult<VersionPreview> {
    let mut preview = preview_versions(loc, req)?;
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

    let ids: BTreeSet<String> = preview.items.iter().map(|item| item.id.clone()).collect();
    for id in req.select.iter().chain(req.deselect.iter()) {
        if !ids.contains(id) {
            return Err(AppError::Message(format!("分发项不存在：{id}")));
        }
    }
    for id in &req.select {
        let item = preview
            .items
            .iter()
            .find(|item| &item.id == id)
            .expect("已校验存在");
        if !item.selectable {
            return Err(AppError::Message(format!("分发项不可执行，不能选择：{id}")));
        }
    }
    for id in &req.deselect {
        let item = preview
            .items
            .iter()
            .find(|item| &item.id == id)
            .expect("已校验存在");
        if !item.selectable {
            return Err(AppError::Message(format!(
                "分发项不可执行，不能取消选择：{id}"
            )));
        }
    }
    let selected: BTreeSet<String> = preview
        .items
        .iter()
        .filter(|item| item.default_selected)
        .map(|item| item.id.clone())
        .chain(req.select.iter().cloned())
        .collect::<BTreeSet<_>>()
        .difference(&req.deselect.iter().cloned().collect())
        .cloned()
        .collect();

    preview.executed = true;
    let mut entries: Vec<(String, DistributionItem)> = std::mem::take(&mut preview.items)
        .into_iter()
        .map(|item| {
            let skill = item
                .id
                .rsplit_once('@')
                .map(|(skill, _)| skill.to_string())
                .unwrap_or_default();
            (skill, item)
        })
        .collect();
    let summary = execute_selected(loc, &mut entries, &selected)?;
    preview.items = entries.into_iter().map(|(_, item)| item).collect();
    preview.summary = Some(summary);
    Ok(preview)
}
