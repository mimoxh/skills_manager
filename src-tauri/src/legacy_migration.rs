//! 旧版数据备份与迁移预览：先完整备份，再基于备份副本生成预览，绝不改动旧版数据与 Harness。

use crate::{
    error::{AppError, AppResult},
    isolation, store,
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
    mcp_config_refs: Vec<String>,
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

/// 复制目录镜像：不跟随符号链接（记入 links），逐文件 sha256 校验副本与源一致，错误向上传播。
fn copy_mirror(
    source: &Path,
    target: &Path,
    prefix: &str,
    files: &mut Vec<ManifestFile>,
    links: &mut Vec<ManifestLink>,
) -> AppResult<()> {
    if !source.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(source).follow_links(false) {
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
        let manifest_path = format!("{prefix}/{relative}");
        let dest = target.join(&relative);
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            let link_target = fs::read_link(path).map_err(|e| backup_error(e))?;
            links.push(ManifestLink {
                path: manifest_path,
                target: link_target.to_string_lossy().to_string(),
            });
        } else if file_type.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| backup_error(e))?;
        } else if file_type.is_file() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| backup_error(e))?;
            }
            let bytes = fs::read(path).map_err(|e| backup_error(e))?;
            let digest = sha256_bytes(&bytes);
            fs::write(&dest, &bytes).map_err(|e| backup_error(e))?;
            let copied = fs::read(&dest).map_err(|e| backup_error(e))?;
            if sha256_bytes(&copied) != digest {
                return Err(backup_error(format!("副本校验不一致：{manifest_path}")));
            }
            files.push(ManifestFile {
                path: manifest_path,
                sha256: digest,
                size: bytes.len() as u64,
            });
        }
    }
    Ok(())
}

/// 先写入 `.partial-<id>`，全部成功后 rename 为最终目录；失败删除 partial。
fn create_backup(loc: &LegacyLocations) -> AppResult<PathBuf> {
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

        if loc.data_dir.is_dir() {
            for entry in fs::read_dir(&loc.data_dir).map_err(|e| backup_error(e))? {
                let entry = entry.map_err(|e| backup_error(e))?;
                let name = entry.file_name().to_string_lossy().to_string();
                if EXCLUDED_DATA_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let target = partial.join("data").join(&name);
                if entry.path().is_dir() {
                    copy_mirror(
                        &entry.path(),
                        &target,
                        &format!("data/{name}"),
                        &mut files,
                        &mut links,
                    )?;
                } else {
                    let bytes = fs::read(entry.path()).map_err(|e| backup_error(e))?;
                    let digest = sha256_bytes(&bytes);
                    fs::write(&target, &bytes).map_err(|e| backup_error(e))?;
                    let copied = fs::read(&target).map_err(|e| backup_error(e))?;
                    if sha256_bytes(&copied) != digest {
                        return Err(backup_error(format!("副本校验不一致：data/{name}")));
                    }
                    files.push(ManifestFile {
                        path: format!("data/{name}"),
                        sha256: digest,
                        size: bytes.len() as u64,
                    });
                }
            }
        }
        copy_mirror(
            &loc.hub_dir,
            &partial.join("hub"),
            "hub",
            &mut files,
            &mut links,
        )?;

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
            mcp_config_refs: Vec::new(),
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
    entries.sort();
    let mut hasher = Sha256::new();
    for path in entries {
        let relative = path
            .strip_prefix(dir)
            .map_err(|e| AppError::Message(e.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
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

/// 先完整备份，再基于备份副本生成预览。备份失败返回 Err，绝不生成预览。
pub fn prepare_preview(loc: &LegacyLocations) -> AppResult<MigrationPreview> {
    let backup = create_backup(loc)?;

    let mut skills = Vec::new();
    let backup_hub = backup.join("hub");
    if backup_hub.is_dir() {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&backup_hub)?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|path| path.is_dir())
            .filter(|path| {
                !path
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(false)
            })
            .collect();
        dirs.sort();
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
                source: None,
            });
        }
    }

    let mut categories = Vec::new();
    let mut harness_tags = Vec::new();
    let state_path = backup.join("data").join("state.json");
    if let Ok(text) = fs::read_to_string(&state_path) {
        if let Ok(state) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(map) = state.get("skillTags").and_then(|v| v.as_object()) {
                for (key, tags) in map {
                    if let Some(tags) = tags.as_array() {
                        for tag in tags.iter().filter_map(|t| t.as_str()) {
                            categories.push(PreviewCategory {
                                legacy_skill: key.clone(),
                                legacy_tag: tag.to_string(),
                                category: tag.to_string(),
                                locked: true,
                            });
                        }
                    }
                }
            }
            if let Some(map) = state.get("agentTags").and_then(|v| v.as_object()) {
                for (agent, tags) in map {
                    let tags: Vec<String> = tags
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|t| t.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    harness_tags.push(PreviewHarnessTags {
                        harness: agent.clone(),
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
        },
        skills,
        categories,
        harness_tags,
        unrecognized: Vec::new(),
    })
}
