//! 工单 16：按本机 Harness 匹配资源库变体，并把所选修订独立安装到本机。

use crate::{
    adapter::AgentAdapter,
    error::{AppError, AppResult},
    isolation,
    legacy_migration::{library_initialized, revision_fingerprint, LegacyLocations},
    library::LibraryVariant,
    library_recommend::effective_recommendation,
    library_revisions::{read_index, revision_distributable_to},
    models::{AgentProfile, AgentType},
    variant_verification::canonical_target,
};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub struct InstallRequest {
    pub skill: String,
    pub targets: Vec<String>,
    pub choices: Vec<(String, String)>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallHint {
    pub kind: String,
    pub variants: Vec<String>,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallItem {
    pub target: String,
    pub target_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skills_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<InstallHint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outside_links: Vec<crate::library::OutsideLink>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    pub skill: String,
    pub executed: bool,
    pub items: Vec<InstallItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecord {
    pub skill: String,
    pub target: String,
    pub target_name: String,
    pub agent_id: String,
    pub variant: String,
    pub selection: String,
    pub mode: String,
    pub version: String,
    pub revision: String,
    pub fingerprint: String,
    pub method: String,
    pub path: String,
    pub installed_at: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecordView {
    #[serde(flatten)]
    pub record: InstallRecord,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<InstallHint>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallHarness {
    pub target: String,
    pub target_name: String,
    pub agent_id: String,
    pub skills_path: String,
    pub supported: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallListing {
    pub harnesses: Vec<InstallHarness>,
    pub installs: Vec<InstallRecordView>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallStore {
    format_version: u32,
    #[serde(default)]
    installs: Vec<InstallRecord>,
}

#[derive(Clone)]
struct LocalHarness {
    target: String,
    target_name: String,
    agent_id: String,
    skills_path: String,
    agent_type: AgentType,
}

fn library_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library")
}

fn store_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library-installs.json")
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

fn read_store(loc: &LegacyLocations) -> AppResult<InstallStore> {
    match fs::read_to_string(store_path(loc)) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| AppError::Message(format!("安装记录无法解析：{error}"))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(InstallStore {
            format_version: 1,
            installs: Vec::new(),
        }),
        Err(error) => Err(AppError::Message(format!("安装记录不可读：{error}"))),
    }
}

pub(crate) fn install_records(loc: &LegacyLocations) -> AppResult<Vec<InstallRecord>> {
    let store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "安装记录格式版本不受支持：{}",
            store.format_version
        )));
    }
    Ok(store.installs)
}

fn write_store(loc: &LegacyLocations, store: &InstallStore) -> AppResult<()> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = loc
        .data_dir
        .join(format!(".library-installs.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_vec_pretty(store)?)
        .and_then(|()| fs::rename(&temporary, store_path(loc)));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(Into::into)
}

fn target_for_agent(agent: &AgentProfile) -> Option<String> {
    match agent.agent_type {
        AgentType::Universal => None,
        AgentType::Custom => Some(format!("custom:{}", agent.id)),
        _ => Some(agent.agent_type.as_str().to_string()),
    }
}

fn state_agents(loc: &LegacyLocations) -> Vec<AgentProfile> {
    let Ok(text) = fs::read_to_string(loc.data_dir.join("state.json")) else {
        return Vec::new();
    };
    let Ok(state) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    state
        .get("agents")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value::<AgentProfile>(value.clone()).ok())
        .collect()
}

/// 本机 Harness = state.json 配置 ∪ 内置适配器现场检测；按 id 去重，排除 Universal。
fn local_harnesses(loc: &LegacyLocations) -> Vec<LocalHarness> {
    let mut by_id = BTreeMap::new();
    for agent in state_agents(loc) {
        by_id.entry(agent.id.clone()).or_insert(agent);
    }
    for adapter in crate::adapter::built_in_adapters() {
        for agent in adapter.detect() {
            by_id.entry(agent.id.clone()).or_insert(agent);
        }
    }
    by_id
        .into_values()
        .filter_map(|agent| {
            let target = target_for_agent(&agent)?;
            Some(LocalHarness {
                target,
                target_name: if agent.name.trim().is_empty() {
                    agent
                        .agent_type
                        .default_name()
                        .unwrap_or(&agent.id)
                        .to_string()
                } else {
                    agent.name.clone()
                },
                agent_id: agent.id.clone(),
                skills_path: agent.skills_path.clone(),
                agent_type: agent.agent_type.clone(),
            })
        })
        .collect()
}

fn sanitize_component(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "skill".to_string()
    } else {
        sanitized
    }
}

fn specialized_variants<'a>(
    variants: &'a [crate::library::LibraryVariant],
    target: &str,
) -> Vec<&'a crate::library::LibraryVariant> {
    let mut out: Vec<_> = variants
        .iter()
        .filter(|variant| !variant.is_generic() && variant.targets.iter().any(|t| t == target))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn hints_for(
    variant: &str,
    target_name: &str,
    specialized: &[&LibraryVariant],
) -> Vec<InstallHint> {
    if specialized.is_empty() || specialized.iter().any(|entry| entry.name == variant) {
        return Vec::new();
    }
    let variants: Vec<String> = specialized.iter().map(|entry| entry.name.clone()).collect();
    vec![InstallHint {
        kind: "betterVariant".to_string(),
        message: format!(
            "出现了更适合 {} 的专用变体 {}；现有安装未改动",
            target_name,
            variants.join("、")
        ),
        variants,
    }]
}

fn target_display_name(target: &str) -> String {
    crate::harness::PRESET_TYPES
        .iter()
        .find(|preset| preset.as_str() == target)
        .and_then(AgentType::default_name)
        .unwrap_or(target)
        .to_string()
}

fn unsupported_harness(agent_type: &AgentType) -> bool {
    matches!(
        agent_type,
        AgentType::ClaudeCowork | AgentType::CherryStudio
    )
}

fn contained_in_isolation(path: &Path) -> bool {
    let Some(root) = isolation::root() else {
        return true;
    };
    let Ok(root) = fs::canonicalize(root) else {
        return false;
    };
    let mut existing = path;
    loop {
        if fs::symlink_metadata(existing).is_ok() {
            return fs::canonicalize(existing)
                .map(|canonical| canonical.starts_with(&root))
                .unwrap_or(false);
        }
        let Some(parent) = existing.parent() else {
            return false;
        };
        existing = parent;
    }
}

fn revision_content_dir(loc: &LegacyLocations, revision: &str) -> PathBuf {
    library_path(loc)
        .join("revisions")
        .join(revision.strip_prefix("sha256:").unwrap_or(revision))
        .join("content")
}

fn selection_error(reason: impl Into<String>) -> (String, Option<String>) {
    ("blocked".to_string(), Some(reason.into()))
}

fn plan_item(
    loc: &LegacyLocations,
    skill: &crate::library::LibrarySkill,
    harnesses: &[LocalHarness],
    store: &InstallStore,
    target: &str,
    choices: &BTreeMap<String, String>,
) -> InstallItem {
    let target_name = target_display_name(target);
    let mut item = InstallItem {
        target: target.to_string(),
        target_name: target_name.clone(),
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
    };

    let matching: Vec<&LocalHarness> = harnesses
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

    let specialized = specialized_variants(&skill.variants, target);
    if let Some(record) = store
        .installs
        .iter()
        .find(|record| record.skill == skill.name && record.agent_id == harness.agent_id)
    {
        item.status = "alreadyInstalled".to_string();
        item.variant = Some(record.variant.clone());
        item.selection = Some(record.selection.clone());
        item.mode = Some(record.mode.clone());
        item.version = Some(record.version.clone());
        item.revision = Some(record.revision.clone());
        item.path = Some(record.path.clone());
        item.hints = hints_for(&record.variant, &item.target_name, &specialized);
        return item;
    }

    let chosen = choices.get(target);
    let (variant, selection) = if let Some(choice) = chosen {
        let variant = skill
            .variants
            .iter()
            .find(|variant| &variant.name == choice)
            .expect("choices 已预先校验变体存在");
        let selection =
            if variant.is_generic() || specialized.iter().any(|entry| entry.name == variant.name) {
                "chosen"
            } else {
                "trial"
            };
        (variant, selection)
    } else if specialized.len() == 1 {
        (specialized[0], "auto")
    } else if specialized.len() > 1 {
        item.status = "needsChoice".to_string();
        item.candidates = specialized
            .iter()
            .map(|variant| variant.name.clone())
            .collect();
        item.reason = Some(format!(
            "有多个面向 {} 的专用变体（{}），请用 --variant {}=<变体> 选择一个",
            target_name,
            item.candidates.join("、"),
            target
        ));
        return item;
    } else {
        let mut generic: Vec<&LibraryVariant> = skill
            .variants
            .iter()
            .filter(|variant| variant.is_generic())
            .collect();
        generic.sort_by(|a, b| a.name.cmp(&b.name));
        if generic.len() == 1 {
            (generic[0], "auto")
        } else if generic.len() > 1 {
            item.status = "needsChoice".to_string();
            item.candidates = generic.iter().map(|variant| variant.name.clone()).collect();
            item.reason = Some(format!(
                "没有面向 {} 的专用变体，且有多个通用变体（{}），请用 --variant {}=<变体> 选择一个",
                target_name,
                item.candidates.join("、"),
                target
            ));
            return item;
        } else {
            item.status = "noMatch".to_string();
            item.reason = Some(format!(
                "没有面向 {} 的专用变体，也没有通用变体；可用 --variant {}=<变体> 指定一个已对 {} 验证通过的变体试用",
                target_name, target, target_name
            ));
            return item;
        }
    };

    item.variant = Some(variant.name.clone());
    item.selection = Some(selection.to_string());
    item.mode = Some("follow".to_string());

    let Some(recommended) = effective_recommendation(variant) else {
        item.status = "blocked".to_string();
        item.reason = Some(format!("变体 {} 没有推荐版本，不安装", variant.name));
        return item;
    };
    item.version = Some(recommended.version.clone());
    item.revision = Some(recommended.revision.clone());

    if !revision_distributable_to(loc, &recommended.revision, target) {
        let (status, reason) = if selection == "trial" {
            selection_error(format!(
                "试用前必须先对 {} 验证通过：library-verify {} --target {}",
                target_name, recommended.revision, target
            ))
        } else {
            selection_error(format!(
                "修订 {} 未通过 {} 的验证（或修订不完整），不安装",
                recommended.revision, target_name
            ))
        };
        item.status = status;
        item.reason = reason;
        return item;
    }

    match crate::library::outside_symlinks(&revision_content_dir(loc, &recommended.revision)) {
        Err(error) => {
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "无法检查修订 {} 中的符号链接，不安装：{error}",
                recommended.revision
            ));
            return item;
        }
        Ok(outside_links) if !outside_links.is_empty() => {
            let links = outside_links
                .iter()
                .map(|link| format!("{} → {}", link.path, link.target))
                .collect::<Vec<_>>()
                .join("、");
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "修订 {} 含指向修订内容之外的符号链接，安装后 {} 会读到技能目录之外的内容，不安装：{links}",
                recommended.revision, item.target_name
            ));
            item.outside_links = outside_links;
            return item;
        }
        Ok(_) => {}
    }

    let skills_path = PathBuf::from(&harness.skills_path);
    let path = skills_path.join(sanitize_component(&skill.name));
    item.path = Some(path.to_string_lossy().to_string());
    if !contained_in_isolation(&path) {
        item.reason = Some("目标目录不在隔离根目录内，已跳过".to_string());
        return item;
    }
    if fs::symlink_metadata(&path).is_ok() {
        item.reason = Some("目标目录已存在且不是本程序从资源库安装的，已保留并跳过".to_string());
        return item;
    }

    item.status = "ready".to_string();
    item
}

/// 只读安装计划：不改资源库、Harness 或安装记录。
pub fn plan_install(loc: &LegacyLocations, req: &InstallRequest) -> AppResult<InstallPlan> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let skill = index
        .skills
        .iter()
        .find(|skill| skill.name == req.skill)
        .ok_or_else(|| AppError::Message(format!("资源库中不存在 Skill：{}", req.skill)))?;

    let mut targets = Vec::new();
    let mut seen = BTreeSet::new();
    for target in &req.targets {
        let canonical = canonical_target(loc, target)?;
        if seen.insert(canonical.clone()) {
            targets.push(canonical);
        }
    }
    if targets.is_empty() {
        return Err(AppError::Message(
            "用法: skills-manager library-install <Skill> --target <目标>... [--variant <目标>=<变体>]... [--yes] [--json]".to_string(),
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

    let harnesses = local_harnesses(loc);
    let store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "安装记录格式版本不受支持：{}",
            store.format_version
        )));
    }
    let items = targets
        .iter()
        .map(|target| plan_item(loc, skill, &harnesses, &store, target, &choices))
        .collect();
    Ok(InstallPlan {
        skill: req.skill.clone(),
        executed: false,
        items,
    })
}

fn install_one(
    loc: &LegacyLocations,
    skill: &str,
    item: &mut InstallItem,
) -> Option<InstallRecord> {
    let (
        Some(skills_path),
        Some(target_path),
        Some(revision),
        Some(variant),
        Some(selection),
        Some(version),
        Some(agent_id),
    ) = (
        item.skills_path.clone(),
        item.path.clone(),
        item.revision.clone(),
        item.variant.clone(),
        item.selection.clone(),
        item.version.clone(),
        item.agent_id.clone(),
    )
    else {
        item.status = "failed".to_string();
        item.reason = Some("安装计划不完整".to_string());
        return None;
    };
    let skills_path = PathBuf::from(skills_path);
    let target_path = PathBuf::from(target_path);
    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging = skills_path.join(format!(".skills-manager-install-{}", &id[..8]));
    let mut target_appeared = false;
    let result = (|| -> AppResult<()> {
        fs::create_dir_all(&skills_path)?;
        crate::library::copy_content_tree(&revision_content_dir(loc, &revision), &staging)?;
        let fingerprint = revision_fingerprint(&staging)?;
        if fingerprint != revision {
            return Err(AppError::Message(format!(
                "副本指纹校验不一致：预期 {revision}，实际 {fingerprint}"
            )));
        }
        if fs::symlink_metadata(&target_path).is_ok() {
            target_appeared = true;
            return Ok(());
        }
        fs::rename(&staging, &target_path)?;
        Ok(())
    })();
    if target_appeared {
        let _ = fs::remove_dir_all(&staging);
        item.status = "skipped".to_string();
        item.reason = Some("目标目录已存在且不是本程序从资源库安装的，已保留并跳过".to_string());
        return None;
    }
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging);
        item.status = "failed".to_string();
        item.reason = Some(format!("安装失败：{error}"));
        return None;
    }
    item.status = "installed".to_string();
    item.reason = None;
    Some(InstallRecord {
        skill: skill.to_string(),
        target: item.target.clone(),
        target_name: item.target_name.clone(),
        agent_id,
        variant,
        selection,
        mode: "follow".to_string(),
        version,
        revision: revision.clone(),
        fingerprint: revision,
        method: "copy".to_string(),
        path: target_path.to_string_lossy().to_string(),
        installed_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    })
}

/// 执行安装计划中的 ready 项；单项失败不阻断其他项。
pub fn execute_install(loc: &LegacyLocations, req: &InstallRequest) -> AppResult<InstallPlan> {
    let mut plan = plan_install(loc, req)?;
    plan.executed = true;
    let mut store = read_store(loc)?;
    let mut installed = Vec::new();
    for item in &mut plan.items {
        if item.status != "ready" {
            continue;
        }
        if let Some(record) = install_one(loc, &req.skill, item) {
            installed.push(record);
        }
    }
    if !installed.is_empty() {
        for record in installed {
            store.installs.retain(|existing| {
                !(existing.skill == record.skill && existing.agent_id == record.agent_id)
            });
            store.installs.push(record);
        }
        store
            .installs
            .sort_by(|a, b| (&a.skill, &a.agent_id).cmp(&(&b.skill, &b.agent_id)));
        write_store(loc, &store)?;
    }
    Ok(plan)
}

fn harness_view(harness: &LocalHarness) -> InstallHarness {
    InstallHarness {
        target: harness.target.clone(),
        target_name: harness.target_name.clone(),
        agent_id: harness.agent_id.clone(),
        skills_path: harness.skills_path.clone(),
        supported: !unsupported_harness(&harness.agent_type),
    }
}

/// 只读列出本机 Harness 与安装记录；hints 每次现场计算。
pub fn list_installs(loc: &LegacyLocations, skill: Option<&str>) -> AppResult<InstallListing> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "安装记录格式版本不受支持：{}",
            store.format_version
        )));
    }
    let harnesses = local_harnesses(loc);
    let mut harness_views: Vec<_> = harnesses.iter().map(harness_view).collect();
    harness_views.sort_by(|a, b| (&a.target, &a.agent_id).cmp(&(&b.target, &b.agent_id)));

    let mut installs = Vec::new();
    for record in store.installs {
        if skill.is_some_and(|skill| skill != record.skill) {
            continue;
        }
        let hints = index
            .skills
            .iter()
            .find(|entry| entry.name == record.skill)
            .map(|library_skill| {
                hints_for(
                    &record.variant,
                    &record.target_name,
                    &specialized_variants(&library_skill.variants, &record.target),
                )
            })
            .unwrap_or_default();
        installs.push(InstallRecordView { record, hints });
    }
    Ok(InstallListing {
        harnesses: harness_views,
        installs,
    })
}
