//! 内置维护 Skill（工单 29）：随程序提供，按 Harness 勾选安装、预览升级。
//!
//! 它们是系统工具：不进资源库，因此没有分类、不同步；安装记录只属于本机。
//! 这里只负责安装、升级与移除，内容本身只引导外部 Agent 使用统一维护操作。

use crate::{
    distribution::{check_preview_id, observed_state},
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, sha256_bytes, LegacyLocations},
    library_install::{contained_in_isolation, local_harnesses, unsupported_harness, LocalHarness},
    local_copies::Check,
    skill_scan::{compare_versions, read_markdown_frontmatter},
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(crate) const FILE: &str = "maintenance-skills.json";
const CONTENTS: [(&str, &str); 5] = [
    (
        "skills-manager-variant",
        include_str!("../maintenance-skills/skills-manager-variant/SKILL.md"),
    ),
    (
        "skills-manager-import",
        include_str!("../maintenance-skills/skills-manager-import/SKILL.md"),
    ),
    (
        "skills-manager-update",
        include_str!("../maintenance-skills/skills-manager-update/SKILL.md"),
    ),
    (
        "skills-manager-classify",
        include_str!("../maintenance-skills/skills-manager-classify/SKILL.md"),
    ),
    (
        "skills-manager-mcp",
        include_str!("../maintenance-skills/skills-manager-mcp/SKILL.md"),
    ),
];

/// 相对路径到内容摘要。
type Files = BTreeMap<String, String>;

struct Builtin {
    name: &'static str,
    /// 换行统一为 LF，不受构建机器的检出设置影响。
    content: String,
    description: String,
    version: String,
}

impl Builtin {
    fn files(&self) -> Files {
        BTreeMap::from([(
            "SKILL.md".to_string(),
            sha256_bytes(self.content.as_bytes()),
        )])
    }
}

fn builtins() -> Vec<Builtin> {
    CONTENTS
        .iter()
        .map(|(name, content)| {
            let content = content.replace("\r\n", "\n");
            let (_, version, description) =
                read_markdown_frontmatter(&content).expect("内置维护 Skill 的元数据");
            Builtin {
                name,
                content,
                description: description.unwrap_or_default(),
                version: version.unwrap_or_default(),
            }
        })
        .collect()
}

/// 内置维护 Skill 占用的名称；这些名称不能进资源库，也不算待接管的 Skill。
pub(crate) fn is_reserved(name: &str) -> bool {
    let name = crate::util::normalize_title(name);
    CONTENTS.iter().any(|(reserved, _)| *reserved == name)
}

pub(crate) fn is_reserved_dir(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| is_reserved(&name.to_string_lossy()))
}

pub(crate) fn reserved_error(name: &str) -> AppError {
    AppError::Message(format!(
        "「{name}」是 Skills Manager 内置的维护 Skill，不进资源库，未做任何改动；安装或升级请用 maintenance-skills-distribute 或桌面的「维护 Skill」"
    ))
}

// ── 安装记录 ──────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub(crate) skill: String,
    pub(crate) target: String,
    pub(crate) target_name: String,
    agent_id: String,
    pub(crate) path: String,
    version: String,
    files: Files,
    installed_at: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Store {
    format_version: u32,
    installs: Vec<Record>,
}

pub(crate) fn records(data_dir: &Path) -> AppResult<Vec<Record>> {
    let path = data_dir.join(FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let store: Store = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("维护 Skill 安装记录无法解析：{error}")))?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "维护 Skill 安装记录的格式版本不受支持：{}",
            store.format_version
        )));
    }
    Ok(store.installs)
}

fn write_records(loc: &LegacyLocations, mut installs: Vec<Record>) -> AppResult<()> {
    crate::library::fail_point("maintenance-skills:record")?;
    installs.sort_by(|a, b| (&a.skill, &a.agent_id).cmp(&(&b.skill, &b.agent_id)));
    let store = Store {
        format_version: 1,
        installs,
    };
    crate::mcp_library::atomic_write_str(
        &loc.data_dir.join(FILE),
        &format!("{}\n", serde_json::to_string_pretty(&store)?),
    )
}

// ── 现场状态 ──────────────────────────────────────────────────────────

struct Observed {
    /// `notInstalled`、`current`、`upgradable`、`newer`、`modified`、`occupied`、`unsupported`。
    status: &'static str,
    version: Option<String>,
    files: Files,
    reason: Option<String>,
}

fn observe(builtin: &Builtin, record: Option<&Record>, path: &Path) -> AppResult<Observed> {
    let absent = Observed {
        status: "notInstalled",
        version: None,
        files: Files::new(),
        reason: None,
    };
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(absent);
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Ok(Observed {
            status: "occupied",
            reason: Some("同名位置是链接或文件，不是本程序安装的，请先自行处理".to_string()),
            ..absent
        });
    }
    let files = crate::local_edits::disk_file_hashes(path)?;
    if files == builtin.files() {
        return Ok(Observed {
            status: "current",
            version: Some(builtin.version.clone()),
            files,
            reason: None,
        });
    }
    let version = record.map(|record| record.version.clone());
    let Some(record) = record.filter(|record| record.path == path.to_string_lossy()) else {
        return Ok(Observed {
            status: "occupied",
            version: None,
            files,
            reason: Some("同名目录已存在，但不是本程序安装的维护 Skill".to_string()),
        });
    };
    if files != record.files {
        return Ok(Observed {
            status: "modified",
            version,
            files,
            reason: Some("安装后在本机改过".to_string()),
        });
    }
    let newer =
        compare_versions(Some(&record.version), Some(&builtin.version)) == Ordering::Greater;
    Ok(Observed {
        status: if newer { "newer" } else { "upgradable" },
        reason: newer.then(|| {
            format!(
                "已安装的 {} 比本程序自带的 {} 新，不会降级",
                record.version, builtin.version
            )
        }),
        version,
        files,
    })
}

/// 每个目标对应的本机 Harness；不支持或有重名时给出原因。
fn harness_problem(harness: &LocalHarness, all: &[LocalHarness]) -> Option<String> {
    if unsupported_harness(&harness.agent_type) {
        return Some("该 Harness 需要专用安装方式，暂不支持".to_string());
    }
    if all
        .iter()
        .filter(|other| other.target == harness.target)
        .count()
        > 1
    {
        return Some(format!("本机有多个 {}，请保留一个", harness.target_name));
    }
    if !contained_in_isolation(Path::new(&harness.skills_path)) {
        return Some("技能目录在隔离根目录之外".to_string());
    }
    None
}

/// 读共享目录的 Harness 装在共享目录里，除非以前已装进它自己的目录。
fn place<'a>(
    harnesses: &'a [LocalHarness],
    harness: &'a LocalHarness,
    records: &[Record],
    skill: &str,
) -> &'a LocalHarness {
    if find_record(records, skill, &harness.agent_id).is_some() {
        return harness;
    }
    crate::library_install::place_for(harnesses, harness, &[], skill)
}

fn find_record<'a>(records: &'a [Record], skill: &str, agent_id: &str) -> Option<&'a Record> {
    records
        .iter()
        .find(|record| record.skill == skill && record.agent_id == agent_id)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceSkillList {
    skills: Vec<MaintenanceSkill>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MaintenanceSkill {
    name: String,
    description: String,
    version: String,
    content: String,
    harnesses: Vec<MaintenanceStatus>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MaintenanceStatus {
    target: String,
    target_name: String,
    path: String,
    status: String,
    installed_version: Option<String>,
    reason: Option<String>,
}

/// 只读：内置维护 Skill 的内容、版本，以及在每个本机 Harness 上的状态。
pub fn list(loc: &LegacyLocations) -> AppResult<MaintenanceSkillList> {
    let records = records(&loc.data_dir)?;
    let harnesses = local_harnesses(loc);
    let skills = builtins()
        .into_iter()
        .map(|builtin| {
            let harnesses = harnesses
                .iter()
                .filter(|harness| !harness.is_shared_root())
                .map(|harness| {
                    let place = place(&harnesses, harness, &records, builtin.name);
                    let path = Path::new(&place.skills_path).join(builtin.name);
                    let observed = match harness_problem(harness, &harnesses) {
                        Some(reason) => Observed {
                            status: "unsupported",
                            version: None,
                            files: Files::new(),
                            reason: Some(reason),
                        },
                        None => observe(
                            &builtin,
                            find_record(&records, builtin.name, &place.agent_id),
                            &path,
                        )?,
                    };
                    Ok(MaintenanceStatus {
                        target: harness.target.clone(),
                        target_name: harness.target_name.clone(),
                        path: path.to_string_lossy().to_string(),
                        status: observed.status.to_string(),
                        installed_version: observed.version,
                        reason: observed.reason,
                    })
                })
                .collect::<AppResult<Vec<_>>>()?;
            Ok(MaintenanceSkill {
                name: builtin.name.to_string(),
                description: builtin.description,
                version: builtin.version,
                content: builtin.content,
                harnesses,
            })
        })
        .collect::<AppResult<Vec<_>>>()?;
    Ok(MaintenanceSkillList { skills })
}

// ── 预览与执行 ────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct MaintenanceRequest {
    /// `<名称>=<目标>`；安装与移除都为空时，预览全部可升级的安装。
    pub targets: Vec<String>,
    pub removes: Vec<String>,
    pub preview_id: Option<String>,
    pub select: Vec<String>,
    pub deselect: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileDiff {
    added: Vec<String>,
    removed: Vec<String>,
    modified: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    skill: String,
    target: String,
    target_name: String,
    agent_id: String,
    path: String,
    /// `install`、`update`、`replace`、`register`、`remove`、`keep`。
    action: &'static str,
    cause: String,
    reason: Option<String>,
    from_version: Option<String>,
    to_version: Option<String>,
    diff: Option<FileDiff>,
    #[serde(skip)]
    remove: bool,
    shared_root: bool,
    /// 会读到同一个目录的全部 Harness；只有一个时不列。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    affected: Vec<crate::library_install::AffectedHarness>,
    selectable: bool,
    default_selected: bool,
    observed: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    succeeded: usize,
    skipped: usize,
    failed: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenancePreview {
    pub(crate) preview_id: String,
    executed: bool,
    items: Vec<Item>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<Summary>,
}

impl MaintenancePreview {
    pub(crate) fn failed(&self) -> usize {
        self.summary.as_ref().map_or(0, |summary| summary.failed)
    }
}

fn parse_pair(loc: &LegacyLocations, value: &str) -> AppResult<(&'static str, String)> {
    let (name, target) = value
        .split_once('=')
        .filter(|(name, target)| !name.trim().is_empty() && !target.trim().is_empty())
        .ok_or_else(|| AppError::Message(format!("需要 <维护 Skill>=<目标>：{value}")))?;
    let wanted = crate::util::normalize_title(name);
    let known = CONTENTS
        .iter()
        .find(|(reserved, _)| *reserved == wanted)
        .map(|(reserved, _)| *reserved)
        .ok_or_else(|| {
            AppError::Message(format!(
                "没有名为「{}」的维护 Skill；可用：{}",
                name.trim(),
                CONTENTS.map(|(reserved, _)| reserved).join("、")
            ))
        })?;
    let target = crate::variant_verification::canonical_target(loc, target.trim())?;
    Ok((known, target))
}

fn diff(old: &Files, new: &Files) -> FileDiff {
    let only = |a: &Files, b: &Files| a.keys().filter(|k| !b.contains_key(*k)).cloned().collect();
    FileDiff {
        added: only(new, old),
        removed: only(old, new),
        modified: new
            .iter()
            .filter(|(path, hash)| old.get(*path).is_some_and(|known| known != *hash))
            .map(|(path, _)| path.clone())
            .collect(),
    }
}

/// 一项的动作、原因、能否勾选、是否默认勾选。
fn decide(
    builtin: &Builtin,
    observed: &Observed,
    recorded: bool,
    remove: bool,
) -> (&'static str, String, bool, bool) {
    let from = observed.version.as_deref().unwrap_or("未知");
    let to = &builtin.version;
    match (remove, observed.status) {
        (false, "notInstalled") => ("install", format!("安装 {to}"), true, true),
        (false, "current") if recorded => ("keep", format!("已是 {to}"), false, false),
        (false, "current") => ("register", format!("已是 {to}，补上安装记录"), true, true),
        (false, "upgradable") => ("update", format!("从 {from} 升级到 {to}"), true, true),
        (false, "modified") => (
            "replace",
            format!("本机改过；勾选后先备份，再换成自带的 {to}"),
            true,
            false,
        ),
        (false, "occupied") if !observed.files.is_empty() => (
            "replace",
            format!("目录里是别的内容；勾选后先备份，再换成自带的 {to}"),
            true,
            false,
        ),
        (true, "current" | "upgradable" | "newer") => {
            ("remove", format!("移除 {from}"), true, false)
        }
        (true, "modified") => (
            "remove",
            "本机改过；勾选后先备份再移除".to_string(),
            true,
            false,
        ),
        (true, "notInstalled") if recorded => (
            "remove",
            "目录已不在，清掉安装记录".to_string(),
            true,
            false,
        ),
        (true, "notInstalled") => ("keep", "没有安装".to_string(), false, false),
        _ => ("keep", "不改动".to_string(), false, false),
    }
}

pub fn preview(
    loc: &LegacyLocations,
    request: &MaintenanceRequest,
) -> AppResult<MaintenancePreview> {
    let records = records(&loc.data_dir)?;
    let harnesses = local_harnesses(loc);
    let builtins = builtins();
    let mut wanted: BTreeMap<(&str, String), bool> = BTreeMap::new();
    for (values, remove) in [(&request.targets, false), (&request.removes, true)] {
        for value in values {
            let pair = parse_pair(loc, value)?;
            if wanted.get(&pair).is_some_and(|known| *known != remove) {
                return Err(AppError::Message(format!(
                    "同一项不能同时出现在 --target 与 --remove 中：{value}"
                )));
            }
            wanted.insert(pair, remove);
        }
    }
    let upgrades_only = wanted.is_empty();
    if upgrades_only {
        for builtin in &builtins {
            for harness in harnesses.iter().filter(|harness| !harness.is_shared_root()) {
                wanted.insert((builtin.name, harness.target.clone()), false);
            }
        }
    }
    // 没有资源库时这些 Skill 无事可做；移除始终允许。
    if !upgrades_only && wanted.values().any(|remove| !remove) && !library_initialized(loc) {
        return Err(crate::distribution::uninitialized_error());
    }

    let mut items: Vec<Item> = Vec::new();
    for ((name, target), remove) in wanted {
        let builtin = builtins
            .iter()
            .find(|builtin| builtin.name == name)
            .expect("已校验的名称");
        let Some(harness) = harnesses.iter().find(|harness| harness.target == target) else {
            return Err(AppError::Message(
                crate::library_install::unconfigured_reason(loc, &target),
            ));
        };
        let place = place(&harnesses, harness, &records, name);
        let path = Path::new(&place.skills_path).join(name);
        let record = find_record(&records, name, &place.agent_id);
        let problem = harness_problem(harness, &harnesses);
        let observed = match &problem {
            Some(reason) => Observed {
                status: "unsupported",
                version: None,
                files: Files::new(),
                reason: Some(reason.clone()),
            },
            None => observe(builtin, record, &path)?,
        };
        if upgrades_only && observed.status != "upgradable" {
            continue;
        }
        let path_text = path.to_string_lossy().to_string();
        let first = items
            .iter()
            .find(|item| item.path == path_text)
            .map(|item| (item.target_name.clone(), item.remove));
        if upgrades_only && first.is_some() {
            continue;
        }
        let (action, cause, selectable, default_selected) = match first {
            // 几个 Harness 共用同一处：只执行一次，要求相反时先说清楚。
            Some((other, removing)) if removing != remove => {
                return Err(AppError::Message(format!(
                    "{other} 与 {} 共用共享目录里的 {name}，不能同时安装和移除",
                    harness.target_name
                )))
            }
            Some((other, _)) => (
                "keep",
                format!("和 {other} 共用共享目录，随那一项一起变更"),
                false,
                false,
            ),
            None => decide(builtin, &observed, record.is_some(), remove),
        };
        let new = if remove {
            Files::new()
        } else {
            builtin.files()
        };
        items.push(Item {
            id: format!("{name}@{target}"),
            skill: name.to_string(),
            target,
            target_name: harness.target_name.clone(),
            agent_id: place.agent_id.clone(),
            path: path_text,
            action,
            cause: format!("{} 中的 {name}：{cause}", place.target_name),
            remove,
            shared_root: place.in_shared_root,
            affected: if place.readers.len() > 1 {
                place.readers.clone()
            } else {
                Vec::new()
            },
            reason: observed.reason,
            from_version: observed.version,
            to_version: (!remove).then(|| builtin.version.clone()),
            diff: selectable.then(|| diff(&observed.files, &new)),
            selectable,
            default_selected,
            observed: observed_state(&path, &Check::Fresh),
            backup: None,
            result: None,
        });
    }
    // 自带内容也算进编号：程序升级后，旧预览不能再确认。
    let contents: Vec<Files> = builtins.iter().map(Builtin::files).collect();
    let preview_id = crate::hash::stable_fingerprint(&(&items, contents))?[..16].to_string();
    Ok(MaintenancePreview {
        preview_id,
        executed: false,
        items,
        summary: None,
    })
}

/// 校验预览编号与勾选项，返回要执行的项。
pub(crate) fn check_confirmation(
    preview: &MaintenancePreview,
    request: &MaintenanceRequest,
) -> AppResult<BTreeSet<String>> {
    check_preview_id(request.preview_id.as_ref(), &preview.preview_id)?;
    for id in request.select.iter().chain(&request.deselect) {
        match preview.items.iter().find(|item| &item.id == id) {
            None => return Err(AppError::Message(format!("分发项不存在：{id}"))),
            Some(item) if !item.selectable => {
                return Err(AppError::Message(format!("分发项不可执行：{id}")))
            }
            Some(_) => {}
        }
    }
    Ok(preview
        .items
        .iter()
        .filter(|item| {
            !request.deselect.contains(&item.id)
                && (item.default_selected || request.select.contains(&item.id))
        })
        .map(|item| item.id.clone())
        .collect())
}

pub fn confirm(
    loc: &LegacyLocations,
    request: &MaintenanceRequest,
) -> AppResult<MaintenancePreview> {
    let mut preview = preview(loc, request)?;
    let selected = check_confirmation(&preview, request)?;
    let builtins = builtins();
    for item in &mut preview.items {
        if !selected.contains(&item.id) {
            item.result = Some("skipped");
            continue;
        }
        let builtin = builtins
            .iter()
            .find(|builtin| builtin.name == item.skill)
            .expect("预览里的名称");
        // 每一项独立：失败的那一项恢复原样，不影响其他项。
        match execute(loc, builtin, item) {
            Ok(()) => item.result = Some("succeeded"),
            Err(error) => {
                item.result = Some("failed");
                item.reason = Some(error.to_string());
            }
        }
    }
    let count = |result: &str| {
        preview
            .items
            .iter()
            .filter(|item| item.result == Some(result))
            .count()
    };
    preview.summary = Some(Summary {
        succeeded: count("succeeded"),
        skipped: count("skipped"),
        failed: count("failed"),
    });
    preview.executed = true;
    Ok(preview)
}

fn temporary(path: &Path, purpose: &str) -> PathBuf {
    let id = uuid::Uuid::new_v4().simple().to_string();
    path.with_file_name(format!(".skills-manager-{purpose}-{}", &id[..8]))
}

fn stage(builtin: &Builtin, path: &Path) -> AppResult<PathBuf> {
    let staging = temporary(path, "install");
    let result = fs::create_dir_all(&staging)
        .and_then(|()| fs::write(staging.join("SKILL.md"), &builtin.content))
        .map_err(AppError::from)
        .and_then(|()| {
            if crate::local_edits::disk_file_hashes(&staging)? == builtin.files() {
                Ok(())
            } else {
                Err(AppError::Message("写入的内容与自带内容不一致".to_string()))
            }
        });
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result.map(|()| staging)
}

fn execute(loc: &LegacyLocations, builtin: &Builtin, item: &mut Item) -> AppResult<()> {
    let path = PathBuf::from(&item.path);
    if observed_state(&path, &Check::Fresh) != item.observed {
        return Err(AppError::Message(
            "目标目录在确认时发生变化，未执行，请重新预览".to_string(),
        ));
    }
    let mut installs = records(&loc.data_dir)?;
    let previous = find_record(&installs, &item.skill, &item.agent_id).cloned();
    installs.retain(|record| !(record.skill == item.skill && record.agent_id == item.agent_id));
    if item.action != "remove" {
        // 共享目录里的一份不属于哪一个 Harness。
        let shared = crate::models::AgentType::Shared.as_str();
        let (target, target_name) = if item.shared_root {
            (
                shared.to_string(),
                crate::library_install::target_display_name(shared),
            )
        } else {
            (item.target.clone(), item.target_name.clone())
        };
        installs.push(Record {
            skill: item.skill.clone(),
            target,
            target_name,
            agent_id: item.agent_id.clone(),
            path: item.path.clone(),
            version: builtin.version.clone(),
            files: builtin.files(),
            installed_at: chrono::Utc::now().to_rfc3339(),
        });
    }
    if item.action == "register" {
        return write_records(loc, installs);
    }

    let present = path.is_dir();
    // 不是自带内容、也不是上次装下的内容：先留一份再动。
    let known = present && {
        let files = crate::local_edits::disk_file_hashes(&path)?;
        files == builtin.files() || previous.is_some_and(|record| record.files == files)
    };
    if present && !known {
        let backup = crate::local_edits::backup_install_content(
            loc,
            &item.skill,
            &item.target,
            &item.agent_id,
            &item.path,
            None,
        )?;
        item.backup = Some(backup.path);
    }
    let staging = match item.action {
        "remove" => None,
        _ => Some(stage(builtin, &path)?),
    };
    let old = temporary(&path, "old");
    let undo = || {
        if staging.is_some() {
            let _ = fs::remove_dir_all(&path);
        }
        if present {
            let _ = fs::rename(&old, &path);
        }
    };
    let swapped = (|| -> std::io::Result<()> {
        if present {
            fs::rename(&path, &old)?;
        }
        if let Some(staging) = &staging {
            if let Err(error) = fs::rename(staging, &path) {
                if present {
                    let _ = fs::rename(&old, &path);
                }
                return Err(error);
            }
        }
        Ok(())
    })();
    if let Err(error) = swapped {
        if let Some(staging) = &staging {
            let _ = fs::remove_dir_all(staging);
        }
        return Err(error.into());
    }
    if let Err(error) = write_records(loc, installs) {
        undo();
        return Err(error);
    }
    if present {
        let _ = fs::remove_dir_all(&old);
    }
    Ok(())
}

// ── 命令行 ────────────────────────────────────────────────────────────

const STATUS_TEXT: [(&str, &str); 7] = [
    ("notInstalled", "未安装"),
    ("current", "已是最新"),
    ("upgradable", "可升级"),
    ("newer", "比自带的新"),
    ("modified", "本机改过"),
    ("occupied", "同名位置被占用"),
    ("unsupported", "暂不支持"),
];

pub fn cli_list(args: &[String]) -> AppResult<()> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            return Err(AppError::Message(
                "用法: skills-manager maintenance-skills [--json]".to_string(),
            ))
        }
    };
    let list = list(&LegacyLocations::from_env()?)?;
    if json {
        crate::cli::print_json(&list)?;
        return Ok(());
    }
    for skill in &list.skills {
        println!("{}  {}", skill.name, skill.version);
        println!("  {}", skill.description);
        for harness in &skill.harnesses {
            let status = STATUS_TEXT
                .iter()
                .find(|(key, _)| *key == harness.status)
                .map_or("", |(_, text)| text);
            println!(
                "  - {}（{}）：{status}，已安装版本 {}{}",
                harness.target_name,
                harness.target,
                harness.installed_version.as_deref().unwrap_or("无"),
                harness
                    .reason
                    .as_ref()
                    .map_or(String::new(), |reason| format!("；{reason}"))
            );
        }
    }
    Ok(())
}

fn usage() -> AppError {
    AppError::Message(
        "用法: skills-manager maintenance-skills-distribute [--target <维护 Skill>=<目标>]... [--remove <维护 Skill>=<目标>]... [--preview-id <编号> [--select <项>]... [--deselect <项>]...] [--json]（不带目标时预览全部可升级的安装）".to_string(),
    )
}

pub fn cli_distribute(args: &[String]) -> AppResult<()> {
    let mut request = MaintenanceRequest::default();
    let mut json = false;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if flag == "--json" {
            json = true;
            continue;
        }
        if flag == "--yes" || flag == "-y" {
            return Err(AppError::Message(
                "maintenance-skills-distribute 不支持 --yes：请先预览，再用确认码执行".to_string(),
            ));
        }
        let list = match flag.as_str() {
            "--target" => &mut request.targets,
            "--remove" => &mut request.removes,
            "--select" => &mut request.select,
            "--deselect" => &mut request.deselect,
            "--preview-id" => {
                request.preview_id = Some(args.next().ok_or_else(usage)?.clone());
                continue;
            }
            other => return Err(AppError::Message(format!("未知参数：{other}\n{}", usage()))),
        };
        list.push(args.next().ok_or_else(usage)?.clone());
    }
    let locations = LegacyLocations::from_env()?;
    let op = crate::maintenance::MaintenanceSkills {
        targets: request.targets,
        removes: request.removes,
        choice: crate::cli::cli_choice(request.preview_id, request.select, request.deselect),
    };
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        print_human(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(output) = crate::cli::submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    if json {
        crate::cli::print_json(&output)?;
    } else {
        print_human(&output);
    }
    if output.failed() > 0 {
        return Err(AppError::Message(format!(
            "{} 项未完成，原内容保持不变",
            output.failed()
        )));
    }
    Ok(())
}

fn print_human(preview: &MaintenancePreview) {
    println!("预览编号：{}", preview.preview_id);
    if preview.items.is_empty() {
        println!("没有可升级的维护 Skill");
    }
    for item in &preview.items {
        let mark = match item.result {
            Some("succeeded") => "完成",
            Some("failed") => "失败",
            Some(_) => "未执行",
            None if item.default_selected => "已勾选",
            None if item.selectable => "可勾选",
            None => "不改动",
        };
        println!("[{mark}] {}  {}", item.id, item.cause);
        if let Some(reason) = &item.reason {
            println!("    {reason}");
        }
        if let Some(diff) = &item.diff {
            for (label, files) in [
                ("新增", &diff.added),
                ("修改", &diff.modified),
                ("删除", &diff.removed),
            ] {
                if !files.is_empty() {
                    println!("    {label}：{}", files.join("、"));
                }
            }
        }
        if let Some(backup) = &item.backup {
            println!("    原内容已备份：{backup}");
        }
    }
}
