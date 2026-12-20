//! 旧版数据备份与迁移预览：先完整备份，再基于备份副本生成预览，绝不改动旧版数据与 Harness。

use crate::{
    error::{AppError, AppResult},
    isolation,
    models::AgentProfile,
    store,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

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
    pub backup: BackupInfo,
    pub skills: Vec<PreviewSkill>,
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
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
    pub merged_with: Vec<String>,
    pub source: Option<PreviewSource>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSource {
    pub source_url: String,
    pub relative_path: Option<String>,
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

/// 备份时排除的数据目录顶层项：迁移自身、桌面缓存、可重新拉取的远程仓库缓存。
const EXCLUDED_DATA_DIRS: [&str; 3] = ["migration", "webview", "catalog-repositories"];

fn sha256_bytes(bytes: &[u8]) -> String {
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
    },
    Dir,
}

/// 旧版数据只读扫描：同一 walker 产出 data/ 与 hub/ 的条目清单及 legacyFingerprint。
struct LegacyScan {
    /// `/` 规范化的相对路径（含 data/ 或 hub/ 前缀）→ 条目；BTreeMap 即按 rel 排序。
    entries: std::collections::BTreeMap<String, ScanEntry>,
    fingerprint: String,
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
fn scan_legacy(loc: &LegacyLocations) -> AppResult<LegacyScan> {
    let mut entries = std::collections::BTreeMap::new();
    walk_scan_into(&loc.data_dir, "data", &EXCLUDED_DATA_DIRS, &mut entries)?;
    walk_scan_into(&loc.hub_dir, "hub", &[], &mut entries)?;
    let mut hasher = Sha256::new();
    for (rel, entry) in &entries {
        let payload = match entry {
            ScanEntry::File { sha256, .. } => format!("file:{sha256}"),
            ScanEntry::Link { target } => format!("link:{target}"),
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
        if intact {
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

/// 每个有 MCP 适配器的旧版 Agent 一条引用：只引用路径与摘要，绝不复制配置本体（可能含机密）。
fn mcp_config_refs_from(state: &serde_json::Value) -> Vec<McpConfigRef> {
    let (agents, _) = parse_agents_lenient(state);
    let mut refs = Vec::new();
    for agent in agents {
        let Some(path) = crate::mcp_service::mcp_config_path_for(&agent) else {
            continue;
        };
        let bytes = fs::read(&path).ok();
        refs.push(McpConfigRef {
            agent_id: agent.id.clone(),
            agent_type: agent.agent_type.as_str().to_string(),
            path: path.to_string_lossy().to_string(),
            exists: bytes.is_some(),
            sha256: bytes.as_deref().map(sha256_bytes),
        });
    }
    refs.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
    refs
}

/// 隔离 containment 先于一切写入：只读 ORIGINAL state.json（缺失/损坏则跳过），
/// 收集 agents 保存路径与 MCP 配置解析路径做越界检查；失败时什么都不创建。
fn check_isolation_containment(loc: &LegacyLocations) -> AppResult<()> {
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
        if let Some(path) = crate::mcp_service::mcp_config_path_for(agent) {
            saved.push((
                format!("Agent {}（{}）MCP 配置", agent.name, agent.id),
                path.to_string_lossy().to_string(),
            ));
        }
    }
    isolation::ensure_saved_paths_contained(&saved)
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

        for (rel, entry) in &scan.entries {
            let dest = partial.join(rel);
            match entry {
                ScanEntry::Dir => {
                    fs::create_dir_all(&dest).map_err(|e| backup_error(e))?;
                }
                ScanEntry::Link { target } => {
                    links.push(ManifestLink {
                        path: rel.clone(),
                        target: target.clone(),
                    });
                }
                ScanEntry::File { abs, sha256, size } => {
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent).map_err(|e| backup_error(e))?;
                    }
                    let bytes = fs::read(abs).map_err(|e| backup_error(e))?;
                    if sha256_bytes(&bytes) != *sha256 {
                        return Err(backup_error(format!("源文件在备份过程中发生变化：{rel}")));
                    }
                    fs::write(&dest, &bytes).map_err(|e| backup_error(e))?;
                    let copied = fs::read(&dest).map_err(|e| backup_error(e))?;
                    if sha256_bytes(&copied) != *sha256 {
                        return Err(backup_error(format!("副本校验不一致：{rel}")));
                    }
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
fn revision_fingerprint(dir: &Path) -> AppResult<String> {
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
pub fn library_initialized(loc: &LegacyLocations) -> bool {
    loc.data_dir.join("library").is_dir()
}

/// 是否需要迁移预览：有旧版数据且新版资源库尚未初始化。
pub fn needs_preview(loc: &LegacyLocations) -> bool {
    has_legacy_data(loc) && !library_initialized(loc)
}

/// 桌面启动时的迁移预览检查结果。
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MigrationStartup {
    NotNeeded,
    Ready { preview: MigrationPreview },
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
    let state_value = fs::read_to_string(backup.join("data").join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());

    let mut skills = Vec::new();
    let mut unrecognized = Vec::new();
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
                skill: title,
                variant: "general".to_string(),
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

    Ok(MigrationPreview {
        backup: BackupInfo {
            path: backup.to_string_lossy().to_string(),
            manifest: backup.join("manifest.json").to_string_lossy().to_string(),
            reused,
        },
        skills,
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
