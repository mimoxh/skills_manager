//! 发现各 Harness 中尚未管理的技能，并把勾选项接管进新版资源库。

use crate::{
    error::{AppError, AppResult},
    harness,
    legacy_migration::{library_initialized, revision_fingerprint, LegacyLocations},
    library_import::{ImportDecision, ImportedSkill},
    library_revisions::has_skill_manifest,
    models::{AgentProfile, AgentType},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessScan {
    pub harnesses: Vec<HarnessScanEntry>,
    pub skills: Vec<HarnessSkill>,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessScanEntry {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub harness_type: String,
    pub skills_path: String,
    pub status: String,
    pub message: Option<String>,
    pub unmanaged: usize,
    pub managed: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessRef {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub harness_type: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessCopy {
    pub harness: String,
    pub harness_name: String,
    pub path: String,
    pub link: Option<String>,
    pub status: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessSkill {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub harnesses: Vec<HarnessRef>,
    pub copies: Vec<HarnessCopy>,
    pub existing_skill: Option<String>,
    pub in_library: Option<LibraryRevisionLocation>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<crate::library_import::DependencyDir>,
    pub selected: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRevisionLocation {
    pub skill: String,
    pub variant: String,
    pub version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverOutcome {
    pub imported: Vec<TakeoverImported>,
    pub pending: Vec<TakeoverPending>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverImported {
    pub id: String,
    pub name: String,
    pub status: String,
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
    pub new_skill: bool,
    pub decision: Option<String>,
    pub copies: Vec<TakeoverImportedCopy>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverImportedCopy {
    pub harness: String,
    pub harness_name: String,
    pub path: String,
    pub status: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverPending {
    pub id: String,
    pub name: String,
    pub existing_skill: String,
    pub options: Vec<String>,
    pub compare_source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverRecord {
    pub harness: String,
    pub harness_name: String,
    pub harness_type: String,
    pub path: String,
    pub fingerprint: String,
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub revision: String,
    pub taken_over_at: String,
    pub status: String,
    pub registered_at: Option<String>,
}

impl TakeoverRecord {
    /// 是否在等用户登记。链接永远登记不了：以前写成待登记的，也按外部链接只读显示。
    pub(crate) fn awaits_registration(&self) -> bool {
        self.status == "pending" && !is_link(Path::new(&self.path))
    }
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TakeoverRegistry {
    format_version: u32,
    copies: Vec<TakeoverRecord>,
}

fn registry_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("harness-takeovers.json")
}

fn read_registry(loc: &LegacyLocations) -> AppResult<Vec<TakeoverRecord>> {
    let path = registry_path(loc);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| AppError::Message(format!("接管登记表不可读：{error}")))?;
    let registry: TakeoverRegistry = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("接管登记表无法解析：{error}")))?;
    if registry.format_version != 1 {
        return Err(AppError::Message(format!(
            "接管登记表格式版本不受支持：{}",
            registry.format_version
        )));
    }
    Ok(registry.copies)
}

fn write_registry(loc: &LegacyLocations, copies: Vec<TakeoverRecord>) -> AppResult<()> {
    fs::create_dir_all(&loc.data_dir)?;
    let registry = TakeoverRegistry {
        format_version: 1,
        copies,
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = loc
        .data_dir
        .join(format!(".harness-takeovers.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_string_pretty(&registry)?)
        .map_err(AppError::from)
        .and_then(|()| fs::rename(&temporary, registry_path(loc)).map_err(AppError::from));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// 列出待确认/已登记的接管记录；文件不存在时为空列表。
pub fn list_takeovers(loc: &LegacyLocations) -> AppResult<Vec<TakeoverRecord>> {
    read_registry(loc)
}

/// 分发预览确认后登记接管副本；只有指纹仍与接管时一致才允许登记。
pub fn confirm_registration(
    loc: &LegacyLocations,
    harness_id: &str,
    path: &str,
) -> AppResult<TakeoverRecord> {
    let mut copies = read_registry(loc)?;
    let Some(index) = copies.iter().position(|record| {
        record.harness == harness_id && record.path == path && record.status == "pending"
    }) else {
        return Err(AppError::Message("没有待确认的接管记录".to_string()));
    };
    let actual = revision_fingerprint(Path::new(path))?;
    if actual != copies[index].fingerprint {
        return Err(AppError::Message(format!(
            "副本 {path} 内容在接管后已变化，未登记为本程序管理"
        )));
    }
    copies[index].status = "registered".to_string();
    copies[index].registered_at = Some(chrono::Utc::now().to_rfc3339());
    let record = copies[index].clone();
    write_registry(loc, copies)?;
    Ok(record)
}

/// 安装记录没写成时把登记退回待确认，避免只登记了一半。
pub(crate) fn undo_registration(
    loc: &LegacyLocations,
    harness_id: &str,
    path: &str,
) -> AppResult<()> {
    let mut copies = read_registry(loc)?;
    for record in copies.iter_mut().filter(|record| {
        record.harness == harness_id && record.path == path && record.status == "registered"
    }) {
        record.status = "pending".to_string();
        record.registered_at = None;
    }
    write_registry(loc, copies)
}

/// 副本由本程序卸载后不再算已接管；之后手工放回的内容按未管理处理。
pub(crate) fn forget_registration(
    loc: &LegacyLocations,
    harness_id: &str,
    path: &str,
) -> AppResult<()> {
    let mut copies = read_registry(loc)?;
    let before = copies.len();
    copies.retain(|record| {
        !(record.harness == harness_id && record.path == path && record.status == "registered")
    });
    if copies.len() == before {
        return Ok(());
    }
    write_registry(loc, copies)
}

/// 之后的更新和卸载都按「技能目录/Skill 名称」操作，链接会写穿到别处；这两种副本不接管。
pub(crate) fn cannot_manage_reason(skills_path: &Path, skill: &str, path: &Path) -> Option<String> {
    if is_link(path) {
        return Some(format!(
            "未接管：{} 是链接，指向别处的内容；原件和链接保持不变",
            path.display()
        ));
    }
    let named = path.file_name().is_some_and(|name| name == skill)
        && path
            .parent()
            .is_some_and(|parent| same_path(parent, skills_path));
    (!named).then(|| {
        format!(
            "未接管：{} 的目录名与 Skill 名称「{skill}」不一致；原件保持不变。改成同名目录后可重新扫描接管",
            path.display()
        )
    })
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn canonical_or_original(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn path_within(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

fn is_hub_or_library_link(loc: &LegacyLocations, canonical: &Path) -> bool {
    let hub = canonical_or_original(&loc.hub_dir);
    let library = canonical_or_original(&loc.data_dir.join("library"));
    path_within(canonical, &hub) || path_within(canonical, &library)
}

fn harness_type_text(agent_type: &AgentType) -> String {
    agent_type.as_str().to_string()
}

fn excluded_harness(loc: &LegacyLocations, agent: &AgentProfile) -> bool {
    agent.agent_type == AgentType::Universal
        || harness::is_read_only(&agent.agent_type)
        || crate::util::is_universal_skills_path(&agent.skills_path)
        || crate::util::is_legacy_universal_skills_path(&agent.skills_path)
        || same_path(Path::new(&agent.skills_path), &loc.hub_dir)
}

fn collect_harnesses(
    loc: &LegacyLocations,
) -> AppResult<(Vec<AgentProfile>, Vec<HarnessScanEntry>)> {
    let store = crate::store::AppStore::with_data_dir(loc.data_dir.clone())?;
    let saved = store.list_agents()?;
    let hidden = store.hidden_agent_ids()?;
    let mut by_id: BTreeMap<String, AgentProfile> = BTreeMap::new();
    for agent in &saved {
        if !excluded_harness(loc, agent) && !hidden.contains(&agent.id) {
            by_id.insert(agent.id.clone(), agent.clone());
        }
    }

    let mut unreadable = Vec::new();
    for location in harness::current_preset_locations() {
        if harness::is_read_only(&location.agent_type) {
            continue;
        }
        let detection = harness::detect(&location);
        if let Some(error) = detection.error {
            let skills_path = location
                .skills_path
                .as_ref()
                .map(|path| path.to_string_lossy().to_string());
            let id = skills_path
                .as_deref()
                .and_then(|path| harness::preset_agent_id(&location.agent_type, path, None))
                .unwrap_or_else(|| location.agent_type.as_str().to_string());
            if hidden.contains(&id) {
                continue;
            }
            unreadable.push(HarnessScanEntry {
                id,
                name: location
                    .agent_type
                    .default_name()
                    .unwrap_or(location.agent_type.as_str())
                    .to_string(),
                harness_type: harness_type_text(&location.agent_type),
                skills_path: skills_path.unwrap_or_default(),
                status: "unreadable".to_string(),
                message: Some(error),
                unmanaged: 0,
                managed: 0,
            });
            continue;
        }
        for agent in detection.profiles {
            if excluded_harness(loc, &agent)
                || hidden.contains(&agent.id)
                || crate::custom_harness::is_already_saved(&agent, &saved)
            {
                continue;
            }
            by_id.entry(agent.id.clone()).or_insert(agent);
        }
    }
    let mut agents: Vec<AgentProfile> = by_id.into_values().collect();
    // 共享目录不属于哪一个工具：单独算一处，接管后对所有读取它的工具生效。
    if let Some(row) = crate::library_install::local_harnesses(loc)
        .into_iter()
        .find(|row| row.is_shared_root() && Path::new(&row.skills_path).is_dir())
    {
        agents.push(AgentProfile {
            id: row.agent_id,
            name: row.target_name,
            agent_type: AgentType::Shared,
            skills_path: row.skills_path,
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: false,
        });
    }
    Ok((agents, unreadable))
}

/// 一个工具自己的全部技能目录：主目录在前，其余是它也会读取的自有目录。
fn own_roots(agent: &AgentProfile, locations: &[harness::PresetLocation]) -> Vec<PathBuf> {
    let main = PathBuf::from(&agent.skills_path);
    let location = locations
        .iter()
        .find(|location| location.agent_type == agent.agent_type);
    let mut roots = vec![main.clone()];
    if agent.agent_type != AgentType::Shared {
        roots.extend(
            harness::read_roots_for(agent, location)
                .into_iter()
                .filter(|root| root.kind == harness::RootKind::Own)
                .map(|root| root.path)
                .filter(|path| !same_path(path, &main) && path.is_dir()),
        );
    }
    roots
}

#[derive(Clone)]
struct CopyFact {
    harness: AgentProfile,
    path: PathBuf,
    link: Option<String>,
    fingerprint: String,
    name: String,
    version: Option<String>,
    description: Option<String>,
    status: String,
}

fn managed_by_state(
    managed_targets: &[crate::store::ManagedTargetRecord],
    harness_id: &str,
    path: &Path,
) -> AppResult<bool> {
    for record in managed_targets {
        if record.agent_id != harness_id
            || record.method == "link"
            || !same_path(Path::new(&record.target_path), path)
        {
            continue;
        }
        if crate::hash::hash_dir(path).ok().as_deref() == Some(record.fingerprint.as_str()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn scan_harness_copies(
    loc: &LegacyLocations,
    agent: &AgentProfile,
    root: &Path,
    registry: &[TakeoverRecord],
    managed_targets: &[crate::store::ManagedTargetRecord],
    install_records: &[crate::library_install::InstallRecord],
    warnings: &mut Vec<String>,
) -> AppResult<(Vec<CopyFact>, usize)> {
    let mut copies = Vec::new();
    let mut managed = 0usize;
    let entries = fs::read_dir(root)?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_link = metadata.file_type().is_symlink();
        if !metadata.is_dir() && !is_link {
            continue;
        }

        let mut link = None;
        if is_link {
            link = fs::read_link(&path)
                .ok()
                .map(|target| target.to_string_lossy().to_string());
            let canonical = match fs::canonicalize(&path) {
                Ok(canonical) => canonical,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    warnings.push(format!("{} 无法读取，已跳过：{}", path.display(), error));
                    continue;
                }
            };
            if let Some(root) = crate::isolation::root() {
                if let Ok(isolation_root) = fs::canonicalize(root) {
                    if !canonical.starts_with(isolation_root) {
                        warnings.push(format!("{} 指向隔离根目录之外，未读取", path.display()));
                        continue;
                    }
                }
            }
            if is_hub_or_library_link(loc, &canonical) {
                managed += 1;
                continue;
            }
            if !path.is_dir() {
                continue;
            }
        }
        if !has_skill_manifest(&path) {
            continue;
        }
        // 内置维护 Skill 由本程序单独管理，不接管入库。
        if crate::maintenance_skills::is_reserved_dir(&path) {
            managed += 1;
            continue;
        }

        let fingerprint = match revision_fingerprint(&path) {
            Ok(fingerprint) => fingerprint,
            Err(error) => {
                warnings.push(format!("{} 无法读取，已跳过：{}", path.display(), error));
                continue;
            }
        };
        if managed_by_state(managed_targets, &agent.id, &path)? {
            managed += 1;
            continue;
        }
        if registry.iter().any(|record| {
            record.harness == agent.id
                && record.path == path.to_string_lossy()
                && record.status == "registered"
                && record.fingerprint == fingerprint
        }) {
            managed += 1;
            continue;
        }
        if install_records.iter().any(|record| {
            record.agent_id == agent.id
                && same_path(Path::new(&record.path), &path)
                && record.fingerprint == fingerprint
        }) {
            managed += 1;
            continue;
        }

        let (name, version, description, _) =
            crate::skill_scan::read_agent_skill_info(&path, false);
        let status = if registry.iter().any(|record| {
            record.harness == agent.id
                && record.path == path.to_string_lossy()
                && record.status != "registered"
                && record.fingerprint == fingerprint
        }) {
            // 内容已经入库；链接只读显示，没有下一步。
            if is_link {
                "externalLink"
            } else {
                "pendingConfirmation"
            }
        } else {
            "unmanaged"
        };
        copies.push(CopyFact {
            harness: agent.clone(),
            path,
            link,
            fingerprint,
            name,
            version,
            description,
            status: status.to_string(),
        });
    }
    Ok((copies, managed))
}

fn find_in_library(
    index: &crate::library::LibraryIndex,
    revision: &str,
) -> Option<LibraryRevisionLocation> {
    for skill in &index.skills {
        for variant in &skill.variants {
            for version in &variant.versions {
                if version
                    .revisions
                    .iter()
                    .any(|entry| entry.revision == revision)
                {
                    return Some(LibraryRevisionLocation {
                        skill: skill.name.clone(),
                        variant: variant.name.clone(),
                        version: version.version.clone(),
                    });
                }
            }
        }
    }
    None
}

/// 只读扫描全部已保存与预设识别到的 Harness，按修订指纹合并同一技能。
pub fn scan_harness(loc: &LegacyLocations) -> AppResult<HarnessScan> {
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let index = crate::library_revisions::read_index(loc)?;
    let store = crate::store::AppStore::with_data_dir(loc.data_dir.clone())?;
    let managed_targets = store.list_managed_targets()?;
    let registry = read_registry(loc)?;
    let install_records = crate::library_install::install_records(loc)?;
    let (agents, unreadable) = collect_harnesses(loc)?;
    let mut warnings = Vec::new();
    let mut entries = unreadable;
    let mut facts = Vec::new();
    let locations = harness::current_preset_locations();

    for agent in agents {
        let root = Path::new(&agent.skills_path);
        let (status, message, copies, managed) = match fs::symlink_metadata(root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ("missing", None, Vec::new(), 0)
            }
            Err(error) => (
                "unreadable",
                Some(format!("无法检查技能目录 {}: {}", root.display(), error)),
                Vec::new(),
                0,
            ),
            Ok(_) => {
                let scanned = own_roots(&agent, &locations).iter().try_fold(
                    (Vec::new(), 0),
                    |(mut all, known), root| {
                        let (copies, managed) = scan_harness_copies(
                            loc,
                            &agent,
                            root,
                            &registry,
                            &managed_targets,
                            &install_records,
                            &mut warnings,
                        )?;
                        all.extend(copies);
                        Ok::<_, AppError>((all, known + managed))
                    },
                );
                match scanned {
                    Ok((copies, managed)) => ("ok", None, copies, managed),
                    Err(error) => (
                        "unreadable",
                        Some(format!("无法读取技能目录 {}: {}", root.display(), error)),
                        Vec::new(),
                        0,
                    ),
                }
            }
        };
        let unmanaged = copies
            .iter()
            .filter(|copy| copy.status != "externalLink")
            .count();
        facts.extend(copies);
        entries.push(HarnessScanEntry {
            id: agent.id.clone(),
            name: agent.name.clone(),
            harness_type: harness_type_text(&agent.agent_type),
            skills_path: agent.skills_path.clone(),
            status: status.to_string(),
            message,
            unmanaged,
            managed,
        });
    }

    let mut groups: BTreeMap<String, Vec<CopyFact>> = BTreeMap::new();
    for fact in facts {
        groups
            .entry(fact.fingerprint.clone())
            .or_default()
            .push(fact);
    }
    let mut skills = Vec::new();
    for (revision, mut copies) in groups {
        copies.sort_by(|a, b| {
            a.harness
                .name
                .cmp(&b.harness.name)
                .then_with(|| a.path.cmp(&b.path))
        });
        let first = copies[0].clone();
        let mut harnesses: Vec<HarnessRef> = copies
            .iter()
            .map(|copy| HarnessRef {
                id: copy.harness.id.clone(),
                name: copy.harness.name.clone(),
                harness_type: harness_type_text(&copy.harness.agent_type),
            })
            .collect();
        let mut seen = BTreeSet::new();
        harnesses.retain(|harness| seen.insert(harness.id.clone()));
        harnesses.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        let normalized = crate::util::normalize_title(&first.name);
        let existing_skill = index
            .skills
            .iter()
            .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
            .map(|skill| skill.name.clone());
        let hex = revision.strip_prefix("sha256:").unwrap_or(&revision);
        let dependencies = crate::library_import::dependency_dirs(&first.path);
        skills.push(HarnessSkill {
            id: hex[..hex.len().min(12)].to_string(),
            in_library: find_in_library(&index, &revision),
            revision,
            name: first.name,
            description: first.description,
            version: first.version,
            harnesses,
            copies: copies
                .into_iter()
                .map(|copy| HarnessCopy {
                    harness: copy.harness.id.clone(),
                    harness_name: copy.harness.name.clone(),
                    path: copy.path.to_string_lossy().to_string(),
                    link: copy.link,
                    status: copy.status,
                })
                .collect(),
            existing_skill,
            dependencies,
            selected: false,
        });
    }
    skills.sort_by(|a, b| {
        crate::util::normalize_title(&a.name)
            .cmp(&crate::util::normalize_title(&b.name))
            .then_with(|| a.revision.cmp(&b.revision))
    });
    entries.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.skills_path.cmp(&b.skills_path))
    });
    warnings.sort();
    warnings.dedup();
    Ok(HarnessScan {
        harnesses: entries,
        skills,
        warnings,
    })
}

fn matches_skill_id(skill: &HarnessSkill, id: &str) -> bool {
    skill.id == id || skill.revision == id
}

fn resolve_selected<'a>(
    scan: &'a HarnessScan,
    selected: &[String],
) -> AppResult<Vec<&'a HarnessSkill>> {
    if selected.is_empty() {
        return Err(AppError::Message(
            "未勾选任何技能，未接管任何内容；先用 harness-scan 查看扫描结果".to_string(),
        ));
    }
    let mut resolved = Vec::new();
    let mut unknown = Vec::new();
    let mut seen = BTreeSet::new();
    for id in selected {
        if let Some(skill) = scan.skills.iter().find(|skill| matches_skill_id(skill, id)) {
            if seen.insert(skill.revision.clone()) {
                resolved.push(skill);
            }
        } else {
            unknown.push(id.clone());
        }
    }
    if !unknown.is_empty() {
        return Err(AppError::Message(format!(
            "勾选 id 不在扫描结果中：{}；可选 id：{}；资源库未改动",
            unknown.join("、"),
            scan.skills
                .iter()
                .map(|skill| skill.id.as_str())
                .collect::<Vec<_>>()
                .join("、")
        )));
    }
    resolved.sort_by(|a, b| {
        crate::util::normalize_title(&a.name)
            .cmp(&crate::util::normalize_title(&b.name))
            .then_with(|| a.revision.cmp(&b.revision))
    });
    Ok(resolved)
}

fn decision_error(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("--decide 无效：{reason}；资源库未改动"))
}

fn validate_takeover(
    scan: &HarnessScan,
    chosen: &[&HarnessSkill],
    decisions: &[ImportDecision],
) -> AppResult<BTreeMap<String, ImportDecision>> {
    let mut keyed = BTreeMap::new();
    for decision in decisions {
        let Some(skill) = scan
            .skills
            .iter()
            .find(|skill| matches_skill_id(skill, &decision.path))
        else {
            return Err(decision_error(format!(
                "id {} 不在扫描结果中",
                decision.path
            )));
        };
        if keyed
            .insert(skill.revision.clone(), decision.clone())
            .is_some()
        {
            return Err(decision_error(format!(
                "id {} 重复指定处理方式",
                decision.path
            )));
        }
        if !chosen
            .iter()
            .any(|selected| selected.revision == skill.revision)
        {
            return Err(decision_error(format!(
                "id {} 未用 --select 勾选",
                decision.path
            )));
        }
        if skill.existing_skill.is_none() {
            return Err(decision_error(format!(
                "id {} 在资源库中没有同名 Skill",
                decision.path
            )));
        }
        if let Some(name) = &decision.name {
            if name.trim().is_empty() || name.chars().any(|ch| ch.is_control()) {
                return Err(decision_error(format!("名称为空或含控制字符：{name:?}")));
            }
        }
    }

    let mut new_names: BTreeMap<String, &str> = BTreeMap::new();
    for skill in chosen {
        if skill.existing_skill.is_some() {
            continue;
        }
        let normalized = crate::util::normalize_title(&skill.name);
        if let Some(previous) = new_names.insert(normalized, &skill.id) {
            return Err(AppError::Message(format!(
                "勾选项之间存在规范化同名 Skill「{}」（{}、{}），未做任何改动；请分两次接管",
                skill.name, previous, skill.id
            )));
        }
    }
    Ok(keyed)
}

fn imported_copy_rows(skill: &HarnessSkill) -> Vec<TakeoverImportedCopy> {
    skill
        .copies
        .iter()
        .map(|copy| TakeoverImportedCopy {
            harness: copy.harness.clone(),
            harness_name: copy.harness_name.clone(),
            path: copy.path.clone(),
            status: if copy.link.is_some() {
                "externalLink"
            } else {
                "pendingConfirmation"
            }
            .to_string(),
        })
        .collect()
}

fn record_takeover(
    loc: &LegacyLocations,
    skill: &HarnessSkill,
    item: &ImportedSkill,
) -> AppResult<()> {
    let mut records = read_registry(loc)?;
    let now = chrono::Utc::now().to_rfc3339();
    for copy in &skill.copies {
        records.retain(|record| !(record.harness == copy.harness && record.path == copy.path));
        let harness_type = skill
            .harnesses
            .iter()
            .find(|harness| harness.id == copy.harness)
            .map(|harness| harness.harness_type.clone())
            .unwrap_or_default();
        records.push(TakeoverRecord {
            harness: copy.harness.clone(),
            harness_name: copy.harness_name.clone(),
            harness_type,
            path: copy.path.clone(),
            fingerprint: skill.revision.clone(),
            skill: item.outcome.skill.clone(),
            variant: item.outcome.variant.clone(),
            version: item.outcome.version.clone(),
            revision: item.outcome.revision.clone(),
            taken_over_at: now.clone(),
            // 链接登记不了，写成待登记只会让人误以为还差一步。
            status: if copy.link.is_some() {
                "linked"
            } else {
                "pending"
            }
            .to_string(),
            registered_at: None,
        });
    }
    write_registry(loc, records)
}

/// 把勾选的扫描项接收入库；Harness 原件一律只读。
pub fn take_over(
    loc: &LegacyLocations,
    selected: &[String],
    decisions: &[ImportDecision],
) -> AppResult<TakeoverOutcome> {
    let scan = scan_harness(loc)?;
    let chosen = resolve_selected(&scan, selected)?;
    let decisions = validate_takeover(&scan, &chosen, decisions)?;
    let mut imported = Vec::new();
    let mut pending = Vec::new();

    for skill in chosen {
        let Some(first_copy) = skill.copies.first() else {
            continue;
        };
        let decision = decisions
            .get(&skill.revision)
            .map(|decision| ImportDecision {
                path: ".".to_string(),
                choice: decision.choice,
                name: decision.name.clone(),
            });
        let decision_slice: &[ImportDecision] = decision.as_slice();
        let outcome = crate::library_import::import_selected(
            loc,
            &first_copy.path,
            &[".".to_string()],
            decision_slice,
        )?;
        for item in &outcome.imported {
            record_takeover(loc, skill, item)?;
            imported.push(TakeoverImported {
                id: skill.id.clone(),
                name: skill.name.clone(),
                status: item.outcome.status.clone(),
                skill: item.outcome.skill.clone(),
                variant: item.outcome.variant.clone(),
                version: item.outcome.version.clone(),
                version_inferred: item.outcome.version_inferred,
                revision: item.outcome.revision.clone(),
                new_skill: item.outcome.new_skill,
                decision: item.decision.clone(),
                copies: imported_copy_rows(skill),
            });
        }
        for item in &outcome.pending {
            pending.push(TakeoverPending {
                id: skill.id.clone(),
                name: skill.name.clone(),
                existing_skill: item.existing_skill.clone(),
                options: item.options.clone(),
                compare_source: first_copy.path.clone(),
            });
        }
    }
    Ok(TakeoverOutcome { imported, pending })
}
