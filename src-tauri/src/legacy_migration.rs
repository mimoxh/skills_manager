//! 旧版数据备份与迁移预览：先完整备份，再基于备份副本生成预览，绝不改动旧版数据与 Harness。

use crate::{
    error::{AppError, AppResult},
    isolation,
    models::AgentProfile,
    store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};
use walkdir::WalkDir;

#[derive(Clone)]
pub struct LegacyLocations {
    pub data_dir: PathBuf,
    pub hub_dir: PathBuf,
}

impl LegacyLocations {
    /// data_dir = store::resolve_data_dir_from(env SKILLS_MANAGER_DATA_DIR)，hub_dir = isolation::hub_dir()
    pub fn from_env() -> AppResult<Self> {
        Ok(Self {
            data_dir: store::resolve_data_dir_from(std::env::var_os("SKILLS_MANAGER_DATA_DIR")),
            hub_dir: isolation::hub_dir()?,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationPreview {
    pub preview_id: String,
    pub backup: BackupInfo,
    pub skills: Vec<PreviewSkill>,
    pub name_conflicts: Vec<PreviewNameConflict>,
    pub categories: Vec<PreviewCategory>,
    pub harness_tags: Vec<PreviewHarnessTags>,
    pub unrecognized: Vec<PreviewUnrecognized>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub path: String,
    pub manifest: String,
    pub reused: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSkill {
    pub legacy_dir: String,
    pub legacy_path: String,
    pub skill: Option<String>,
    pub variant: Option<String>,
    pub pending_group: Option<String>,
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
    pub merged_with: Vec<String>,
    pub source: Option<PreviewSource>,
    /// 迁移时复制成普通文件的技能内链接（仅 Windows）；路径相对技能目录。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub materialized_links: Vec<PreviewLink>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewLink {
    pub path: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSource {
    pub source_url: String,
    pub relative_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "ref")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewNameConflict {
    pub group: String,
    pub title: String,
    pub options: Vec<String>,
    pub members: Vec<PreviewConflictMember>,
    pub diffs: Vec<PreviewConflictDiff>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewConflictMember {
    pub revision: String,
    pub primary: bool,
    pub version: String,
    pub version_inferred: bool,
    pub legacy_dirs: Vec<String>,
    pub sources: Vec<PreviewConflictSource>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewConflictSource {
    pub legacy_dir: String,
    pub legacy_path: String,
    pub source: Option<PreviewSource>,
    pub source_updated_at: Option<String>,
    pub modified_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewConflictDiff {
    pub base: String,
    pub other: String,
    pub other_legacy_dir: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<PreviewModifiedDiff>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewModifiedDiff {
    pub path: String,
    pub summary: String,
    pub line_diff: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewCategory {
    pub legacy_skill: String,
    pub legacy_tag: String,
    pub category: String,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewHarnessTags {
    pub harness: String,
    pub tags: Vec<String>,
    pub local_only: bool,
    pub linked_categories: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewUnrecognized {
    pub item: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format_version: u32,
    created_at: String,
    app_version: String,
    data_dir: String,
    hub_dir: String,
    files: Vec<ManifestFile>,
    links: Vec<ManifestLink>,
    excluded: Vec<String>,
    mcp_config_refs: Vec<McpConfigRef>,
    legacy_fingerprint: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    path: String,
    sha256: String,
    size: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestLink {
    path: String,
    target: String,
    /// Windows 重建链接时要区分目录与文件；其他平台不需要，也不写出。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    directory: bool,
    /// 备份里该路径存的是链接目标的普通文件副本，而不是链接。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    materialized: bool,
    /// 不能安全实体化的原因；所属技能不迁移，原件不动。
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct McpConfigRef {
    agent_id: String,
    agent_type: String,
    path: String,
    exists: bool,
    sha256: Option<String>,
}

/// 备份时排除的数据目录顶层项：迁移自身、桌面缓存、可重新拉取的远程仓库缓存，
/// 新版自己产生的本机文件（可重建索引、Harness 验收记录、MCP 本机路径、接管登记、
/// 新版同步配置、同步锁与待补传队列、AI 分类本机配置、确认码与待批准申请、工具配置的加密备份），以及变体验证运行目录、不同步的草稿工作区和本机安装记录。
const EXCLUDED_DATA_DIRS: [&str; 23] = [
    "migration",
    "webview",
    "catalog-repositories",
    "library",
    "harness-tags.json",
    "catalog-index.sqlite",
    "catalog-index.sqlite-wal",
    "catalog-index.sqlite-shm",
    "harness-verifications.json",
    "library-mcp-local.json",
    "verification",
    "drafts",
    "harness-takeovers.json",
    "library-sync.json",
    "library-sync.lock",
    "library-sync-queue.json",
    "library-ai.json",
    "library-installs.json",
    "local-edits",
    "library-mcp-installs.json",
    crate::mcp_backups::DIR,
    crate::maintenance_skills::FILE,
    crate::change_gate::DIR,
];

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn backup_error(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("旧版数据备份失败：{reason}，未生成迁移预览"))
}

/// 扫描条目：备份与指纹共用的最小事实——文件（绝对路径、摘要、大小）、符号链接（目标）、目录。
enum ScanEntry {
    File {
        abs: PathBuf,
        sha256: String,
        size: u64,
    },
    Link {
        target: String,
        directory: bool,
    },
    Dir,
}

/// Windows 上链接（含目录联接）区分目录与文件两种；其他平台没有这种区别。
#[cfg(windows)]
fn is_directory_link(file_type: fs::FileType) -> bool {
    std::os::windows::fs::FileTypeExt::is_symlink_dir(&file_type)
}

#[cfg(not(windows))]
fn is_directory_link(_file_type: fs::FileType) -> bool {
    false
}

/// 旧版数据只读扫描：同一 walker 产出 data/ 与 hub/ 的条目清单及 legacyFingerprint。
pub(crate) struct LegacyScan {
    /// `/` 规范化的相对路径（含 data/ 或 hub/ 前缀）→ 条目；BTreeMap 即按 rel 排序。
    entries: std::collections::BTreeMap<String, ScanEntry>,
    pub(crate) fingerprint: String,
}

/// 只读遍历一个树：不跟随符号链接，depth-1 排除指定顶层项，错误向上传播。
fn walk_scan_into(
    source: &Path,
    prefix: &str,
    excluded_top_level: &[&str],
    entries: &mut std::collections::BTreeMap<String, ScanEntry>,
) -> AppResult<()> {
    if !source.is_dir() {
        return Ok(());
    }
    let keep = |entry: &walkdir::DirEntry| {
        !(entry.depth() == 1
            && excluded_top_level.contains(&entry.file_name().to_string_lossy().as_ref()))
    };
    for entry in WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(keep)
    {
        let entry = entry.map_err(|e| backup_error(e))?;
        let path = entry.path();
        let relative = path
            .strip_prefix(source)
            .map_err(|e| backup_error(e))?
            .to_string_lossy()
            .replace('\\', "/");
        if relative.is_empty() {
            continue;
        }
        let rel = format!("{prefix}/{relative}");
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            let target = fs::read_link(path).map_err(|e| backup_error(e))?;
            entries.insert(
                rel,
                ScanEntry::Link {
                    target: target.to_string_lossy().to_string(),
                    directory: is_directory_link(file_type),
                },
            );
        } else if file_type.is_dir() {
            entries.insert(rel, ScanEntry::Dir);
        } else if file_type.is_file() {
            let bytes = fs::read(path).map_err(|e| backup_error(e))?;
            entries.insert(
                rel,
                ScanEntry::File {
                    abs: path.to_path_buf(),
                    sha256: sha256_bytes(&bytes),
                    size: bytes.len() as u64,
                },
            );
        }
    }
    Ok(())
}

/// 只读扫描旧版数据与旧中枢；legacyFingerprint = sha256 over 排序条目 `rel \0 ("file:"+sha256 | "link:"+target) \0`。
pub(crate) fn scan_legacy(loc: &LegacyLocations) -> AppResult<LegacyScan> {
    let mut entries = std::collections::BTreeMap::new();
    walk_scan_into(&loc.data_dir, "data", &EXCLUDED_DATA_DIRS, &mut entries)?;
    walk_scan_into(&loc.hub_dir, "hub", &[], &mut entries)?;
    let mut hasher = Sha256::new();
    for (rel, entry) in &entries {
        let payload = match entry {
            ScanEntry::File { sha256, .. } => format!("file:{sha256}"),
            ScanEntry::Link { target, .. } => format!("link:{target}"),
            ScanEntry::Dir => continue,
        };
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(payload.as_bytes());
        hasher.update(b"\0");
    }
    Ok(LegacyScan {
        entries,
        fingerprint: format!("sha256:{:x}", hasher.finalize()),
    })
}

/// 在既有备份中找可复用者：manifest 可解析、legacyFingerprint 相同、files[] 每项存在且重哈希一致。
/// 按 (createdAt, 目录名) 新到旧；被篡改或残缺的备份只跳过，绝不删除或修改。
fn find_reusable_backup(backups_root: &Path, fingerprint: &str) -> Option<PathBuf> {
    let mut candidates: Vec<(String, String, PathBuf, serde_json::Value)> = Vec::new();
    for entry in fs::read_dir(backups_root).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(".partial-") || !entry.path().is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path().join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if manifest.get("legacyFingerprint").and_then(|v| v.as_str()) != Some(fingerprint) {
            continue;
        }
        let created_at = manifest
            .get("createdAt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        candidates.push((created_at, name, entry.path(), manifest));
    }
    candidates.sort_by(|a, b| (&b.0, &b.1).cmp(&(&a.0, &a.1)));
    for (_, _, path, manifest) in candidates {
        let Some(files) = manifest.get("files").and_then(|v| v.as_array()) else {
            continue;
        };
        let intact = files.iter().all(|file| {
            let Some(rel) = file.get("path").and_then(|v| v.as_str()) else {
                return false;
            };
            let Some(expected) = file.get("sha256").and_then(|v| v.as_str()) else {
                return false;
            };
            fs::read(path.join(rel))
                .map(|bytes| sha256_bytes(&bytes) == expected)
                .unwrap_or(false)
        });
        let links_intact = match manifest.get("links") {
            None => true,
            Some(links) => links.as_array().is_some_and(|links| {
                links.iter().all(|link| {
                    let Some(rel) = link.get("path").and_then(|v| v.as_str()) else {
                        return false;
                    };
                    let Some(target) = link.get("target").and_then(|v| v.as_str()) else {
                        return false;
                    };
                    // Windows 的备份里没有链接：实体化的副本已在 files 中逐个校验，其余只记录在 manifest。
                    if cfg!(windows) || !skill_internal_link(rel) {
                        return true;
                    }
                    let backup_link = path.join(rel);
                    fs::symlink_metadata(&backup_link)
                        .map(|meta| meta.file_type().is_symlink())
                        .unwrap_or(false)
                        && fs::read_link(&backup_link)
                            .map(|actual| actual.to_string_lossy().as_ref() == target)
                            .unwrap_or(false)
                })
            }),
        };
        if intact && links_intact {
            return Some(path);
        }
    }
    None
}

/// 宽松解析 state.json 的 agents：逐项 `from_value`，返回 (有效 Agent, 无效下标)。
fn parse_agents_lenient(state: &serde_json::Value) -> (Vec<AgentProfile>, Vec<usize>) {
    let mut valid = Vec::new();
    let mut invalid = Vec::new();
    if let Some(arr) = state.get("agents").and_then(|v| v.as_array()) {
        for (index, value) in arr.iter().enumerate() {
            match serde_json::from_value::<AgentProfile>(value.clone()) {
                Ok(agent) => valid.push(agent),
                Err(_) => invalid.push(index),
            }
        }
    }
    (valid, invalid)
}

/// 旧版 Agent 的每份 MCP 配置一条引用：只引用路径与摘要，绝不复制配置本体（可能含机密）。
fn mcp_config_refs_from(state: &serde_json::Value) -> Vec<McpConfigRef> {
    let (agents, _) = parse_agents_lenient(state);
    let mut refs = Vec::new();
    for agent in agents {
        for endpoint in crate::mcp_spec::endpoints(&agent).unwrap_or_default() {
            let bytes = fs::read(&endpoint.path).ok();
            refs.push(McpConfigRef {
                agent_id: agent.id.clone(),
                agent_type: agent.agent_type.as_str().to_string(),
                path: endpoint.path.to_string_lossy().to_string(),
                exists: bytes.is_some(),
                sha256: bytes.as_deref().map(sha256_bytes),
            });
        }
    }
    refs.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
    refs
}

/// 隔离 containment 先于一切写入：只读 ORIGINAL state.json（缺失/损坏则跳过），
/// 收集 agents 保存路径与 MCP 配置解析路径做越界检查；失败时什么都不创建。
pub(crate) fn check_isolation_containment(loc: &LegacyLocations) -> AppResult<()> {
    if !isolation::is_active() {
        return Ok(());
    }
    let Ok(text) = fs::read_to_string(loc.data_dir.join("state.json")) else {
        return Ok(());
    };
    let Ok(state) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(());
    };
    let (agents, _) = parse_agents_lenient(&state);
    let mut saved = store::agent_saved_paths(&agents);
    for agent in &agents {
        for endpoint in crate::mcp_spec::endpoints(agent).unwrap_or_default() {
            saved.push((
                format!("Agent {}（{}）MCP 配置", agent.name, agent.id),
                endpoint.path.to_string_lossy().to_string(),
            ));
        }
    }
    isolation::ensure_saved_paths_contained(&saved)
}

/// 技能目录内的条目（hub/<技能>/…）：其中的符号链接要原样重建到备份里，从备份构建的修订才与原件指纹一致。
fn skill_internal_link(rel: &str) -> bool {
    rel.strip_prefix("hub/")
        .is_some_and(|rest| rest.split('/').count() >= 2)
}

/// 旧中枢里各技能的链接处理结论（仅 Windows 使用）。
fn plan_skill_links(
    loc: &LegacyLocations,
    scan: &LegacyScan,
) -> BTreeMap<String, crate::legacy_links::SkillLinks> {
    use crate::legacy_links::{LinkTree, Node};
    let nodes = scan
        .entries
        .iter()
        .filter(|(rel, _)| rel.starts_with("hub/"))
        .map(|(rel, entry)| {
            let node = match entry {
                ScanEntry::Dir => Node::Dir,
                ScanEntry::File { size, .. } => Node::File { size: *size },
                ScanEntry::Link { target, .. } => Node::Link {
                    target: target.clone(),
                },
            };
            (rel.clone(), node)
        })
        .collect();
    // 联接保存的是绝对路径，可能是配置里的写法，也可能是解析后的真实路径。
    let mut hub_roots = vec![loc.hub_dir.to_string_lossy().to_string()];
    if let Ok(real) = fs::canonicalize(&loc.hub_dir) {
        hub_roots.push(real.to_string_lossy().to_string());
    }
    LinkTree::new(nodes, &hub_roots).plan()
}

/// 复制一个扫描到的文件：源内容必须仍与扫描时一致，写入后再校验副本。
fn copy_scanned_file(abs: &Path, sha256: &str, rel: &str, dest: &Path) -> AppResult<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| backup_error(e))?;
    }
    let bytes = fs::read(abs).map_err(|e| backup_error(e))?;
    if sha256_bytes(&bytes) != sha256 {
        return Err(backup_error(format!("源文件在备份过程中发生变化：{rel}")));
    }
    fs::write(dest, &bytes).map_err(|e| backup_error(e))?;
    let copied = fs::read(dest).map_err(|e| backup_error(e))?;
    if sha256_bytes(&copied) != sha256 {
        return Err(backup_error(format!("副本校验不一致：{rel}")));
    }
    Ok(())
}

/// 把一个安全链接的目标内容写成备份里的普通文件，并登记到 manifest.files。
fn write_materialized_link(
    partial: &Path,
    scan: &LegacyScan,
    items: &[crate::legacy_links::Materialized],
    files: &mut Vec<ManifestFile>,
) -> AppResult<()> {
    use crate::legacy_links::Materialized;
    for item in items {
        match item {
            Materialized::Dir { destination } => {
                fs::create_dir_all(partial.join(destination)).map_err(|e| backup_error(e))?;
            }
            Materialized::File {
                source,
                destination,
            } => {
                let Some(ScanEntry::File { abs, sha256, size }) = scan.entries.get(source) else {
                    return Err(backup_error(format!("链接目标不是普通文件：{source}")));
                };
                copy_scanned_file(abs, sha256, source, &partial.join(destination))?;
                files.push(ManifestFile {
                    path: destination.clone(),
                    sha256: sha256.clone(),
                    size: *size,
                });
            }
        }
    }
    Ok(())
}

/// `hub/<技能>/…` 中的技能目录名；其他路径返回空串。
fn legacy_skill_dir(rel: &str) -> &str {
    rel.strip_prefix("hub/")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("")
}

/// 先写入 `.partial-<id>`，全部成功后 rename 为最终目录；失败删除 partial。
/// 复制由扫描条目驱动：每个文件先校验源 sha256 仍等于扫描值（源中途变化即失败），写入后校验副本一致。
fn create_backup(loc: &LegacyLocations, scan: &LegacyScan) -> AppResult<PathBuf> {
    let backups_root = loc.data_dir.join("migration").join("backups");
    fs::create_dir_all(&backups_root).map_err(|e| backup_error(e))?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let suffix = &id[..8];
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let final_dir = backups_root.join(format!("{stamp}-{suffix}"));
    let partial = backups_root.join(format!(".partial-{suffix}"));

    let result = (|| -> AppResult<()> {
        fs::create_dir_all(partial.join("data")).map_err(|e| backup_error(e))?;
        fs::create_dir_all(partial.join("hub")).map_err(|e| backup_error(e))?;
        let mut files = Vec::new();
        let mut links = Vec::new();
        let link_plans = if cfg!(windows) {
            plan_skill_links(loc, scan)
        } else {
            BTreeMap::new()
        };

        for (rel, entry) in &scan.entries {
            let dest = partial.join(rel);
            match entry {
                ScanEntry::Dir => {
                    fs::create_dir_all(&dest).map_err(|e| backup_error(e))?;
                }
                ScanEntry::Link { target, directory } => {
                    let (items, refused) = match link_plans.get(legacy_skill_dir(rel)) {
                        Some(crate::legacy_links::SkillLinks::Materialize(plans)) => {
                            (plans.get(rel), None)
                        }
                        Some(crate::legacy_links::SkillLinks::Refuse(reasons)) => {
                            (None, reasons.get(rel).cloned())
                        }
                        None => (None, None),
                    };
                    links.push(ManifestLink {
                        path: rel.clone(),
                        target: target.clone(),
                        directory: *directory,
                        materialized: items.is_some(),
                        refused,
                    });
                    if let Some(items) = items {
                        write_materialized_link(&partial, scan, items, &mut files)?;
                    }
                    #[cfg(unix)]
                    if skill_internal_link(rel) {
                        if let Some(parent) = dest.parent() {
                            fs::create_dir_all(parent).map_err(|e| backup_error(e))?;
                        }
                        std::os::unix::fs::symlink(target, &dest).map_err(|e| backup_error(e))?;
                        let copied_target = fs::read_link(&dest).map_err(|e| backup_error(e))?;
                        if copied_target.to_string_lossy() != target.as_str() {
                            return Err(backup_error(format!("副本校验不一致：{rel}")));
                        }
                    }
                }
                ScanEntry::File { abs, sha256, size } => {
                    copy_scanned_file(abs, sha256, rel, &dest)?;
                    files.push(ManifestFile {
                        path: rel.clone(),
                        sha256: sha256.clone(),
                        size: *size,
                    });
                }
            }
        }

        // MCP 配置引用在写 manifest 前从 partial 备份副本的 state.json 计算。
        let mcp_config_refs = fs::read_to_string(partial.join("data").join("state.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .map(|state| mcp_config_refs_from(&state))
            .unwrap_or_default();

        files.sort_by(|a, b| a.path.cmp(&b.path));
        links.sort_by(|a, b| a.path.cmp(&b.path));
        let manifest = Manifest {
            format_version: 1,
            created_at: chrono::Utc::now().to_rfc3339(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            data_dir: loc.data_dir.to_string_lossy().to_string(),
            hub_dir: loc.hub_dir.to_string_lossy().to_string(),
            files,
            links,
            excluded: EXCLUDED_DATA_DIRS.iter().map(|s| s.to_string()).collect(),
            mcp_config_refs,
            legacy_fingerprint: scan.fingerprint.clone(),
        };
        let text = serde_json::to_string_pretty(&manifest).map_err(|e| backup_error(e))?;
        fs::write(partial.join("manifest.json"), text).map_err(|e| backup_error(e))?;
        fs::rename(&partial, &final_dir).map_err(|e| backup_error(e))?;
        Ok(())
    })();

    if let Err(e) = result {
        let _ = fs::remove_dir_all(&partial);
        return Err(e);
    }
    Ok(final_dir)
}

/// 修订指纹：遍历目录（跳过 .git），文件按 `/` 分隔相对路径排序，
/// 依次 update(相对路径) update(\0) update(内容) update(\0)；符号链接记为 `link:` + 目标。
pub(crate) fn revision_fingerprint(dir: &Path) -> AppResult<String> {
    #[cfg(test)]
    crate::work_log::note(crate::work_log::Work::Hash, dir);
    let dir = &crate::hash::resolve_dir_source(dir);
    let mut entries = Vec::new();
    let skip_git = |entry: &walkdir::DirEntry| {
        !(entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git")
    };
    for entry in WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(skip_git)
    {
        let entry = entry.map_err(|e| AppError::Message(e.to_string()))?;
        if entry.file_type().is_file() || entry.file_type().is_symlink() {
            entries.push(entry.path().to_path_buf());
        }
    }
    let mut keyed: Vec<(String, PathBuf)> = entries
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            (relative, path)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (relative, path) in keyed {
        hasher.update(relative.as_bytes());
        hasher.update(b"\0");
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            let target = fs::read_link(&path)?;
            hasher.update(format!("link:{}", target.to_string_lossy()).as_bytes());
        } else {
            hasher.update(fs::read(&path)?);
        }
        hasher.update(b"\0");
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

/// 原中枢目录内文件最新修改时间（只读 metadata），RFC3339 UTC。
fn latest_modified_at(dir: &Path) -> Option<String> {
    let mut latest: Option<SystemTime> = None;
    for entry in WalkDir::new(dir).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_dir() {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if latest.map(|current| modified > current).unwrap_or(true) {
            latest = Some(modified);
        }
    }
    latest.map(|time| {
        chrono::DateTime::<chrono::Utc>::from(time)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    })
}

/// 收集技能修订内容：跳过 .git，符号链接用 link:<target> 作为比较字节。
fn revision_content_map(dir: &Path) -> AppResult<BTreeMap<String, Vec<u8>>> {
    let mut result = BTreeMap::new();
    let skip_git = |entry: &walkdir::DirEntry| {
        !(entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git")
    };
    for entry in WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(skip_git)
    {
        let entry = entry.map_err(|e| AppError::Message(e.to_string()))?;
        let path = entry.path();
        if path == dir {
            continue;
        }
        let relative = path
            .strip_prefix(dir)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if entry.file_type().is_symlink() {
            let target = fs::read_link(path)?;
            result.insert(
                relative,
                format!("link:{}", target.to_string_lossy()).into_bytes(),
            );
        } else if entry.file_type().is_file() {
            result.insert(relative, fs::read(path)?);
        }
    }
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineOp {
    Equal,
    Delete,
    Insert,
}

/// 自写 LCS 行级差异操作序列。
fn lcs_line_ops(old_lines: &[String], new_lines: &[String]) -> Vec<LineOp> {
    let rows = old_lines.len() + 1;
    let cols = new_lines.len() + 1;
    let mut dp = vec![vec![0usize; cols]; rows];
    for i in (0..old_lines.len()).rev() {
        for j in (0..new_lines.len()).rev() {
            dp[i][j] = if old_lines[i] == new_lines[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut ops = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < old_lines.len() && j < new_lines.len() {
        if old_lines[i] == new_lines[j] {
            ops.push(LineOp::Equal);
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            ops.push(LineOp::Delete);
            i += 1;
        } else {
            ops.push(LineOp::Insert);
            j += 1;
        }
    }
    while i < old_lines.len() {
        ops.push(LineOp::Delete);
        i += 1;
    }
    while j < new_lines.len() {
        ops.push(LineOp::Insert);
        j += 1;
    }
    ops
}

struct UnifiedLine {
    op: LineOp,
    old_line: Option<usize>,
    new_line: Option<usize>,
    text: String,
}

/// 统一 diff：上下文 2 行，相邻上下文重叠的改动并入同一 hunk。
/// 去掉公共首尾后再跑 LCS；剩余规模过大时返回 None，避免预览被大额分配拖垮。
fn unified_line_diff(old_text: &str, new_text: &str) -> Option<(usize, usize, String)> {
    let old_lines: Vec<String> = old_text.lines().map(str::to_string).collect();
    let new_lines: Vec<String> = new_text.lines().map(str::to_string).collect();
    let common_limit = old_lines.len().min(new_lines.len());
    let mut prefix = 0usize;
    while prefix < common_limit && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < common_limit - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    // 给 hunk 上下文保留最多 2 行公共首尾；行号仍按原文件计算。
    let slice_start = prefix.saturating_sub(2);
    let old_end = old_lines.len() - suffix.saturating_sub(2);
    let new_end = new_lines.len() - suffix.saturating_sub(2);
    let old_core = &old_lines[slice_start..old_end];
    let new_core = &new_lines[slice_start..new_end];
    if old_core.len().saturating_mul(new_core.len()) > 4_000_000 {
        return None;
    }
    let ops = lcs_line_ops(old_core, new_core);
    let added = ops.iter().filter(|op| **op == LineOp::Insert).count();
    let removed = ops.iter().filter(|op| **op == LineOp::Delete).count();

    let mut events = Vec::new();
    let (mut old_index, mut new_index) = (0usize, 0usize);
    for op in ops {
        let event = match op {
            LineOp::Equal => {
                let event = UnifiedLine {
                    op,
                    old_line: Some(slice_start + old_index + 1),
                    new_line: Some(slice_start + new_index + 1),
                    text: old_core[old_index].clone(),
                };
                old_index += 1;
                new_index += 1;
                event
            }
            LineOp::Delete => {
                let event = UnifiedLine {
                    op,
                    old_line: Some(slice_start + old_index + 1),
                    new_line: None,
                    text: old_core[old_index].clone(),
                };
                old_index += 1;
                event
            }
            LineOp::Insert => {
                let event = UnifiedLine {
                    op,
                    old_line: None,
                    new_line: Some(slice_start + new_index + 1),
                    text: new_core[new_index].clone(),
                };
                new_index += 1;
                event
            }
        };
        events.push(event);
    }

    let change_indexes: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, line)| line.op != LineOp::Equal)
        .map(|(index, _)| index)
        .collect();
    let mut clusters: Vec<(usize, usize)> = Vec::new();
    for index in change_indexes {
        if let Some(last) = clusters.last_mut() {
            // 相隔不超过 4 行上下文时两个 hunk 会重叠，合并。
            if index <= last.1 + 5 {
                last.1 = index;
                continue;
            }
        }
        clusters.push((index, index));
    }

    let mut output = String::new();
    for (first, last) in clusters {
        let start = first.saturating_sub(2);
        let end = (last + 2).min(events.len().saturating_sub(1));
        let range = &events[start..=end];
        let old_count = range
            .iter()
            .filter(|line| line.op != LineOp::Insert)
            .count();
        let new_count = range
            .iter()
            .filter(|line| line.op != LineOp::Delete)
            .count();
        let old_start = range
            .iter()
            .find_map(|line| line.old_line)
            .unwrap_or(old_lines.len() + 1);
        let new_start = range
            .iter()
            .find_map(|line| line.new_line)
            .unwrap_or(new_lines.len() + 1);
        output.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for line in range {
            let prefix = match line.op {
                LineOp::Equal => ' ',
                LineOp::Delete => '-',
                LineOp::Insert => '+',
            };
            output.push(prefix);
            output.push_str(&line.text);
            output.push('\n');
        }
    }
    Some((added, removed, output))
}

fn modified_file_diff(path: &str, old_bytes: &[u8], new_bytes: &[u8]) -> PreviewModifiedDiff {
    const TEXT_LIMIT: usize = 256 * 1024;
    if old_bytes.len() <= TEXT_LIMIT
        && new_bytes.len() <= TEXT_LIMIT
        && std::str::from_utf8(old_bytes).is_ok()
        && std::str::from_utf8(new_bytes).is_ok()
    {
        let old_text = std::str::from_utf8(old_bytes).unwrap();
        let new_text = std::str::from_utf8(new_bytes).unwrap();
        if let Some((added, removed, line_diff)) = unified_line_diff(old_text, new_text) {
            PreviewModifiedDiff {
                path: path.to_string(),
                summary: format!("+{added} -{removed} 行"),
                line_diff: Some(line_diff),
            }
        } else {
            PreviewModifiedDiff {
                path: path.to_string(),
                summary: format!(
                    "文本差异过大，{} → {} 行",
                    old_text.lines().count(),
                    new_text.lines().count()
                ),
                line_diff: None,
            }
        }
    } else {
        PreviewModifiedDiff {
            path: path.to_string(),
            summary: format!(
                "二进制或过大文件，{} → {} 字节",
                old_bytes.len(),
                new_bytes.len()
            ),
            line_diff: None,
        }
    }
}

/// 比较两个目录的文件集合，路径均按字典序；base 是已有内容，other 是候选内容。
pub(crate) fn content_diff(
    base: &Path,
    other: &Path,
) -> AppResult<(Vec<String>, Vec<String>, Vec<PreviewModifiedDiff>)> {
    let base = revision_content_map(base)?;
    let other = revision_content_map(other)?;
    let added: Vec<String> = other
        .keys()
        .filter(|path| !base.contains_key(*path))
        .cloned()
        .collect();
    let removed: Vec<String> = base
        .keys()
        .filter(|path| !other.contains_key(*path))
        .cloned()
        .collect();
    let mut modified = Vec::new();
    for (path, base_bytes) in &base {
        let Some(other_bytes) = other.get(path) else {
            continue;
        };
        if base_bytes != other_bytes {
            modified.push(modified_file_diff(path, base_bytes, other_bytes));
        }
    }
    Ok((added, removed, modified))
}

/// 比较两个修订的文件集合，路径均按字典序。
fn conflict_diff(
    backup_hub: &Path,
    base_dir: &str,
    other_dir: &str,
    base_revision: &str,
    other_revision: &str,
) -> AppResult<PreviewConflictDiff> {
    let (added, removed, modified) =
        content_diff(&backup_hub.join(base_dir), &backup_hub.join(other_dir))?;
    Ok(PreviewConflictDiff {
        base: base_revision.to_string(),
        other: other_revision.to_string(),
        other_legacy_dir: other_dir.to_string(),
        added,
        removed,
        modified,
    })
}

/// 构造同名待决定组：成员按各自最小 legacyDir 字典序，第一个是 primary。
fn build_name_conflict(
    group: &str,
    indexes: &[usize],
    skills: &[PreviewSkill],
    backup_hub: &Path,
    loc: &LegacyLocations,
    state: Option<&serde_json::Value>,
) -> AppResult<PreviewNameConflict> {
    let mut by_revision: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for index in indexes {
        by_revision
            .entry(skills[*index].revision.clone())
            .or_default()
            .push(*index);
    }
    let mut revision_groups: Vec<(String, Vec<usize>)> = by_revision.into_iter().collect();
    revision_groups.sort_by(|(_, a), (_, b)| {
        let amin = a
            .iter()
            .map(|i| skills[*i].legacy_dir.as_str())
            .min()
            .unwrap_or("");
        let bmin = b
            .iter()
            .map(|i| skills[*i].legacy_dir.as_str())
            .min()
            .unwrap_or("");
        amin.cmp(bmin)
    });

    let mut members = Vec::new();
    for (member_index, (revision, member_indexes)) in revision_groups.iter().enumerate() {
        let mut legacy_dirs: Vec<String> = member_indexes
            .iter()
            .map(|index| skills[*index].legacy_dir.clone())
            .collect();
        legacy_dirs.sort();
        let first_index = member_indexes[0];
        let first = &skills[first_index];
        let sources = legacy_dirs
            .iter()
            .map(|legacy_dir| {
                let record = state
                    .and_then(|state| state.get("skillSources"))
                    .and_then(|value| value.as_object())
                    .and_then(|map| map.get(legacy_dir));
                let original_dir = loc.hub_dir.join(legacy_dir);
                PreviewConflictSource {
                    legacy_dir: legacy_dir.clone(),
                    legacy_path: original_dir.to_string_lossy().to_string(),
                    source: record.and_then(parse_source_record),
                    source_updated_at: record
                        .and_then(|value| value.get("updatedAt"))
                        .and_then(|value| value.as_str())
                        .map(str::to_string),
                    modified_at: latest_modified_at(&original_dir),
                }
            })
            .collect();
        members.push(PreviewConflictMember {
            revision: revision.clone(),
            primary: member_index == 0,
            version: first.version.clone(),
            version_inferred: first.version_inferred,
            legacy_dirs,
            sources,
        });
    }

    let primary_dir = members[0].legacy_dirs[0].clone();
    let mut diffs = Vec::new();
    for member in members.iter().skip(1) {
        diffs.push(conflict_diff(
            backup_hub,
            &primary_dir,
            &member.legacy_dirs[0],
            &members[0].revision,
            &member.revision,
        )?);
    }

    let title = revision_groups
        .first()
        .and_then(|(_, indexes)| indexes.first())
        .and_then(|index| skills[*index].skill.clone())
        .unwrap_or_else(|| group.to_string());
    Ok(PreviewNameConflict {
        group: group.to_string(),
        title,
        options: vec!["history".into(), "variant".into(), "separate".into()],
        members,
        diffs,
    })
}

/// 从 skillSources 项提取来源：必须是含字符串 sourceUrl 的对象，否则为 None（由调用方记入 unrecognized）。
fn parse_source_record(value: &serde_json::Value) -> Option<PreviewSource> {
    let object = value.as_object()?;
    let source_url = object.get("sourceUrl")?.as_str()?.to_string();
    let relative_path = object
        .get("relativePath")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Some(PreviewSource {
        source_url,
        relative_path,
        git_ref: None,
        commit: None,
    })
}

/// 宽松解析 `state[field]` 为 (key, 字符串数组) 列表：字段非对象、值非数组或含非字符串元素时
/// 记入 unrecognized（合法字符串仍保留在返回值中），绝不静默丢弃。
fn tag_map(
    state: &serde_json::Value,
    field: &str,
    path: &str,
    unrecognized: &mut Vec<PreviewUnrecognized>,
) -> Vec<(String, Vec<String>)> {
    let mut result = Vec::new();
    let Some(value) = state.get(field) else {
        return result;
    };
    let Some(map) = value.as_object() else {
        unrecognized.push(PreviewUnrecognized {
            item: field.to_string(),
            path: path.to_string(),
            reason: "应为对象".to_string(),
        });
        return result;
    };
    for (key, tags) in map {
        let item = format!("{field}.{key}");
        let Some(arr) = tags.as_array() else {
            unrecognized.push(PreviewUnrecognized {
                item,
                path: path.to_string(),
                reason: "应为字符串数组".to_string(),
            });
            continue;
        };
        let mut bad = false;
        let mut valid = Vec::new();
        for tag in arr {
            match tag.as_str() {
                Some(tag) => valid.push(tag.to_string()),
                None => bad = true,
            }
        }
        if bad {
            unrecognized.push(PreviewUnrecognized {
                item,
                path: path.to_string(),
                reason: "应为字符串数组".to_string(),
            });
        }
        result.push((key.clone(), valid));
    }
    result
}

/// 是否有旧版数据：`data_dir/state.json` 存在，或中枢下有非点开头的条目。
pub fn has_legacy_data(loc: &LegacyLocations) -> bool {
    if loc.data_dir.join("state.json").exists() {
        return true;
    }
    fs::read_dir(&loc.hub_dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .any(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        })
        .unwrap_or(false)
}

/// 新版资源库是否已初始化（`data_dir/library` 目录存在；#6 迁移确认时负责创建）。
pub fn library_dir_initialized(data_dir: &Path) -> bool {
    data_dir.join("library").is_dir()
}

/// 新版资源库是否已初始化（`data_dir/library` 目录存在；#6 迁移确认时负责创建）。
pub fn library_initialized(loc: &LegacyLocations) -> bool {
    library_dir_initialized(&loc.data_dir)
}

/// 迁移前拒绝普通命令时的统一提示（CLI、stdio MCP 共用）。
pub const PENDING_MIGRATION_MESSAGE: &str = "检测到尚未迁移的旧版数据，新版资源库还没有初始化，请先完成迁移：运行 skills-manager migration-preview 查看迁移预览，再用 skills-manager migration-confirm --preview-id <编号> 确认；也可以在桌面应用中完成迁移。本次没有做任何改动。";

/// 是否需要迁移预览：有旧版数据且新版资源库尚未初始化。
pub fn needs_preview(loc: &LegacyLocations) -> bool {
    has_legacy_data(loc) && !library_initialized(loc)
}

/// 桌面启动时的迁移预览检查结果。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MigrationStartup {
    NotNeeded {
        #[serde(skip_serializing_if = "Option::is_none")]
        notice: Option<String>,
    },
    Ready {
        preview: MigrationPreview,
        #[serde(skip_serializing_if = "Option::is_none")]
        notice: Option<String>,
    },
}

/// 先完整备份，再基于备份副本生成预览。备份失败返回 Err，绝不生成预览。
pub fn prepare_preview(loc: &LegacyLocations) -> AppResult<MigrationPreview> {
    check_isolation_containment(loc)?;
    let scan = scan_legacy(loc)?;
    let backups_root = loc.data_dir.join("migration").join("backups");
    let (backup, reused) = match find_reusable_backup(&backups_root, &scan.fingerprint) {
        Some(path) => (path, true),
        None => (create_backup(loc, &scan)?, false),
    };
    preview_from_backup(loc, &backup, reused)
}

/// 在技能目录内逐段解析清单路径：遇到符号链接就按相对目标继续，绝对目标、`..` 越出技能目录或链接层数过多都视为越界；
/// 只做 symlink_metadata / read_link，绝不访问技能目录之外。返回 true 表示解析始终留在技能目录内。
fn manifest_stays_inside(root: &Path, name: &str) -> bool {
    let mut pending: VecDeque<OsString> = VecDeque::new();
    for component in Path::new(name).components() {
        pending.push_back(component.as_os_str().to_os_string());
    }
    let mut current: Vec<OsString> = Vec::new();
    let mut hops = 0usize;

    while let Some(part) = pending.pop_front() {
        let Some(component) = Path::new(&part).components().next() else {
            continue;
        };
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if current.pop().is_none() {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
            Component::Normal(part) => {
                current.push(part.to_os_string());
                let mut candidate = root.to_path_buf();
                for segment in &current {
                    candidate.push(segment);
                }
                let Ok(meta) = fs::symlink_metadata(&candidate) else {
                    return true;
                };
                if !meta.file_type().is_symlink() {
                    continue;
                }
                hops += 1;
                if hops > 40 {
                    return false;
                }
                let Ok(target) = fs::read_link(&candidate) else {
                    return false;
                };
                if target.is_absolute()
                    || target.components().any(|component| {
                        matches!(component, Component::RootDir | Component::Prefix(_))
                    })
                {
                    return false;
                }
                current.pop();
                let target_parts: Vec<OsString> = target
                    .components()
                    .map(|component| component.as_os_str().to_os_string())
                    .collect();
                for part in target_parts.into_iter().rev() {
                    pending.push_front(part);
                }
            }
        }
    }
    true
}

/// 从一份完整备份重建预览；prepare_preview 与确认迁移共用。
pub(crate) fn preview_from_backup(
    loc: &LegacyLocations,
    backup: &Path,
    reused: bool,
) -> AppResult<MigrationPreview> {
    let state_value = fs::read_to_string(backup.join("data").join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());

    let mut skills = Vec::new();
    let mut unrecognized = Vec::new();
    let manifest_value = fs::read_to_string(backup.join("manifest.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let mut materialized: BTreeMap<String, Vec<PreviewLink>> = BTreeMap::new();
    let mut refused: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for link in manifest_value
        .get("links")
        .and_then(|value| value.as_array())
        .into_iter()
        .flatten()
    {
        let (Some(path), Some(target)) = (
            link.get("path").and_then(|value| value.as_str()),
            link.get("target").and_then(|value| value.as_str()),
        ) else {
            continue;
        };
        let skill = legacy_skill_dir(path);
        let Some(inner) = path
            .strip_prefix("hub/")
            .and_then(|rest| rest.strip_prefix(skill))
            .and_then(|rest| rest.strip_prefix('/'))
        else {
            continue;
        };
        if link.get("materialized").and_then(|value| value.as_bool()) == Some(true) {
            materialized
                .entry(skill.to_string())
                .or_default()
                .push(PreviewLink {
                    path: inner.to_string(),
                    target: target.to_string(),
                });
        }
        if let Some(reason) = link.get("refused").and_then(|value| value.as_str()) {
            refused
                .entry(skill.to_string())
                .or_default()
                .push(format!("{inner} {reason}"));
        }
    }
    let backup_hub = backup.join("hub");
    if backup_hub.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(&backup_hub)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| {
                // 点开头的项（如 .skill-lock.json）不是技能，静默保留在备份中。
                !path
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(false)
            })
            .collect();
        entries.sort();
        let mut dirs = Vec::new();
        for entry in entries {
            let name = entry.file_name().unwrap().to_string_lossy().to_string();
            let original = loc.hub_dir.join(&name).to_string_lossy().to_string();
            if !entry.is_dir() {
                unrecognized.push(PreviewUnrecognized {
                    item: format!("hub/{name}"),
                    path: original,
                    reason: "不是技能目录".to_string(),
                });
                continue;
            }
            if let Some(reasons) = refused.get(&name) {
                unrecognized.push(PreviewUnrecognized {
                    item: format!("hub/{name}"),
                    path: original,
                    reason: format!(
                        "技能内有不能安全复制的链接，未迁移：{}；原件未做改动，把这些链接换成普通文件后可重新预览",
                        reasons.join("；")
                    ),
                });
                continue;
            }
            if let Some(manifest) = ["SKILL.md", "skill.json", "skill.yaml", "skill.yml"]
                .iter()
                .find(|manifest| {
                    fs::symlink_metadata(entry.join(manifest))
                        .is_ok_and(|meta| meta.file_type().is_symlink())
                        && !manifest_stays_inside(&entry, manifest)
                })
            {
                unrecognized.push(PreviewUnrecognized {
                    item: format!("hub/{name}"),
                    path: original,
                    reason: format!("{manifest} 是指向技能目录之外的符号链接，迁移不跟随读取"),
                });
                continue;
            }
            let has_manifest = ["SKILL.md", "skill.json", "skill.yaml", "skill.yml"]
                .iter()
                .any(|manifest| entry.join(manifest).exists());
            if !has_manifest {
                unrecognized.push(PreviewUnrecognized {
                    item: format!("hub/{name}"),
                    path: original,
                    reason: "缺少 SKILL.md 或 skill.json".to_string(),
                });
                continue;
            }
            dirs.push(entry);
        }
        for dir in dirs {
            let legacy_dir = dir.file_name().unwrap().to_string_lossy().to_string();
            let (title, version, _description, _readme) =
                crate::skill_scan::read_agent_skill_info(&dir, false);
            let (version, version_inferred) = match version {
                Some(v) => (v, false),
                None => ("1.0.0".to_string(), true),
            };
            skills.push(PreviewSkill {
                legacy_dir: legacy_dir.clone(),
                legacy_path: loc.hub_dir.join(&legacy_dir).to_string_lossy().to_string(),
                skill: Some(title),
                variant: Some("general".to_string()),
                pending_group: None,
                version,
                version_inferred,
                revision: revision_fingerprint(&dir)?,
                merged_with: Vec::new(),
                source: state_value
                    .as_ref()
                    .and_then(|state| state.get("skillSources"))
                    .and_then(|v| v.as_object())
                    .and_then(|map| map.get(&legacy_dir))
                    .and_then(parse_source_record),
                materialized_links: materialized.remove(&legacy_dir).unwrap_or_default(),
            });
        }
    }

    if let Some(links) = manifest_value
        .get("links")
        .and_then(|value| value.as_array())
    {
        for link in links {
            let Some(path) = link.get("path").and_then(|value| value.as_str()) else {
                continue;
            };
            let Some(target) = link.get("target").and_then(|value| value.as_str()) else {
                continue;
            };
            let Some(name) = path.strip_prefix("hub/") else {
                continue;
            };
            if name.is_empty() || name.contains('/') || name.starts_with('.') {
                continue;
            }
            unrecognized.push(PreviewUnrecognized {
                item: format!("hub/{name}"),
                path: loc.hub_dir.join(name).to_string_lossy().to_string(),
                reason: format!(
                    "链接技能，未迁移：链接指向 {target}；如需入库，可先用 library-scan {target} 查看，再用 library-import 从链接目标导入"
                ),
            });
        }
    }

    // 内容相同（修订相同）的旧副本合并为同一修订：相互列入 mergedWith。
    let revisions: Vec<String> = skills.iter().map(|s| s.revision.clone()).collect();
    for index in 0..skills.len() {
        let mut merged: Vec<String> = skills
            .iter()
            .enumerate()
            .filter(|(other, s)| *other != index && s.revision == revisions[index])
            .map(|(_, s)| s.legacy_dir.clone())
            .collect();
        merged.sort();
        skills[index].merged_with = merged;
    }

    // 同一规范化标题下出现多个不同修订时，不自动归并：整组保留为同名待决定。
    let mut title_groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, skill) in skills.iter().enumerate() {
        if let Some(title) = &skill.skill {
            title_groups
                .entry(crate::util::normalize_title(title))
                .or_default()
                .push(index);
        }
    }
    let mut name_conflicts = Vec::new();
    for (group, indexes) in title_groups {
        let distinct: std::collections::BTreeSet<&str> = indexes
            .iter()
            .map(|index| skills[*index].revision.as_str())
            .collect();
        if distinct.len() < 2 {
            continue;
        }
        let conflict = build_name_conflict(
            &group,
            &indexes,
            &skills,
            &backup_hub,
            loc,
            state_value.as_ref(),
        )?;
        for index in indexes {
            skills[index].skill = None;
            skills[index].variant = None;
            skills[index].pending_group = Some(group.clone());
        }
        name_conflicts.push(conflict);
    }

    let mut categories = Vec::new();
    let mut harness_tags = Vec::new();
    let original_state_path = loc
        .data_dir
        .join("state.json")
        .to_string_lossy()
        .to_string();
    let state_path = backup.join("data").join("state.json");
    if let Ok(text) = fs::read_to_string(&state_path) {
        match serde_json::from_str::<serde_json::Value>(&text) {
            Err(error) => unrecognized.push(PreviewUnrecognized {
                item: "state.json".to_string(),
                path: original_state_path.clone(),
                reason: format!("无法解析：{error}"),
            }),
            Ok(state) => {
                // 逐字段宽松取值：形状错误的项列入 unrecognized，合法部分仍映射，绝不静默丢弃。
                if let Some(value) = state.get("skillSources") {
                    match value.as_object() {
                        None => unrecognized.push(PreviewUnrecognized {
                            item: "skillSources".to_string(),
                            path: original_state_path.clone(),
                            reason: "应为对象".to_string(),
                        }),
                        Some(map) => {
                            for (dir_name, record) in map {
                                if parse_source_record(record).is_none() {
                                    unrecognized.push(PreviewUnrecognized {
                                        item: format!("skillSources.{dir_name}"),
                                        path: original_state_path.clone(),
                                        reason: "应为来源记录对象".to_string(),
                                    });
                                }
                            }
                        }
                    }
                }
                let (_, invalid_agents) = parse_agents_lenient(&state);
                for index in invalid_agents {
                    unrecognized.push(PreviewUnrecognized {
                        item: format!("agents[{index}]"),
                        path: original_state_path.clone(),
                        reason: "无法识别的 Agent 记录".to_string(),
                    });
                }
                for (key, tags) in
                    tag_map(&state, "skillTags", &original_state_path, &mut unrecognized)
                {
                    for tag in tags {
                        categories.push(PreviewCategory {
                            legacy_skill: key.clone(),
                            legacy_tag: tag.clone(),
                            category: tag,
                            locked: true,
                        });
                    }
                }
                for (agent, tags) in
                    tag_map(&state, "agentTags", &original_state_path, &mut unrecognized)
                {
                    harness_tags.push(PreviewHarnessTags {
                        harness: agent,
                        tags,
                        local_only: true,
                        linked_categories: Vec::new(),
                    });
                }
            }
        }
    }
    categories
        .sort_by(|a, b| (&a.legacy_skill, &a.legacy_tag).cmp(&(&b.legacy_skill, &b.legacy_tag)));
    harness_tags.sort_by(|a, b| a.harness.cmp(&b.harness));

    let backup_name = backup
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let fingerprint_hex = manifest_value
        .get("legacyFingerprint")
        .and_then(|value| value.as_str())
        .and_then(|value| value.strip_prefix("sha256:"))
        .unwrap_or("")
        .to_string();

    Ok(MigrationPreview {
        preview_id: format!("{backup_name}:{fingerprint_hex}"),
        backup: BackupInfo {
            path: backup.to_string_lossy().to_string(),
            manifest: backup.join("manifest.json").to_string_lossy().to_string(),
            reused,
        },
        skills,
        name_conflicts,
        categories,
        harness_tags,
        unrecognized,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locations(temp: &tempfile::TempDir) -> LegacyLocations {
        LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        }
    }

    #[test]
    fn oversized_text_diff_is_not_computed_but_small_diff_is() {
        let old_text: String = (0..3000)
            .map(|i| {
                if i % 2 == 0 {
                    format!("old-{i}\n")
                } else {
                    format!("same-{i}\n")
                }
            })
            .collect();
        let new_text: String = (0..3000)
            .map(|i| {
                if i % 2 == 0 {
                    format!("new-{i}\n")
                } else {
                    format!("same-{i}\n")
                }
            })
            .collect();
        let large = modified_file_diff("large.txt", old_text.as_bytes(), new_text.as_bytes());
        assert_eq!(large.line_diff, None);
        assert_eq!(large.summary, "文本差异过大，3000 → 3000 行");

        let small = modified_file_diff("small.txt", b"a\nold\nb\n", b"a\nnew\nb\n");
        assert_eq!(small.summary, "+1 -1 行");
        let diff = small.line_diff.expect("小文件仍应有 lineDiff");
        assert!(diff.starts_with("@@ "), "{diff}");
        assert!(diff.contains("-old"));
        assert!(diff.contains("+new"));

        let mut prefixed_old = String::new();
        let mut prefixed_new = String::new();
        for i in 1..=10 {
            prefixed_old.push_str(&format!("common-{i}\n"));
            prefixed_new.push_str(&format!("common-{i}\n"));
        }
        prefixed_old.push_str("old\ntail\n");
        prefixed_new.push_str("new\ntail\n");
        let prefixed = modified_file_diff(
            "prefixed.txt",
            prefixed_old.as_bytes(),
            prefixed_new.as_bytes(),
        );
        let diff = prefixed
            .line_diff
            .expect("有公共前缀的小文件仍应有 lineDiff");
        assert!(
            diff.starts_with("@@ -9,"),
            "公共前缀裁剪后 hunk 旧行号应从第 9 行开始：{diff}"
        );
        assert!(
            diff.contains(" +9,"),
            "公共前缀裁剪后 hunk 新行号应从第 9 行开始：{diff}"
        );
    }

    #[test]
    fn needs_preview_only_when_legacy_data_exists_and_library_missing() {
        // 空目录：无旧版数据
        let temp = tempfile::tempdir().unwrap();
        let loc = locations(&temp);
        assert!(!has_legacy_data(&loc));
        assert!(!library_initialized(&loc));
        assert!(!needs_preview(&loc));

        // 仅 state.json：有旧版数据
        let temp = tempfile::tempdir().unwrap();
        let loc = locations(&temp);
        fs::create_dir_all(&loc.data_dir).unwrap();
        fs::write(loc.data_dir.join("state.json"), "{}").unwrap();
        assert!(has_legacy_data(&loc));
        assert!(needs_preview(&loc));

        // 仅中枢技能目录：有旧版数据
        let temp = tempfile::tempdir().unwrap();
        let loc = locations(&temp);
        fs::create_dir_all(loc.hub_dir.join("pdf-tools")).unwrap();
        assert!(has_legacy_data(&loc));
        assert!(needs_preview(&loc));

        // 中枢只有点开头文件：不算旧版数据
        let temp = tempfile::tempdir().unwrap();
        let loc = locations(&temp);
        fs::create_dir_all(&loc.hub_dir).unwrap();
        fs::write(loc.hub_dir.join(".skill-lock.json"), "{}").unwrap();
        assert!(!has_legacy_data(&loc));
        assert!(!needs_preview(&loc));

        // 有旧版数据但资源库已初始化：不需要预览
        let temp = tempfile::tempdir().unwrap();
        let loc = locations(&temp);
        fs::create_dir_all(&loc.data_dir).unwrap();
        fs::write(loc.data_dir.join("state.json"), "{}").unwrap();
        fs::create_dir_all(loc.data_dir.join("library")).unwrap();
        assert!(library_initialized(&loc));
        assert!(!needs_preview(&loc));
    }
}
