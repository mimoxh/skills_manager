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
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
    pub path: String,
    pub installed_at: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSuggestion {
    pub skill: String,
    pub target: String,
    pub target_name: String,
    pub agent_id: String,
    pub path: String,
    pub from_version: String,
    pub from_revision: String,
    pub version: String,
    pub revision: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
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
    /// 技能目录读不出来的原因；这时不能断定里面有没有装过。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallListing {
    pub harnesses: Vec<InstallHarness>,
    pub installs: Vec<InstallRecordView>,
    pub update_suggestions: Vec<UpdateSuggestion>,
    /// 已在 Harness 目录里、但没有安装记录的副本。
    pub local_copies: Vec<crate::local_copies::LocalCopy>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallStore {
    pub(crate) format_version: u32,
    #[serde(default)]
    pub(crate) installs: Vec<InstallRecord>,
}

#[derive(Clone)]
pub(crate) struct LocalHarness {
    pub(crate) target: String,
    pub(crate) target_name: String,
    pub(crate) agent_id: String,
    pub(crate) skills_path: String,
    pub(crate) agent_type: AgentType,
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

pub(crate) fn read_store(loc: &LegacyLocations) -> AppResult<InstallStore> {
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

pub(crate) fn write_store(loc: &LegacyLocations, store: &InstallStore) -> AppResult<()> {
    crate::library::fail_point("library-installs:write")?;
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

/// 本机 Harness = state.json 配置 ∪ 内置适配器现场检测；按 id 去重，排除 Universal 与已隐藏的。
pub(crate) fn local_harnesses(loc: &LegacyLocations) -> Vec<LocalHarness> {
    split_harnesses(loc).0
}

/// 目标对应的 Harness 只因为被隐藏才不可用时，说明是哪一个、怎样恢复。
pub(crate) fn hidden_reason(loc: &LegacyLocations, target: &str) -> Option<String> {
    let (visible, hidden) = split_harnesses(loc);
    if visible.iter().any(|harness| harness.target == target) {
        return None;
    }
    let harness = hidden.iter().find(|harness| harness.target == target)?;
    Some(format!(
        "{} 已隐藏，不参与安装与同步；先在 Harness 页恢复显示，或运行 unhide-agent \"{}\"",
        harness.target_name, harness.agent_id
    ))
}

/// 本机没有可用 Harness 的原因：已隐藏，或者根本没有配置。
pub(crate) fn unconfigured_reason(loc: &LegacyLocations, target: &str) -> String {
    hidden_reason(loc, target)
        .unwrap_or_else(|| format!("本机未配置 {}", target_display_name(target)))
}

/// 只因隐藏而不可用的目标；同一目标还有没隐藏的 Harness 时不算。
pub(crate) fn hidden_targets(loc: &LegacyLocations) -> BTreeSet<String> {
    let (visible, hidden) = split_harnesses(loc);
    hidden
        .into_iter()
        .map(|harness| harness.target)
        .filter(|target| !visible.iter().any(|harness| &harness.target == target))
        .collect()
}

/// 本机全部 Harness，分成没隐藏的与已隐藏的。
fn split_harnesses(loc: &LegacyLocations) -> (Vec<LocalHarness>, Vec<LocalHarness>) {
    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    all_harnesses(loc)
        .into_iter()
        .partition(|harness| !hidden.contains(&harness.agent_id))
}

fn all_harnesses(loc: &LegacyLocations) -> Vec<LocalHarness> {
    let saved = state_agents(loc);
    let mut by_id = BTreeMap::new();
    for agent in &saved {
        by_id.entry(agent.id.clone()).or_insert(agent.clone());
    }
    for adapter in crate::adapter::built_in_adapters() {
        for agent in adapter.detect() {
            if crate::custom_harness::is_already_saved(&agent, &saved) {
                continue;
            }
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

pub(crate) fn sanitize_component(name: &str) -> String {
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

pub(crate) fn target_display_name(target: &str) -> String {
    crate::harness::PRESET_TYPES
        .iter()
        .find(|preset| preset.as_str() == target)
        .and_then(AgentType::default_name)
        .unwrap_or(target)
        .to_string()
}

pub(crate) fn unsupported_harness(agent_type: &AgentType) -> bool {
    matches!(
        agent_type,
        AgentType::ClaudeCowork | AgentType::CherryStudio
    )
}

pub(crate) fn contained_in_isolation(path: &Path) -> bool {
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

pub(crate) fn revision_content_dir(loc: &LegacyLocations, revision: &str) -> PathBuf {
    library_path(loc)
        .join("revisions")
        .join(revision.strip_prefix("sha256:").unwrap_or(revision))
        .join("content")
}

fn selection_error(reason: impl Into<String>) -> (String, Option<String>) {
    ("blocked".to_string(), Some(reason.into()))
}

/// 安装记录与本机路径当前状态是否一致（copy 校验内容指纹；link/junction 校验链接节点与目标指纹）。
pub(crate) fn record_matches_disk(record: &InstallRecord) -> bool {
    let path = Path::new(&record.path);
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    match record.method.as_str() {
        "copy" => {
            meta.is_dir()
                && !meta.file_type().is_symlink()
                && revision_fingerprint(path)
                    .map(|fingerprint| fingerprint == record.fingerprint)
                    .unwrap_or(false)
        }
        "link" | "junction" => {
            if !meta.file_type().is_symlink() {
                return false;
            }
            let Some(link_target) = &record.link_target else {
                return false;
            };
            let read_target = fs::read_link(path)
                .map(|target| target.to_string_lossy().to_string())
                .unwrap_or_default();
            read_target == *link_target
                && revision_fingerprint(Path::new(link_target))
                    .map(|fingerprint| fingerprint == record.fingerprint)
                    .unwrap_or(false)
        }
        _ => false,
    }
}

pub(crate) struct FollowUpdateBlock {
    pub(crate) reason: String,
    pub(crate) outside_links: Vec<crate::library::OutsideLink>,
}

/// 跟随推荐的更新是否被阻断；plan_item 与安装列表的更新建议共用同一判定。
pub(crate) fn follow_update_block(
    loc: &LegacyLocations,
    record: &InstallRecord,
    target: &str,
    target_name: &str,
    revision: &str,
) -> Option<FollowUpdateBlock> {
    if crate::library_sync::recommendation_conflict_paused(loc, &record.skill, &record.variant) {
        return Some(FollowUpdateBlock {
            reason: format!(
                "变体 {} 的推荐版本存在同步冲突，冲突解决前暂停更新（用 library-sync-conflicts 查看）",
                record.variant
            ),
            outside_links: Vec::new(),
        });
    }
    if let Ok(local_state) = crate::local_edits::read_state(loc) {
        if let Some(local_edit) = crate::local_edits::classify_record(loc, &local_state, record) {
            return Some(FollowUpdateBlock {
                reason: crate::local_edits::guarded_reason(
                    &local_edit.state,
                    &record.skill,
                    &record.target,
                    local_edit.revision.as_deref(),
                    local_edit.options.iter().any(|option| option == "restore"),
                ),
                outside_links: Vec::new(),
            });
        }
    }
    if !record_matches_disk(record) {
        return Some(FollowUpdateBlock {
            reason: "已安装目录与安装记录不一致（可能被本机修改），暂不更新".to_string(),
            outside_links: Vec::new(),
        });
    }
    if !revision_distributable_to(loc, revision, target) {
        return Some(FollowUpdateBlock {
            reason: format!("修订 {revision} 未通过 {target_name} 的验证（或修订不完整），不更新"),
            outside_links: Vec::new(),
        });
    }
    match crate::library::outside_symlinks(&revision_content_dir(loc, revision)) {
        Err(error) => Some(FollowUpdateBlock {
            reason: format!("无法检查修订 {revision} 中的符号链接，不更新：{error}"),
            outside_links: Vec::new(),
        }),
        Ok(outside_links) if !outside_links.is_empty() => {
            let links = outside_links
                .iter()
                .map(|link| format!("{} → {}", link.path, link.target))
                .collect::<Vec<_>>()
                .join("、");
            Some(FollowUpdateBlock {
                reason: format!(
                    "修订 {revision} 含指向修订内容之外的符号链接，安装后 {target_name} 会读到技能目录之外的内容，不更新：{links}"
                ),
                outside_links,
            })
        }
        Ok(_) => None,
    }
}

/// 修订含越出内容目录的符号链接时阻断安装/更新；返回 true 表示已阻断。
pub(crate) fn block_outside_links(
    loc: &LegacyLocations,
    item: &mut InstallItem,
    revision: &str,
    verb: &str,
) -> bool {
    match crate::library::outside_symlinks(&revision_content_dir(loc, revision)) {
        Err(error) => {
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "无法检查修订 {revision} 中的符号链接，{verb}：{error}"
            ));
            true
        }
        Ok(outside_links) if !outside_links.is_empty() => {
            let links = outside_links
                .iter()
                .map(|link| format!("{} → {}", link.path, link.target))
                .collect::<Vec<_>>()
                .join("、");
            item.status = "blocked".to_string();
            item.reason = Some(format!(
                "修订 {revision} 含指向修订内容之外的符号链接，安装后 {} 会读到技能目录之外的内容，{verb}：{links}",
                item.target_name
            ));
            item.outside_links = outside_links;
            true
        }
        Ok(_) => false,
    }
}

pub(crate) fn plan_item(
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
        item.reason = Some(unconfigured_reason(loc, target));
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

        if record.mode == "pinned" {
            let mut reason = format!(
                "已固定在 {}（{}），批量更新跳过固定项",
                record.version, record.revision
            );
            if let Some(variant) = skill
                .variants
                .iter()
                .find(|variant| variant.name == record.variant)
            {
                if let Some(recommended) = effective_recommendation(variant) {
                    if recommended.revision != record.revision {
                        reason.push_str(&format!(
                            "；推荐版本为 {}（{}）",
                            recommended.version, recommended.revision
                        ));
                    }
                }
            }
            item.reason = Some(reason);
            return item;
        }

        if record.mode == "follow" {
            if let Some(variant) = skill
                .variants
                .iter()
                .find(|variant| variant.name == record.variant)
            {
                if let Some(recommended) = effective_recommendation(variant) {
                    if recommended.revision != record.revision {
                        item.version = Some(recommended.version.clone());
                        item.revision = Some(recommended.revision.clone());
                        if let Some(block) = follow_update_block(
                            loc,
                            record,
                            target,
                            &item.target_name,
                            &recommended.revision,
                        ) {
                            item.status = "blocked".to_string();
                            item.reason = Some(block.reason);
                            item.outside_links = block.outside_links;
                            return item;
                        }
                        item.status = "ready".to_string();
                        return item;
                    }
                }
            }
        }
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

    if block_outside_links(loc, &mut item, &recommended.revision, "不安装") {
        return item;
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

fn harness_view(harness: &LocalHarness, read_error: Option<String>) -> InstallHarness {
    InstallHarness {
        target: harness.target.clone(),
        target_name: harness.target_name.clone(),
        agent_id: harness.agent_id.clone(),
        skills_path: harness.skills_path.clone(),
        supported: !unsupported_harness(&harness.agent_type),
        read_error,
    }
}

/// 只读列出本机 Harness、安装记录与还没登记的本地副本；hints 每次现场计算。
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
    let mut local = crate::local_copies::list(loc, &index, &harnesses, &store.installs, skill);
    let mut harness_views: Vec<_> = harnesses
        .iter()
        .map(|harness| harness_view(harness, local.unreadable.remove(&harness.agent_id)))
        .collect();
    harness_views.sort_by(|a, b| (&a.target, &a.agent_id).cmp(&(&b.target, &b.agent_id)));

    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    let mut installs = Vec::new();
    let mut update_suggestions = Vec::new();
    for record in store.installs {
        if hidden.contains(&record.agent_id) {
            continue;
        }
        if skill.is_some_and(|skill| skill != record.skill) {
            continue;
        }
        let library_skill = index.skills.iter().find(|entry| entry.name == record.skill);
        let hints = library_skill
            .map(|library_skill| {
                hints_for(
                    &record.variant,
                    &record.target_name,
                    &specialized_variants(&library_skill.variants, &record.target),
                )
            })
            .unwrap_or_default();
        let update_suggestion = if record.mode == "follow"
            && !crate::library_sync::recommendation_conflict_paused(
                loc,
                &record.skill,
                &record.variant,
            ) {
            library_skill
                .and_then(|library_skill| {
                    library_skill
                        .variants
                        .iter()
                        .find(|variant| variant.name == record.variant)
                })
                .and_then(|variant| effective_recommendation(variant))
                .filter(|recommended| recommended.revision != record.revision)
                .map(|recommended| {
                    let block = follow_update_block(
                        loc,
                        &record,
                        &record.target,
                        &record.target_name,
                        &recommended.revision,
                    );
                    UpdateSuggestion {
                        skill: record.skill.clone(),
                        target: record.target.clone(),
                        target_name: record.target_name.clone(),
                        agent_id: record.agent_id.clone(),
                        path: record.path.clone(),
                        from_version: record.version.clone(),
                        from_revision: record.revision.clone(),
                        version: recommended.version,
                        revision: recommended.revision,
                        status: if block.is_some() { "blocked" } else { "ready" }.to_string(),
                        reason: block.map(|block| block.reason),
                    }
                })
        } else {
            None
        };
        if let Some(update_suggestion) = update_suggestion {
            update_suggestions.push(update_suggestion);
        }
        installs.push(InstallRecordView { record, hints });
    }
    Ok(InstallListing {
        harnesses: harness_views,
        installs,
        update_suggestions,
        local_copies: local.copies,
    })
}
