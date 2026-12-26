//! 工单 16：按本机 Harness 匹配资源库变体，并把所选修订独立安装到本机。

use crate::{
    adapter::AgentAdapter,
    error::{AppError, AppResult},
    harness::{Access, InstallStrategy, ReadRoot, RootKind},
    isolation,
    legacy_migration::{library_initialized, LegacyLocations},
    library::LibraryVariant,
    library_recommend::effective_recommendation,
    library_revisions::read_index,
    local_copies::Check,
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
    /// 改的是多个工具共同读取的 `~/.agents/skills`。
    #[serde(default)]
    pub shared_root: bool,
    /// 会读到这个目录的全部工具；只有一个时不列。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected: Vec<AffectedHarness>,
}

/// 改动一个目录会影响到的工具；隐藏的也照样读取，所以同样列出。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AffectedHarness {
    pub target: String,
    pub target_name: String,
    pub agent_id: String,
    pub hidden: bool,
}

impl InstallItem {
    /// 还没有定下任何内容的一项。
    pub(crate) fn empty(target: &str) -> Self {
        Self {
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
            shared_root: false,
            affected: Vec::new(),
        }
    }

    /// 定下写到哪个目录，以及会影响谁；已有安装时以记录里的位置为准。
    pub(crate) fn set_place(&mut self, place: &LocalHarness, record: Option<&InstallRecord>) {
        let recorded = record
            .and_then(|record| Path::new(&record.path).parent())
            .filter(|parent| !same_dir(parent, Path::new(&place.skills_path)));
        self.agent_id = Some(
            record
                .map_or(&place.agent_id, |record| &record.agent_id)
                .clone(),
        );
        self.skills_path = Some(match recorded {
            Some(parent) => parent.to_string_lossy().to_string(),
            None => place.skills_path.clone(),
        });
        if recorded.is_none() {
            self.shared_root = place.in_shared_root;
            if place.readers.len() > 1 {
                self.affected = place.readers.clone();
            }
        }
    }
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
    /// 装进共享目录时，是为哪些工具装的；更新要对它们都验证通过。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requested_by: Vec<String>,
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
    /// 所在目录，对应 `roots` 里的一行；目录不在清单里时没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_id: Option<String>,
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
    /// 能不能写入；内置引擎与隔离目录只读。
    pub writable: bool,
    /// 彼此隔离的私有目录，不计入全局计数。
    pub isolated: bool,
    /// 新安装会写到哪里；不能写入时没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_root: Option<String>,
    pub install_strategy: InstallStrategy,
    pub read_roots: Vec<crate::local_copies::ReadRootView>,
    pub counts: crate::local_copies::Counts,
    /// `counts.total` 数的就是这些位置，按优先级排列。
    pub skills: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<HarnessWarning>,
    /// 技能目录读不出来的原因；这时不能断定里面有没有装过。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessWarning {
    pub kind: String,
    pub path: String,
    pub message: String,
}

/// 识别到了应用、但没有可用技能目录时的只读提示。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessNotice {
    pub target: String,
    pub target_name: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallListing {
    pub harnesses: Vec<InstallHarness>,
    /// 全部技能目录；每个只出现一次，各工具按优先级引用。
    pub roots: Vec<crate::local_copies::SkillRootView>,
    pub notices: Vec<HarnessNotice>,
    pub installs: Vec<InstallRecordView>,
    pub update_suggestions: Vec<UpdateSuggestion>,
    /// 已在 Harness 目录里、但没有安装记录的副本。
    pub local_copies: Vec<crate::local_copies::LocalCopy>,
    /// 系统内置、应用内置、隔离目录与别家目录里的：只供查看，不计入未登记。
    pub readonly_copies: Vec<crate::local_copies::LocalCopy>,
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
    pub(crate) strategy: InstallStrategy,
    pub(crate) reads: Vec<ReadRoot>,
    pub(crate) misplaced: Vec<PathBuf>,
    /// 会读到 `skills_path` 的全部工具，含已隐藏的。
    pub(crate) readers: Vec<AffectedHarness>,
    pub(crate) in_shared_root: bool,
}

impl LocalHarness {
    pub(crate) fn is_shared_root(&self) -> bool {
        self.agent_type == AgentType::Shared
    }

    /// 新安装会写到的那个目录是不是共享目录。
    fn installs_to_shared(&self) -> bool {
        self.strategy == InstallStrategy::Shared
    }
}

/// 两个目录是否同一处；都存在时看真实位置，写法可以不同。
fn same_dir(left: &Path, right: &Path) -> bool {
    crate::custom_harness::same_skills_path(&left.to_string_lossy(), &right.to_string_lossy())
}

/// 一次安装或变更落在哪个目录：读共享目录的工具用共享目录，除非它自己的目录里已有一份。
pub(crate) fn place_for<'a>(
    harnesses: &'a [LocalHarness],
    harness: &'a LocalHarness,
    installs: &[InstallRecord],
    skill: &str,
) -> &'a LocalHarness {
    let own_record = installs
        .iter()
        .any(|record| record.skill == skill && record.agent_id == harness.agent_id);
    if own_record || !harness.installs_to_shared() {
        return harness;
    }
    harnesses
        .iter()
        .find(|row| row.is_shared_root())
        .filter(|shared| !has_own_copy(harness, shared, skill))
        .unwrap_or(harness)
}

/// 它自己的目录里已有另一份同名内容：这个工具只会用那一份，不能绕过它装到共享目录。
/// 只是一条指向共享目录的链接时不算另一份。
fn has_own_copy(harness: &LocalHarness, shared: &LocalHarness, skill: &str) -> bool {
    let dir = sanitize_component(skill);
    let own = Path::new(&harness.skills_path).join(&dir);
    if fs::symlink_metadata(&own).is_err() {
        return false;
    }
    match (
        fs::canonicalize(own),
        fs::canonicalize(Path::new(&shared.skills_path).join(dir)),
    ) {
        (Ok(own), Ok(shared)) => own != shared,
        _ => true,
    }
}

/// 某个落点上已有的安装记录；同一目录经别的写法登记过也算。
pub(crate) fn record_at<'a>(
    installs: &'a [InstallRecord],
    skill: &str,
    place: &LocalHarness,
) -> Option<&'a InstallRecord> {
    let of_skill = || installs.iter().filter(|record| record.skill == skill);
    of_skill()
        .find(|record| record.agent_id == place.agent_id)
        .or_else(|| {
            of_skill().find(|record| {
                Path::new(&record.path)
                    .parent()
                    .is_some_and(|parent| same_dir(parent, Path::new(&place.skills_path)))
            })
        })
}

/// 记录是否对这个目标生效：装在它自己名下，或装在它会用的共享目录里。
pub(crate) fn record_covers(
    harnesses: &[LocalHarness],
    record: &InstallRecord,
    target: &str,
) -> bool {
    record.target == target
        || (record.target == AgentType::Shared.as_str()
            && harnesses
                .iter()
                .any(|harness| harness.target == target && harness.installs_to_shared()))
}

/// 按目标找记录：先找它自己名下的，再找共享目录里的。
pub(crate) fn record_for_target(
    loc: &LegacyLocations,
    installs: &[InstallRecord],
    skill: &str,
    target: &str,
) -> Option<InstallRecord> {
    let of_skill = || installs.iter().filter(|record| record.skill == skill);
    of_skill()
        .find(|record| record.target == target)
        .or_else(|| {
            let harnesses = local_harnesses(loc);
            of_skill().find(|record| record_covers(&harnesses, record, target))
        })
        .cloned()
}

/// 修订能否装到这个目标。共享目录要对当初要求安装的每个工具都验证通过；
/// 没有这个信息时（登记来的），至少对其中一个读取它的工具验证通过。
pub(crate) fn distributable_for(
    loc: &LegacyLocations,
    harnesses: &[LocalHarness],
    record: Option<&InstallRecord>,
    revision: &str,
    target: &str,
    check: &Check,
) -> bool {
    let passed = |target: &str| check.distributable_to(loc, revision, target);
    let shared = AgentType::Shared.as_str();
    if let Some(record) = record.filter(|record| record.target == shared) {
        if !record.requested_by.is_empty() {
            return record.requested_by.iter().all(|target| passed(target));
        }
    }
    if target != shared {
        return passed(target);
    }
    harnesses
        .iter()
        .filter(|row| row.is_shared_root())
        .flat_map(|row| &row.readers)
        .any(|reader| passed(&reader.target))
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
        AgentType::Universal | AgentType::Shared => None,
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
    // 指向共享目录的旧条目不是单独的工具，各处一律不列。
    state
        .get("agents")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value::<AgentProfile>(value.clone()).ok())
        .filter(|agent| {
            !crate::util::is_legacy_universal_skills_path(&agent.skills_path)
                && (agent.agent_type != AgentType::Custom
                    || !crate::harness::is_shared_skills_path(&agent.skills_path))
        })
        .collect()
}

/// 本机 Harness = state.json 配置 ∪ 内置适配器现场检测；按 id 去重，排除 Universal 与已隐藏的。
/// 有工具读取、或目录已存在时，末尾另有一行共享目录。
pub(crate) fn local_harnesses(loc: &LegacyLocations) -> Vec<LocalHarness> {
    let (mut visible, hidden) = split_harnesses(loc);
    if let Some(path) = crate::harness::shared_skills_path() {
        // 会读它的工具全部隐藏时，和它们一起不参与；一个都没装时仍如实列出已有的目录。
        if visible.iter().any(reads_shared) || (path.is_dir() && !hidden.iter().any(reads_shared)) {
            let skills_path = path.to_string_lossy().to_string();
            visible.push(LocalHarness {
                target: AgentType::Shared.as_str().to_string(),
                target_name: target_display_name(AgentType::Shared.as_str()),
                agent_id: format!("{}:{skills_path}", AgentType::Shared.as_str()),
                skills_path,
                agent_type: AgentType::Shared,
                strategy: InstallStrategy::Shared,
                reads: vec![ReadRoot {
                    path,
                    kind: RootKind::Shared,
                    verified: "多个工具共同读取",
                }],
                misplaced: Vec::new(),
                readers: Vec::new(),
                in_shared_root: true,
            });
        }
    }
    let tools: Vec<(LocalHarness, bool)> = visible
        .iter()
        .filter(|row| !row.is_shared_root())
        .map(|row| (row.clone(), false))
        .chain(hidden.into_iter().map(|row| (row, true)))
        .collect();
    let mut keys: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut key = |path: &Path| {
        keys.entry(path.to_path_buf())
            .or_insert_with(|| crate::custom_harness::dir_key(path))
            .clone()
    };
    let shared = crate::harness::shared_skills_path().map(|path| key(&path));
    let tools: Vec<(LocalHarness, bool, Vec<String>)> = tools
        .into_iter()
        .map(|(tool, hidden)| {
            let reads = tool.reads.iter().map(|root| key(&root.path)).collect();
            (tool, hidden, reads)
        })
        .collect();
    for row in &mut visible {
        let path = key(Path::new(&row.skills_path));
        row.in_shared_root = shared.as_ref() == Some(&path);
        row.readers = tools
            .iter()
            .filter(|(_, _, reads)| reads.contains(&path))
            .map(|(tool, hidden, _)| AffectedHarness {
                target: tool.target.clone(),
                target_name: tool.target_name.clone(),
                agent_id: tool.agent_id.clone(),
                hidden: *hidden,
            })
            .collect();
        row.readers
            .sort_by(|a, b| (&a.target_name, &a.agent_id).cmp(&(&b.target_name, &b.agent_id)));
    }
    visible
}

fn reads_shared(row: &LocalHarness) -> bool {
    row.reads.iter().any(|root| root.kind == RootKind::Shared)
}

/// 目标对应的 Harness 只因为被隐藏才不可用时，说明是哪一个、怎样恢复。
pub(crate) fn hidden_reason(loc: &LegacyLocations, target: &str) -> Option<String> {
    let (visible, hidden) = split_harnesses(loc);
    if target == AgentType::Shared.as_str() {
        let harness = hidden.iter().find(|row| reads_shared(row))?;
        return (!visible.iter().any(reads_shared)).then(|| {
            format!(
                "读取共享目录的 Harness 都已隐藏，不参与安装与同步；先在 Harness 页恢复显示其中一个，或运行 unhide-agent \"{}\"",
                harness.agent_id
            )
        });
    }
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
    let locations = crate::harness::current_preset_locations();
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
            let location = locations
                .iter()
                .find(|location| location.agent_type == agent.agent_type);
            Some(LocalHarness {
                strategy: crate::harness::strategy_for(&agent, location),
                reads: crate::harness::read_roots_for(&agent, location),
                misplaced: location
                    .map(|location| location.misplaced.clone())
                    .unwrap_or_default(),
                readers: Vec::new(),
                in_shared_root: false,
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
        .chain([&AgentType::Shared])
        .find(|preset| preset.as_str() == target)
        .and_then(AgentType::default_name)
        .map(str::to_string)
        .unwrap_or_else(|| crate::mcp_spec::target_name(target))
}

pub(crate) fn unsupported_harness(agent_type: &AgentType) -> bool {
    crate::harness::access_of(agent_type) != Access::Writable
}

/// 不能从资源库安装的原因。
pub(crate) fn unsupported_reason(agent_type: &AgentType) -> &'static str {
    crate::harness::read_only_reason(agent_type).unwrap_or("该 Harness 需要专用安装方式，暂不支持")
}

/// 一个目标在本机对应哪个 Harness；没有、重复或不能安装时给出原因。
pub(crate) fn resolve_harness<'a>(
    loc: &LegacyLocations,
    harnesses: &'a [LocalHarness],
    target: &str,
) -> Result<&'a LocalHarness, (Option<&'a LocalHarness>, String)> {
    let matching: Vec<&LocalHarness> = harnesses
        .iter()
        .filter(|harness| harness.target == target)
        .collect();
    let Some(first) = matching.first().copied() else {
        return Err((None, unconfigured_reason(loc, target)));
    };
    if let Some(reason) = crate::harness::read_only_reason(&first.agent_type) {
        return Err((None, reason.to_string()));
    }
    if matching.len() > 1 {
        let ids = matching
            .iter()
            .map(|harness| harness.agent_id.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return Err((
            None,
            format!(
                "本机有多个 {}，请保留一个或稍后再试：{ids}",
                target_display_name(target)
            ),
        ));
    }
    if unsupported_harness(&first.agent_type) {
        return Err((
            Some(first),
            unsupported_reason(&first.agent_type).to_string(),
        ));
    }
    Ok(first)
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
pub(crate) fn record_matches_disk(record: &InstallRecord, check: &Check) -> bool {
    let path = Path::new(&record.path);
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    match record.method.as_str() {
        "copy" => {
            meta.is_dir()
                && !meta.file_type().is_symlink()
                && check
                    .fingerprint(path)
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
                && check
                    .fingerprint(Path::new(link_target))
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
    harnesses: &[LocalHarness],
    record: &InstallRecord,
    target: &str,
    target_name: &str,
    revision: &str,
    check: &Check,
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
        if let Some(local_edit) =
            crate::local_edits::classify_record(loc, &local_state, record, check)
        {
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
    if !record_matches_disk(record, check) {
        return Some(FollowUpdateBlock {
            reason: "已安装目录与安装记录不一致（可能被本机修改），暂不更新".to_string(),
            outside_links: Vec::new(),
        });
    }
    if !distributable_for(loc, harnesses, Some(record), revision, target, check) {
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
    check: &Check,
) -> InstallItem {
    let target_name = target_display_name(target);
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
    let place = place_for(harnesses, harness, &store.installs, &skill.name);
    let recorded = record_at(&store.installs, &skill.name, place);
    item.set_place(place, recorded);

    let specialized = specialized_variants(&skill.variants, target);
    if let Some(record) = recorded {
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
                            harnesses,
                            record,
                            target,
                            &item.target_name,
                            &recommended.revision,
                            check,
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

    if !distributable_for(loc, harnesses, None, &recommended.revision, target, check) {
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

    let path = Path::new(&place.skills_path).join(sanitize_component(&skill.name));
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

/// 放错位置的目录：有内容才提示；只看，不移动也不删除。
fn misplaced_warnings(harness: &LocalHarness) -> Vec<HarnessWarning> {
    harness
        .misplaced
        .iter()
        .filter(|path| contained_in_isolation(path))
        .filter_map(|path| {
            let count = fs::read_dir(path).ok()?.flatten().count();
            (count > 0).then(|| HarnessWarning {
                kind: "misplacedDir".to_string(),
                path: path.to_string_lossy().to_string(),
                message: format!(
                    "{} 里有 {count} 项，但不在 Devin 实际扫描路径里，Devin 读不到；本程序不会移动或删除它们",
                    path.display()
                ),
            })
        })
        .collect()
}

fn notices(loc: &LegacyLocations) -> Vec<HarnessNotice> {
    let saved = state_agents(loc);
    crate::harness::current_preset_locations()
        .iter()
        .filter(|location| {
            !saved
                .iter()
                .any(|agent| agent.agent_type == location.agent_type)
        })
        .filter_map(|location| {
            let message = crate::harness::detect(location).notice?;
            let target = location.agent_type.as_str();
            Some(HarnessNotice {
                target: target.to_string(),
                target_name: target_display_name(target),
                message,
            })
        })
        .collect()
}

fn harness_view(
    harness: &LocalHarness,
    harnesses: &[LocalHarness],
    local: &crate::local_copies::Listing,
) -> InstallHarness {
    let supported = !unsupported_harness(&harness.agent_type);
    let read_only = crate::harness::is_read_only(&harness.agent_type);
    let place = place_for(harnesses, harness, &[], "");
    let read_error = local.read_error(harness);
    let (counts, skills) = local.counts(harness);
    InstallHarness {
        writable: !read_only,
        isolated: crate::harness::access_of(&harness.agent_type) == Access::Isolated,
        install_root: supported.then(|| place.skills_path.clone()),
        install_strategy: harness.strategy,
        read_roots: local.read_roots(harness),
        counts,
        skills,
        warnings: misplaced_warnings(harness),
        target: harness.target.clone(),
        target_name: harness.target_name.clone(),
        agent_id: harness.agent_id.clone(),
        skills_path: harness.skills_path.clone(),
        supported,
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
    let check = Check::shown();
    let local = crate::local_copies::list(loc, &index, &harnesses, &store.installs, skill, &check);
    let mut harness_views: Vec<_> = harnesses
        .iter()
        .filter(|harness| !harness.is_shared_root())
        .map(|harness| harness_view(harness, &harnesses, &local))
        .collect();
    harness_views.sort_by(|a, b| (&a.target, &a.agent_id).cmp(&(&b.target, &b.agent_id)));

    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    let mut installs = Vec::new();
    let mut update_suggestions = Vec::new();
    for record in store.installs {
        if hidden.contains(&record.agent_id)
            || (record.target == AgentType::Shared.as_str()
                && !harnesses.iter().any(LocalHarness::is_shared_root))
        {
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
                        &harnesses,
                        &record,
                        &record.target,
                        &record.target_name,
                        &recommended.revision,
                        &check,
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
        installs.push(InstallRecordView {
            root_id: Path::new(&record.path)
                .parent()
                .and_then(|parent| local.root_id(parent)),
            record,
            hints,
        });
    }
    Ok(InstallListing {
        harnesses: harness_views,
        roots: local.root_views(),
        notices: notices(loc),
        installs,
        update_suggestions,
        local_copies: local.copies,
        readonly_copies: local.readonly,
    })
}
