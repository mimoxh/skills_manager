//! 新版资源库初始化：由已验证备份与预览构建 staging，成功后原子提交。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{
        check_isolation_containment, has_legacy_data, library_initialized, needs_preview,
        preview_from_backup, revision_fingerprint, scan_legacy, sha256_bytes, LegacyLocations,
        MigrationPreview, PreviewSource,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictChoice {
    History,
    Variant,
    Separate,
}

impl ConflictChoice {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "history" => Some(Self::History),
            "variant" => Some(Self::Variant),
            "separate" => Some(Self::Separate),
            _ => None,
        }
    }
}

pub struct ConfirmRequest {
    pub preview_id: String,
    pub decisions: BTreeMap<String, ConflictChoice>,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConfirmOutcome {
    Migrated {
        library: String,
        skills: usize,
        revisions: usize,
        harness_tags: String,
    },
    AlreadyInitialized {
        library: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationStatus {
    pub library_initialized: bool,
    pub legacy_data_present: bool,
    pub needs_preview: bool,
    pub library: Option<MigrationStatusLibrary>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationStatusLibrary {
    pub path: String,
    pub created_at: Option<String>,
    pub backup: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryIndex {
    pub(crate) format_version: u32,
    pub(crate) created_at: String,
    #[serde(default)]
    pub(crate) migration: Option<LibraryMigrationRecord>,
    pub(crate) categories: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) category_presets_applied: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) category_renames: BTreeMap<String, String>,
    pub(crate) skills: Vec<LibrarySkill>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryMigrationRecord {
    pub(crate) backup: String,
    pub(crate) legacy_fingerprint: String,
    pub(crate) preview_id: String,
    pub(crate) decisions: BTreeMap<String, ConflictChoice>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibrarySkill {
    pub(crate) name: String,
    pub(crate) categories: Vec<LibraryCategory>,
    pub(crate) variants: Vec<LibraryVariant>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryCategory {
    pub(crate) name: String,
    pub(crate) locked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RecommendationMode {
    Auto,
    Manual,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryRecommendation {
    pub(crate) version: String,
    pub(crate) revision: String,
    pub(crate) mode: RecommendationMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) set_at: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryVariant {
    pub(crate) name: String,
    pub(crate) targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recommended: Option<LibraryRecommendation>,
    pub(crate) versions: Vec<LibraryVersion>,
}

impl LibraryVariant {
    pub(crate) fn is_generic(&self) -> bool {
        self.name == "general" || self.targets.is_empty()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryVersion {
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revisions: Vec<LibraryRevision>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryRevision {
    pub(crate) revision: String,
    pub(crate) imported_at: String,
    pub(crate) origins: Vec<LibraryOrigin>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArchiveOrigin {
    pub(crate) path: String,
    pub(crate) entry: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryOrigin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) legacy_dir: Option<String>,
    #[serde(default)]
    pub(crate) source: Option<PreviewSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) archive: Option<ArchiveOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) derived_from: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RevisionIndex {
    pub(crate) format_version: u32,
    pub(crate) revision: String,
    pub(crate) files: Vec<RevisionFile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RevisionFile {
    pub(crate) path: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

fn parse_preview_id(preview_id: &str) -> AppResult<(String, String)> {
    let Some((backup, hex)) = preview_id.split_once(':') else {
        return Err(AppError::Message(
            "预览编号格式无效，请重新运行 migration-preview".to_string(),
        ));
    };
    let valid_backup = !backup.is_empty()
        && backup != "."
        && backup != ".."
        && !backup.contains('/')
        && !backup.contains('\\');
    let valid_hex = hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit());
    if !valid_backup || !valid_hex {
        return Err(AppError::Message(
            "预览编号格式无效，请重新运行 migration-preview".to_string(),
        ));
    }
    Ok((backup.to_string(), hex.to_string()))
}

fn safe_backup_file_path(base: &Path, relative: &str) -> Option<PathBuf> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return None;
    }
    Some(base.join(rel))
}

/// 确认前只读验证备份：manifest 可解析、指纹一致、files[] 每项存在且 sha256 一致。
fn validate_backup(
    loc: &LegacyLocations,
    backup_name: &str,
    expected_fingerprint: &str,
) -> AppResult<PathBuf> {
    let backup = loc
        .data_dir
        .join("migration")
        .join("backups")
        .join(backup_name);
    let corrupted =
        |reason: String| AppError::Message(format!("备份缺失或损坏：{reason}，未做任何改动"));
    if !backup.is_dir() {
        return Err(corrupted("备份目录不存在".to_string()));
    }
    let text = fs::read_to_string(backup.join("manifest.json"))
        .map_err(|error| corrupted(format!("manifest 不可读：{error}")))?;
    let manifest: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| corrupted(format!("manifest 无法解析：{error}")))?;
    if manifest.get("legacyFingerprint").and_then(|v| v.as_str()) != Some(expected_fingerprint) {
        return Err(corrupted("manifest 指纹与预览编号不一致".to_string()));
    }
    let files = manifest
        .get("files")
        .and_then(|value| value.as_array())
        .ok_or_else(|| corrupted("manifest.files 应为数组".to_string()))?;
    for file in files {
        let Some(relative) = file.get("path").and_then(|value| value.as_str()) else {
            return Err(corrupted("manifest.files 项缺少 path".to_string()));
        };
        let Some(expected) = file.get("sha256").and_then(|value| value.as_str()) else {
            return Err(corrupted(format!("{relative} 缺少 sha256")));
        };
        let Some(path) = safe_backup_file_path(&backup, relative) else {
            return Err(corrupted(format!("{relative} 路径不安全")));
        };
        let bytes =
            fs::read(&path).map_err(|error| corrupted(format!("{relative} 不可读：{error}")))?;
        if sha256_bytes(&bytes) != expected {
            return Err(corrupted(format!("{relative} sha256 不一致")));
        }
    }
    Ok(backup)
}

fn validate_decisions(
    preview: &MigrationPreview,
    decisions: &BTreeMap<String, ConflictChoice>,
) -> AppResult<()> {
    for key in decisions.keys() {
        let valid = preview.name_conflicts.iter().any(|conflict| {
            conflict.members.iter().skip(1).any(|member| {
                member
                    .legacy_dirs
                    .first()
                    .is_some_and(|legacy_dir| legacy_dir == key)
            })
        });
        if valid {
            continue;
        }

        for conflict in &preview.name_conflicts {
            let Some(anchor) = conflict.members.first() else {
                continue;
            };
            if *key == conflict.group
                || anchor
                    .legacy_dirs
                    .iter()
                    .any(|legacy_dir| legacy_dir == key)
            {
                let choices = conflict
                    .members
                    .iter()
                    .skip(1)
                    .filter_map(|member| member.legacy_dirs.first())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("、");
                return Err(AppError::Message(format!(
                    "同名待决定已改为按份选择：组「{}」的锚点 {} 固定作为通用变体，请对其余每一份分别指定 --decide <旧目录名>=<history|variant|separate>（可选：{}），未做任何改动",
                    conflict.group, anchor.legacy_dirs[0], choices
                )));
            }
            if let Some(member) = conflict.members.iter().skip(1).find(|member| {
                member
                    .legacy_dirs
                    .iter()
                    .any(|legacy_dir| legacy_dir == key)
            }) {
                return Err(AppError::Message(format!(
                    "同名待决定成员的旧目录 {key} 已合并为同一修订，请使用该份的最小旧目录名 {} 作为 --decide 键，未做任何改动",
                    member.legacy_dirs[0]
                )));
            }
        }
        return Err(AppError::Message(format!(
            "未知的同名组成员：{key}，未做任何改动"
        )));
    }

    let missing: Vec<String> = preview
        .name_conflicts
        .iter()
        .filter_map(|conflict| {
            let members: Vec<&str> = conflict
                .members
                .iter()
                .skip(1)
                .filter_map(|member| member.legacy_dirs.first().map(String::as_str))
                .filter(|legacy_dir| !decisions.contains_key(*legacy_dir))
                .collect();
            (!members.is_empty()).then(|| {
                format!(
                    "{} 还有 {} 份未选择（{}）",
                    conflict.group,
                    members.len(),
                    members.join("、")
                )
            })
        })
        .collect();
    if !missing.is_empty() {
        return Err(AppError::Message(format!(
            "还有同名待决定的技能组未选择：{}（每份可选 history、variant、separate），未做任何改动",
            missing.join("；")
        )));
    }
    Ok(())
}

fn origins_for_dirs(preview: &MigrationPreview, legacy_dirs: &[String]) -> Vec<LibraryOrigin> {
    let mut origins: Vec<LibraryOrigin> = legacy_dirs
        .iter()
        .map(|legacy_dir| LibraryOrigin {
            legacy_dir: Some(legacy_dir.clone()),
            source: preview
                .skills
                .iter()
                .find(|skill| skill.legacy_dir == *legacy_dir)
                .and_then(|skill| skill.source.clone()),
            folder: None,
            archive: None,
            derived_from: None,
        })
        .collect();
    origins.sort_by(|a, b| {
        (
            &a.legacy_dir,
            &a.folder,
            a.source.as_ref().map(|source| &source.source_url),
            a.source
                .as_ref()
                .and_then(|source| source.relative_path.as_ref()),
            a.archive.as_ref().map(|archive| &archive.path),
            a.archive
                .as_ref()
                .and_then(|archive| archive.entry.as_ref()),
            &a.derived_from,
        )
            .cmp(&(
                &b.legacy_dir,
                &b.folder,
                b.source.as_ref().map(|source| &source.source_url),
                b.source
                    .as_ref()
                    .and_then(|source| source.relative_path.as_ref()),
                b.archive.as_ref().map(|archive| &archive.path),
                b.archive
                    .as_ref()
                    .and_then(|archive| archive.entry.as_ref()),
                &b.derived_from,
            ))
    });
    origins
}

type RevisionMap = BTreeMap<String, Vec<LibraryOrigin>>;
type VersionMap = BTreeMap<String, (bool, RevisionMap)>;
type VariantMap = BTreeMap<String, VersionMap>;

struct SkillBuild {
    name: String,
    categories: BTreeSet<String>,
    variants: VariantMap,
}

impl SkillBuild {
    fn new(name: String) -> Self {
        Self {
            name,
            categories: BTreeSet::new(),
            variants: BTreeMap::new(),
        }
    }

    fn add_revision(
        &mut self,
        variant: &str,
        version: &str,
        version_inferred: bool,
        revision: &str,
        origins: Vec<LibraryOrigin>,
    ) {
        let versions = self.variants.entry(variant.to_string()).or_default();
        let entry = versions
            .entry(version.to_string())
            .or_insert_with(|| (version_inferred, BTreeMap::new()));
        entry.1.insert(revision.to_string(), origins);
    }
}

fn allocate_skill_name(desired: &str, used: &mut BTreeSet<String>) -> String {
    for suffix in 1.. {
        let candidate = if suffix == 1 {
            desired.to_string()
        } else {
            format!("{desired}-{suffix}")
        };
        if used.insert(crate::util::normalize_title(&candidate)) {
            return candidate;
        }
    }
    unreachable!()
}

fn apply_categories(build: &mut SkillBuild, preview: &MigrationPreview, legacy_skill: &str) {
    for category in preview
        .categories
        .iter()
        .filter(|category| category.legacy_skill == legacy_skill)
    {
        build.categories.insert(category.category.clone());
    }
}

fn insert_nonconflict_skill(
    build: &mut SkillBuild,
    items: &[&crate::legacy_migration::PreviewSkill],
    preview: &MigrationPreview,
) {
    let first = items[0];
    let legacy_dirs: Vec<String> = items.iter().map(|item| item.legacy_dir.clone()).collect();
    build.add_revision(
        "general",
        &first.version,
        first.version_inferred,
        &first.revision,
        origins_for_dirs(preview, &legacy_dirs),
    );
}

/// 按 §3.2 的确定顺序构建 library.json 数据。
fn build_library_index(
    preview: &MigrationPreview,
    backup_name: &str,
    legacy_fingerprint: &str,
    preview_id: &str,
    decisions: &BTreeMap<String, ConflictChoice>,
    created_at: &str,
) -> LibraryIndex {
    let mut used_names = BTreeSet::new();
    let mut builds: Vec<SkillBuild> = Vec::new();

    // 非冲突组：同一规范化标题只有一个修订，全部 origins 合并进 general。
    let mut normal_groups: BTreeMap<String, Vec<&crate::legacy_migration::PreviewSkill>> =
        BTreeMap::new();
    for skill in preview
        .skills
        .iter()
        .filter(|skill| skill.pending_group.is_none())
    {
        if let Some(title) = &skill.skill {
            normal_groups
                .entry(crate::util::normalize_title(title))
                .or_default()
                .push(skill);
        }
    }
    for (group, mut items) in normal_groups {
        items.sort_by(|a, b| a.legacy_dir.cmp(&b.legacy_dir));
        let desired = items[0].skill.as_deref().unwrap_or(&group);
        let mut build = SkillBuild::new(allocate_skill_name(desired, &mut used_names));
        apply_categories(&mut build, preview, &group);
        insert_nonconflict_skill(&mut build, &items, preview);
        builds.push(build);
    }

    // 冲突组按份决定：锚点固定为 general，其余成员按各自决定归入或拆分。
    for conflict in &preview.name_conflicts {
        let Some(anchor) = conflict.members.first() else {
            continue;
        };
        let mut anchor_build =
            SkillBuild::new(allocate_skill_name(&conflict.title, &mut used_names));
        apply_categories(&mut anchor_build, preview, &conflict.group);
        anchor_build.add_revision(
            "general",
            &anchor.version,
            anchor.version_inferred,
            &anchor.revision,
            origins_for_dirs(preview, &anchor.legacy_dirs),
        );

        for member in conflict.members.iter().skip(1) {
            let key = &member.legacy_dirs[0];
            let Some(choice) = decisions.get(key).copied() else {
                continue;
            };
            match choice {
                ConflictChoice::History => {
                    anchor_build.add_revision(
                        "general",
                        &member.version,
                        member.version_inferred,
                        &member.revision,
                        origins_for_dirs(preview, &member.legacy_dirs),
                    );
                }
                ConflictChoice::Variant => {
                    anchor_build.add_revision(
                        key,
                        &member.version,
                        member.version_inferred,
                        &member.revision,
                        origins_for_dirs(preview, &member.legacy_dirs),
                    );
                }
                ConflictChoice::Separate => {
                    let mut build = SkillBuild::new(allocate_skill_name(key, &mut used_names));
                    apply_categories(&mut build, preview, &conflict.group);
                    build.add_revision(
                        "general",
                        &member.version,
                        member.version_inferred,
                        &member.revision,
                        origins_for_dirs(preview, &member.legacy_dirs),
                    );
                    builds.push(build);
                }
            }
        }
        builds.push(anchor_build);
    }

    builds.sort_by(|a, b| a.name.cmp(&b.name));
    let skills = builds
        .into_iter()
        .map(|build| {
            let mut variants: Vec<LibraryVariant> = build
                .variants
                .into_iter()
                .map(|(name, versions)| LibraryVariant {
                    name,
                    targets: Vec::new(),
                    recommended: None,
                    versions: versions
                        .into_iter()
                        .map(|(version, (version_inferred, revisions))| LibraryVersion {
                            version,
                            version_inferred,
                            revisions: revisions
                                .into_iter()
                                .map(|(revision, origins)| LibraryRevision {
                                    revision,
                                    imported_at: created_at.to_string(),
                                    origins,
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect();
            variants.sort_by(|a, b| {
                if a.name == "general" && b.name != "general" {
                    std::cmp::Ordering::Less
                } else if b.name == "general" && a.name != "general" {
                    std::cmp::Ordering::Greater
                } else {
                    a.name.cmp(&b.name)
                }
            });
            LibrarySkill {
                name: build.name,
                categories: build
                    .categories
                    .into_iter()
                    .map(|name| LibraryCategory { name, locked: true })
                    .collect(),
                variants,
            }
        })
        .collect();
    let categories: BTreeSet<String> = preview
        .categories
        .iter()
        .map(|category| category.category.clone())
        .collect();

    let mut index = LibraryIndex {
        format_version: 1,
        created_at: created_at.to_string(),
        migration: Some(LibraryMigrationRecord {
            backup: backup_name.to_string(),
            legacy_fingerprint: legacy_fingerprint.to_string(),
            preview_id: preview_id.to_string(),
            decisions: decisions.clone(),
        }),
        categories: categories.into_iter().collect(),
        category_presets_applied: false,
        category_renames: Default::default(),
        skills,
    };
    crate::library_recommend::fill_missing_recommendations(&mut index);
    index
}

/// 复制技能内容树（跳过 .git，Unix 上保留符号链接）并返回其修订文件清单。
pub(crate) fn copy_content_tree(source: &Path, content: &Path) -> AppResult<Vec<RevisionFile>> {
    crate::storable_names::reject_unstorable_tree(source, content)?;
    fs::create_dir_all(content)?;
    let mut files = Vec::new();
    let skip_git = |entry: &walkdir::DirEntry| {
        !(entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git")
    };
    for entry in WalkDir::new(source)
        .follow_links(false)
        .into_iter()
        .filter_entry(skip_git)
    {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        let path = entry.path();
        if path == source {
            continue;
        }
        let relative = path
            .strip_prefix(source)
            .map_err(|error| AppError::Message(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        let destination = content.join(&relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&destination)?;
        } else if entry.file_type().is_symlink() {
            let target = fs::read_link(path)?;
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &destination)?;
            #[cfg(not(unix))]
            return Err(AppError::Message(format!(
                "暂不支持在此平台复制符号链接：{relative}"
            )));
            let target_bytes = target.to_string_lossy().as_bytes().to_vec();
            files.push(RevisionFile {
                path: relative,
                sha256: sha256_bytes(&target_bytes),
                size: target_bytes.len() as u64,
            });
        } else if entry.file_type().is_file() {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let bytes = fs::read(path)?;
            fs::write(&destination, &bytes)?;
            files.push(RevisionFile {
                path: relative,
                sha256: sha256_bytes(&bytes),
                size: bytes.len() as u64,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OutsideLink {
    pub path: String,
    pub target: String,
}

/// 在技能目录内逐段词法解析路径：遇到符号链接就按相对目标继续，绝不访问 root 之外。
pub(crate) fn symlink_stays_inside(root: &Path, relative: &str) -> bool {
    let mut pending: VecDeque<OsString> = VecDeque::new();
    for component in Path::new(relative).components() {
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
                    continue;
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

/// 列出内容树中解析后越出内容目录的符号链接；不跟随链接读取目标内容。
pub(crate) fn outside_symlinks(content: &Path) -> AppResult<Vec<OutsideLink>> {
    let mut links = Vec::new();
    let skip_git = |entry: &walkdir::DirEntry| {
        !(entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git")
    };
    for entry in WalkDir::new(content)
        .follow_links(false)
        .into_iter()
        .filter_entry(skip_git)
    {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        if !entry.file_type().is_symlink() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(content)
            .map_err(|error| AppError::Message(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        if !symlink_stays_inside(content, &relative) {
            let target = fs::read_link(entry.path())?.to_string_lossy().to_string();
            links.push(OutsideLink {
                path: relative,
                target,
            });
        }
    }
    links.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(links)
}

/// 复制一个修订内容（跳过 .git）并写 revision.json；返回文件数。
pub(crate) fn copy_revision(
    source: &Path,
    revision_dir: &Path,
    revision: &str,
) -> AppResult<usize> {
    let source = &crate::hash::resolve_dir_source(source);
    let files = copy_content_tree(source, &revision_dir.join("content"))?;
    let index = RevisionIndex {
        format_version: 1,
        revision: revision.to_string(),
        files,
    };
    let count = index.files.len();
    fs::write(
        revision_dir.join("revision.json"),
        serde_json::to_string_pretty(&index)?,
    )?;
    Ok(count)
}

fn migration_failure(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!(
        "迁移失败：{reason}；已恢复到迁移前状态，未留下资源库"
    ))
}

fn migration_failure_reason(error: &AppError) -> String {
    let text = error.to_string();
    text.strip_prefix("迁移失败：")
        .and_then(|text| text.strip_suffix("；已恢复到迁移前状态，未留下资源库"))
        .unwrap_or(text.as_str())
        .to_string()
}

/// 注入值可用逗号列出多个名称，每个名称都须完全一致。
pub(crate) fn fail_point_from(active: bool, value: Option<&str>, name: &str) -> bool {
    active && value.is_some_and(|value| value.split(',').any(|item| item == name))
}

pub(crate) fn fail_point(name: &str) -> AppResult<()> {
    // 预览在影子副本上跑同一段代码：失败只注入真正的执行。
    if crate::change_gate::in_shadow() {
        return Ok(());
    }
    let value = std::env::var("SKILLS_MANAGER_TEST_FAIL_POINT").ok();
    if fail_point_from(crate::isolation::is_active(), value.as_deref(), name) {
        return Err(AppError::Message(format!("测试注入的失败：{name}")));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceGate {
    Ready,
    MigrationPending,
}

/// CLI、stdio MCP、桌面正常模式在构造 AppService 之前共用的判定：
/// 有旧版数据且资源库未初始化（needs_preview）时返回 MigrationPending，不做任何写入；
/// 没有旧版数据且资源库未初始化（与 needs_preview 的旧版数据部分互为补集）时先初始化空资源库再返回 Ready。
pub fn service_gate(loc: &LegacyLocations) -> AppResult<ServiceGate> {
    if needs_preview(loc) {
        return Ok(ServiceGate::MigrationPending);
    }
    if !library_initialized(loc) && !has_legacy_data(loc) {
        init_empty_library(loc)?;
    }
    crate::revision_guard::protect_existing_revisions(loc);
    Ok(ServiceGate::Ready)
}

/// 全新安装初始化空资源库：staging 与 confirm_migration 同形，最后原子 rename 提交。
fn init_empty_library(loc: &LegacyLocations) -> AppResult<()> {
    check_isolation_containment(loc)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging_root = loc
        .data_dir
        .join("migration")
        .join(format!(".library-staging-{}", &id[..8]));
    let staging_library = staging_root.join("library");
    let library_target = loc.data_dir.join("library");

    let result = (|| -> AppResult<()> {
        fs::create_dir_all(&staging_library)?;
        let index = LibraryIndex {
            format_version: 1,
            created_at: chrono::Utc::now().to_rfc3339(),
            migration: None,
            categories: Vec::new(),
            category_presets_applied: false,
            category_renames: Default::default(),
            skills: Vec::new(),
        };
        fs::write(
            staging_library.join("library.json"),
            serde_json::to_string_pretty(&index)?,
        )?;
        fs::rename(&staging_library, &library_target)?;
        Ok(())
    })();

    match result {
        Ok(()) => {
            let _ = fs::remove_dir_all(&staging_root);
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&staging_root);
            if library_initialized(loc) {
                // 并发初始化抢先完成：本进程无需再写入，直接视为成功。
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

/// 确认迁移：所有拒绝都发生在第一次写入前；写入先进入 staging，最后原子 rename 提交。
/// 确认迁移前的全部校验；返回备份目录、预览与指纹，不写任何东西。
pub(crate) fn check_migration(
    loc: &LegacyLocations,
    request: &ConfirmRequest,
) -> AppResult<(PathBuf, MigrationPreview, String)> {
    let (backup_name, fingerprint_hex) = parse_preview_id(&request.preview_id)?;
    let expected_fingerprint = format!("sha256:{fingerprint_hex}");
    let scan = scan_legacy(loc)?;
    if scan.fingerprint != expected_fingerprint {
        return Err(AppError::Message(
            "旧版数据在预览之后发生了变化，预览编号已失效，之前的选择作废；请重新运行 migration-preview"
                .to_string(),
        ));
    }
    let backup = validate_backup(loc, &backup_name, &expected_fingerprint)?;
    let preview = preview_from_backup(loc, &backup, true)?;
    validate_decisions(&preview, &request.decisions)?;
    Ok((backup, preview, expected_fingerprint))
}

pub fn confirm_migration(
    loc: &LegacyLocations,
    request: &ConfirmRequest,
) -> AppResult<ConfirmOutcome> {
    check_isolation_containment(loc)?;
    let library_target = loc.data_dir.join("library");
    if library_initialized(loc) {
        return Ok(ConfirmOutcome::AlreadyInitialized {
            library: library_target.to_string_lossy().to_string(),
        });
    }
    let (backup, preview, expected_fingerprint) = check_migration(loc, request)?;
    let (backup_name, _) = parse_preview_id(&request.preview_id)?;

    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging_root = loc
        .data_dir
        .join("migration")
        .join(format!(".library-staging-{}", &id[..8]));
    let staging_library = staging_root.join("library");
    let staging_harness_tags = staging_root.join("harness-tags.json");
    let harness_target = loc.data_dir.join("harness-tags.json");
    let harness_previous = staging_root.join("harness-tags.json.prev");
    let mut harness_original_saved = false;
    let mut harness_committed = false;
    let mut library_committed = false;

    let result = (|| -> AppResult<(usize, usize)> {
        fs::create_dir_all(&staging_library).map_err(migration_failure)?;
        fail_point("confirm:staging").map_err(migration_failure)?;

        // 所有预览修订（含冲突组成员）都不可变入库；来源取该修订最小 legacyDir。
        let mut revision_sources: BTreeMap<String, String> = BTreeMap::new();
        for skill in &preview.skills {
            revision_sources
                .entry(skill.revision.clone())
                .and_modify(|legacy_dir| {
                    if skill.legacy_dir < *legacy_dir {
                        *legacy_dir = skill.legacy_dir.clone();
                    }
                })
                .or_insert_with(|| skill.legacy_dir.clone());
        }
        let mut first_revision = true;
        for (revision, legacy_dir) in &revision_sources {
            let Some(hex) = revision.strip_prefix("sha256:") else {
                return Err(migration_failure(format!("修订格式无效：{revision}")));
            };
            let revision_dir = staging_library.join("revisions").join(hex);
            copy_revision(
                &backup.join("hub").join(legacy_dir),
                &revision_dir,
                revision,
            )
            .map_err(migration_failure)?;
            let actual =
                revision_fingerprint(&revision_dir.join("content")).map_err(migration_failure)?;
            if actual != *revision {
                return Err(migration_failure(format!(
                    "修订 {revision} 重建后指纹不一致"
                )));
            }
            // 随暂存目录一起提交；保护失败不影响迁移，下次启动重试。
            let _ = crate::revision_guard::protect_revision(&revision_dir);
            if first_revision {
                first_revision = false;
                fail_point("confirm:revisions").map_err(migration_failure)?;
            }
        }

        let created_at = chrono::Utc::now().to_rfc3339();
        let index = build_library_index(
            &preview,
            &backup_name,
            &expected_fingerprint,
            &request.preview_id,
            &request.decisions,
            &created_at,
        );
        fs::write(
            staging_library.join("library.json"),
            serde_json::to_string_pretty(&index)?,
        )
        .map_err(migration_failure)?;
        fail_point("confirm:index").map_err(migration_failure)?;

        let harness_tags = serde_json::json!({
            "formatVersion": 1,
            "harnessTags": preview.harness_tags,
        });
        fs::write(
            &staging_harness_tags,
            serde_json::to_string_pretty(&harness_tags)?,
        )
        .map_err(migration_failure)?;

        if harness_target.exists() {
            fs::rename(&harness_target, &harness_previous).map_err(migration_failure)?;
            harness_original_saved = true;
        }
        fs::rename(&staging_harness_tags, &harness_target).map_err(migration_failure)?;
        harness_committed = true;
        fail_point("confirm:harness-tags").map_err(migration_failure)?;

        if library_target.exists() {
            return Err(migration_failure("data/library 在迁移过程中已存在"));
        }
        fs::rename(&staging_library, &library_target).map_err(migration_failure)?;
        library_committed = true;
        fail_point("confirm:commit").map_err(migration_failure)?;

        if harness_original_saved {
            let archive_name = format!(
                "harness-tags-replaced-{}-{}.json",
                chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            );
            fs::rename(
                &harness_previous,
                loc.data_dir.join("migration").join(archive_name),
            )
            .map_err(migration_failure)?;
        }
        fs::remove_dir_all(&staging_root).map_err(migration_failure)?;

        Ok((index.skills.len(), revision_sources.len()))
    })();

    match result {
        Ok((skills, revisions)) => Ok(ConfirmOutcome::Migrated {
            library: library_target.to_string_lossy().to_string(),
            skills,
            revisions,
            harness_tags: harness_target.to_string_lossy().to_string(),
        }),
        Err(error) => {
            if library_committed {
                let _ = crate::revision_guard::remove_tree(&library_target);
            }
            if harness_committed {
                let _ = fs::remove_file(&harness_target);
            }
            let mut harness_restored = true;
            if harness_original_saved && harness_previous.exists() {
                harness_restored = fs::rename(&harness_previous, &harness_target).is_ok();
            }
            if harness_restored {
                let _ = crate::revision_guard::remove_tree(&staging_root);
                Err(error)
            } else {
                Err(AppError::Message(format!(
                    "迁移失败：{}；自动恢复未能完成，原 harness-tags.json 保留在 {}",
                    migration_failure_reason(&error),
                    harness_previous.display()
                )))
            }
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackPlan {
    pub backup: String,
    #[serde(skip)]
    pub backup_path: PathBuf,
    #[serde(skip)]
    pub backup_name: String,
    #[serde(skip)]
    pub legacy_fingerprint: String,
    #[serde(flatten)]
    pub left_behind: LeftBehind,
}

/// 新版装到 Harness 的内容：回退不改动 Harness，也带不走这些记录，所以要在回退前列出。
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftBehind {
    pub harness_installs: Vec<LeftBehindInstall>,
    pub mcp_writes: Vec<serde_json::Value>,
    /// 读不出来的记录：不能据此断言没有安装。
    pub unreadable_records: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftBehindInstall {
    pub skill: String,
    pub target: String,
    pub target_name: String,
    pub path: String,
    /// 链接安装指向资源库，资源库移走后就会失效。
    pub linked: bool,
    pub next: String,
}

impl LeftBehind {
    fn read(loc: &LegacyLocations) -> Self {
        let mut left = Self::default();
        match crate::library_install::install_records(loc) {
            Ok(records) => {
                left.harness_installs = records
                    .into_iter()
                    .map(|record| LeftBehindInstall {
                        next: format!(
                            "library-distribute {} --remove {}",
                            record.skill, record.target
                        ),
                        linked: record.method != "copy",
                        skill: record.skill,
                        target: record.target,
                        target_name: record.target_name,
                        path: record.path,
                    })
                    .collect();
            }
            Err(error) => left
                .unreadable_records
                .push(format!("library-installs.json：{error}")),
        }
        match crate::maintenance_skills::records(&loc.data_dir) {
            Ok(records) => {
                left.harness_installs
                    .extend(records.into_iter().map(|record| LeftBehindInstall {
                        next: format!(
                            "maintenance-skills-distribute --remove {}={}",
                            record.skill, record.target
                        ),
                        linked: false,
                        skill: record.skill,
                        target: record.target,
                        target_name: record.target_name,
                        path: record.path,
                    }))
            }
            Err(error) => left
                .unreadable_records
                .push(format!("{}：{error}", crate::maintenance_skills::FILE)),
        }
        match crate::mcp_distribution::written_entries(&loc.data_dir) {
            Ok(writes) => left.mcp_writes = writes,
            Err(error) => left
                .unreadable_records
                .push(format!("library-mcp-installs.json：{error}")),
        }
        left
    }

    pub fn is_empty(&self) -> bool {
        self.harness_installs.is_empty()
            && self.mcp_writes.is_empty()
            && self.unreadable_records.is_empty()
    }

    /// 一句话概括，给桌面回退后的提示用。
    fn summary(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut text = format!(
            "回退没有改动 Harness：{} 个新版技能安装和 {} 个 MCP 写入仍留在原处，链接安装已失效，需要自行清理。",
            self.harness_installs.len(),
            self.mcp_writes.len()
        );
        if !self.unreadable_records.is_empty() {
            text.push_str("部分安装记录无法读取，请自行检查各 Harness。");
        }
        Some(text)
    }
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RollbackOutcome {
    RolledBack {
        backup: String,
        replaced: String,
        /// 原链接已不在且无权限重建，只能以普通文件恢复的路径（仅 Windows）。
        #[serde(skip_serializing_if = "Vec::is_empty")]
        restored_as_files: Vec<String>,
        #[serde(flatten)]
        left_behind: LeftBehind,
    },
}

impl RollbackOutcome {
    /// 桌面重启后的一次性提示。
    pub fn notice(&self) -> String {
        let Self::RolledBack {
            restored_as_files,
            left_behind,
            ..
        } = self;
        let mut text =
            "已回退到迁移前的旧版数据和旧中枢；新版资源库已移到回退存档并标记为未初始化。"
                .to_string();
        if !restored_as_files.is_empty() {
            text.push_str(&format!(
                "以下链接没有权限重建，已恢复为内容相同的普通文件：{}。",
                restored_as_files.join("、")
            ));
        }
        if let Some(summary) = left_behind.summary() {
            text.push_str(&summary);
        }
        text
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackManifest {
    files: Vec<RollbackManifestFile>,
    #[serde(default)]
    links: Vec<RollbackManifestLink>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackManifestFile {
    path: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollbackManifestLink {
    path: String,
    target: String,
    #[serde(default)]
    directory: bool,
    #[serde(default)]
    materialized: bool,
}

/// 备份链接的恢复安排。
#[derive(Default)]
struct RestoredLinks {
    /// 原链接仍在当前数据里：换入备份后把它原样移回，不必重建（Windows 重建符号链接要特殊权限）。
    reuse: Vec<String>,
    as_files: Vec<String>,
}

fn rollback_refusal(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!(
        "无法回退：备份缺失或损坏（{reason}），当前数据未做任何改动"
    ))
}

fn rollback_failure(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("回退失败：{reason}；已恢复到回退前状态"))
}

fn rollback_failure_reason(error: &AppError) -> String {
    let text = error.to_string();
    text.strip_prefix("回退失败：")
        .and_then(|text| text.strip_suffix("；已恢复到回退前状态"))
        .unwrap_or(text.as_str())
        .to_string()
}

/// 只读回退检查：资源库记录、备份存在性与 manifest/files 校验；不做任何写入。
pub fn rollback_plan(loc: &LegacyLocations) -> AppResult<RollbackPlan> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，没有可回退的迁移".to_string(),
        ));
    }
    let index_path = loc.data_dir.join("library/library.json");
    let text = fs::read_to_string(&index_path)
        .map_err(|error| AppError::Message(format!("资源库记录损坏：{error}，无法确定备份")))?;
    let index: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("资源库记录损坏：{error}，无法确定备份")))?;
    let migration = index.get("migration").ok_or_else(|| {
        AppError::Message("资源库记录损坏：缺少 migration，无法确定备份".to_string())
    })?;
    if migration.is_null() {
        return Err(AppError::Message(
            "新版资源库是全新安装时创建的，没有旧版数据备份，无需也无法回退".to_string(),
        ));
    }
    let backup_name = migration
        .get("backup")
        .and_then(|value| value.as_str())
        .ok_or_else(|| {
            AppError::Message("资源库记录损坏：缺少 migration.backup，无法确定备份".to_string())
        })?
        .to_string();
    let legacy_fingerprint = migration
        .get("legacyFingerprint")
        .and_then(|value| value.as_str())
        .ok_or_else(|| {
            AppError::Message(
                "资源库记录损坏：缺少 migration.legacyFingerprint，无法确定备份".to_string(),
            )
        })?
        .to_string();
    let backup_path = validate_backup(loc, &backup_name, &legacy_fingerprint).map_err(|error| {
        let message = error.to_string();
        let mut reason = message.as_str();
        if let Some(stripped) = reason.strip_prefix("备份缺失或损坏：") {
            reason = stripped;
        }
        if let Some(stripped) = reason.strip_suffix("，未做任何改动") {
            reason = stripped;
        }
        rollback_refusal(reason)
    })?;
    Ok(RollbackPlan {
        backup: backup_path.to_string_lossy().to_string(),
        backup_path,
        backup_name,
        legacy_fingerprint,
        left_behind: LeftBehind::read(loc),
    })
}

fn read_rollback_manifest(backup: &Path) -> AppResult<RollbackManifest> {
    let text = fs::read_to_string(backup.join("manifest.json"))
        .map_err(|error| rollback_failure(format!("manifest 不可读：{error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| rollback_failure(format!("manifest 无法解析：{error}")))
}

fn copy_file_verified(source: &Path, destination: &Path, expected_sha256: &str) -> AppResult<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = fs::read(source)?;
    fs::write(destination, &bytes)?;
    let copied = fs::read(destination)?;
    if sha256_bytes(&copied) != expected_sha256 {
        return Err(AppError::Message(format!(
            "备份副本校验不一致：{}",
            source.display()
        )));
    }
    Ok(())
}

/// 把备份内容放入 staging/data 与 staging/hub：文件按 manifest 校验，空目录随备份树恢复，链接按 manifest 重建。
fn stage_backup_contents(
    loc: &LegacyLocations,
    backup: &Path,
    staging: &Path,
    manifest: &RollbackManifest,
) -> AppResult<RestoredLinks> {
    let expected: BTreeMap<&str, &str> = manifest
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.sha256.as_str()))
        .collect();
    for prefix in ["data", "hub"] {
        let source_root = backup.join(prefix);
        let staging_root = staging.join(prefix);
        fs::create_dir_all(&staging_root)?;
        if !source_root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&source_root).follow_links(false) {
            let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
            let path = entry.path();
            if path == source_root {
                continue;
            }
            let relative = path
                .strip_prefix(&source_root)
                .map_err(|error| AppError::Message(error.to_string()))?;
            let destination = staging_root.join(relative);
            if entry.file_type().is_dir() {
                fs::create_dir_all(&destination)?;
            } else if entry.file_type().is_file() {
                let backup_relative = path
                    .strip_prefix(backup)
                    .map_err(|error| AppError::Message(error.to_string()))?
                    .to_string_lossy()
                    .replace('\\', "/");
                let Some(hash) = expected.get(backup_relative.as_str()) else {
                    return Err(AppError::Message(format!(
                        "备份文件未列入 manifest：{backup_relative}"
                    )));
                };
                copy_file_verified(path, &destination, hash)?;
            }
        }
    }
    let mut restored = RestoredLinks::default();
    for link in &manifest.links {
        let Some(staging_path) = safe_backup_file_path(staging, &link.path) else {
            return Err(AppError::Message(format!(
                "备份链接路径不安全：{}",
                link.path
            )));
        };
        if !link.materialized && fs::symlink_metadata(&staging_path).is_ok() {
            return Err(AppError::Message(format!(
                "备份链接与文件冲突：{}",
                link.path
            )));
        }
        if let Some(parent) = staging_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if cfg!(windows) && original_link_in_place(loc, link) {
            if link.materialized {
                remove_entry(&staging_path)?;
            }
            restored.reuse.push(link.path.clone());
            continue;
        }
        if !link.materialized {
            create_link(Path::new(&link.target), link.directory, &staging_path).map_err(
                |error| {
                    AppError::Message(format!(
                        "无法重建链接 {} → {}：{error}",
                        link.path, link.target
                    ))
                },
            )?;
            continue;
        }
        // 先在旁边建好链接再替换普通文件副本，建不成时副本原样留用。
        let probe = staging.join(".restored-link");
        if create_link(Path::new(&link.target), link.directory, &probe).is_ok() {
            remove_entry(&staging_path)?;
            fs::rename(&probe, &staging_path)?;
        } else {
            restored.as_files.push(link.path.clone());
        }
    }
    Ok(restored)
}

/// 当前数据里同一位置的链接是否就是备份时记录的那一个。
fn original_link_in_place(loc: &LegacyLocations, link: &RollbackManifestLink) -> bool {
    live_path(loc, &link.path).is_some_and(|path| {
        fs::read_link(path).is_ok_and(|target| target.to_string_lossy() == link.target.as_str())
    })
}

/// `data/…`、`hub/…` 形式的备份路径对应的当前位置。
fn live_path(loc: &LegacyLocations, relative: &str) -> Option<PathBuf> {
    if let Some(rest) = relative.strip_prefix("data/") {
        safe_backup_file_path(&loc.data_dir, rest)
    } else {
        safe_backup_file_path(&loc.hub_dir, relative.strip_prefix("hub/")?)
    }
}

#[cfg(unix)]
fn create_link(target: &Path, _directory: bool, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, destination)
}

/// 目录链接在没有符号链接权限时改用目录联接；联接只能保存绝对路径。
#[cfg(windows)]
fn create_link(target: &Path, directory: bool, destination: &Path) -> std::io::Result<()> {
    if !directory {
        return std::os::windows::fs::symlink_file(target, destination);
    }
    match crate::hash::create_dir_symlink(target, destination) {
        Err(_) if target.is_absolute() => crate::hash::create_dir_junction(target, destination),
        result => result,
    }
}

#[cfg(not(any(unix, windows)))]
fn create_link(_target: &Path, _directory: bool, _destination: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("此平台不支持链接"))
}

#[cfg(windows)]
fn is_directory_link(meta: &fs::Metadata) -> bool {
    std::os::windows::fs::FileTypeExt::is_symlink_dir(&meta.file_type())
}

#[cfg(not(windows))]
fn is_directory_link(_meta: &fs::Metadata) -> bool {
    false
}

#[derive(Debug)]
struct MoveRecord {
    source: PathBuf,
    destination: PathBuf,
}

fn is_cross_device(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(18) // EXDEV
    }
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(17) // ERROR_NOT_SAME_DEVICE
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = error;
        false
    }
}

fn remove_entry(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        // 跨卷移动资源库时，源目录里有受保护的修订。
        crate::revision_guard::remove_tree(path)
    } else if is_directory_link(&meta) {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn copy_entry_recursive(source: &Path, destination: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(source)?;
        create_link(&target, is_directory_link(&meta), destination)?;
    } else if meta.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_entry_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else if meta.is_file() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
    }
    Ok(())
}

/// rename 优先；只在跨卷错误时递归复制并删除源。权限等其他错误原样失败。
fn move_entry_filesystem(source: &Path, destination: &Path) -> std::io::Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if is_cross_device(&error) => {
            // 目标卷可能不区分大小写；必须在复制并删除来源之前拒绝。
            crate::storable_names::reject_unstorable_tree(source, destination)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            if let Err(copy_error) = copy_entry_recursive(source, destination) {
                let _ = remove_entry(destination);
                return Err(copy_error);
            }
            if let Err(remove_error) = remove_entry(source) {
                let _ = remove_entry(destination);
                return Err(remove_error);
            }
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn journaled_move(
    source: &Path,
    destination: &Path,
    journal: &mut Vec<MoveRecord>,
) -> AppResult<()> {
    move_entry_filesystem(source, destination)
        .map_err(|error| rollback_failure(format!("移动 {} 失败：{error}", source.display())))?;
    journal.push(MoveRecord {
        source: source.to_path_buf(),
        destination: destination.to_path_buf(),
    });
    Ok(())
}

fn undo_journal(journal: &[MoveRecord]) -> bool {
    let mut all_succeeded = true;
    for record in journal.iter().rev() {
        if fs::symlink_metadata(&record.destination).is_ok()
            && move_entry_filesystem(&record.destination, &record.source).is_err()
        {
            all_succeeded = false;
        }
    }
    all_succeeded
}

fn swap_top_level(
    current_root: &Path,
    staging_root: &Path,
    replaced_root: &Path,
    exclusions: &[&str],
    journal: &mut Vec<MoveRecord>,
) -> AppResult<()> {
    fs::create_dir_all(replaced_root).map_err(rollback_failure)?;
    if current_root.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(current_root)
            .map_err(rollback_failure)?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if exclusions.iter().any(|excluded| name == *excluded) {
                continue;
            }
            journaled_move(&path, &replaced_root.join(&name), journal)?;
        }
    }
    if staging_root.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(staging_root)
            .map_err(rollback_failure)?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap_or_default();
            journaled_move(&path, &current_root.join(name), journal)?;
        }
    }
    Ok(())
}

/// 执行回退。所有移动写入日志；任何错误都逆序撤销并删除整个 rollback 工作目录。
pub fn rollback(loc: &LegacyLocations) -> AppResult<RollbackOutcome> {
    let plan = rollback_plan(loc)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let rollbacks_root = loc.data_dir.join("migration").join("rollbacks");
    let rollbacks_preexisted = rollbacks_root.exists();
    let rollback_root = rollbacks_root.join(format!("{stamp}-{}", &id[..8]));
    let staging = rollback_root.join("staging");
    let replaced = rollback_root.join("replaced");
    let mut journal: Vec<MoveRecord> = Vec::new();
    let hub_preexisted = loc.hub_dir.exists();

    let result = (|| -> AppResult<Vec<String>> {
        fs::create_dir_all(&staging).map_err(rollback_failure)?;
        fs::create_dir_all(&replaced).map_err(rollback_failure)?;
        let manifest = read_rollback_manifest(&plan.backup_path)?;
        let links = stage_backup_contents(loc, &plan.backup_path, &staging, &manifest)
            .map_err(rollback_failure)?;
        fail_point("rollback:staged").map_err(rollback_failure)?;

        swap_top_level(
            &loc.data_dir,
            &staging.join("data"),
            &replaced.join("data"),
            &[
                "migration",
                "webview",
                "catalog-repositories",
                crate::change_gate::DIR,
            ],
            &mut journal,
        )?;
        fail_point("rollback:data").map_err(rollback_failure)?;

        if !loc.hub_dir.exists() {
            fs::create_dir_all(&loc.hub_dir).map_err(rollback_failure)?;
        }
        swap_top_level(
            &loc.hub_dir,
            &staging.join("hub"),
            &replaced.join("hub"),
            &[],
            &mut journal,
        )?;
        for relative in &links.reuse {
            if let Some(destination) = live_path(loc, relative) {
                journaled_move(&replaced.join(relative), &destination, &mut journal)?;
            }
        }
        fail_point("rollback:hub").map_err(rollback_failure)?;

        let record = serde_json::json!({
            "rolledBackAt": chrono::Utc::now().to_rfc3339(),
            "backup": plan.backup,
            "replaced": replaced.to_string_lossy(),
            "leftBehind": plan.left_behind,
        });
        fs::write(
            rollback_root.join("rollback.json"),
            serde_json::to_string_pretty(&record)?,
        )
        .map_err(rollback_failure)?;
        fs::remove_dir_all(&staging).map_err(rollback_failure)?;
        Ok(links.as_files)
    })();

    match result {
        Ok(restored_as_files) => {
            // 存档不再是资源库：解除保护，方便用户查看后自行删除。
            crate::revision_guard::unprotect_tree(&replaced.join("data/library/revisions"));
            Ok(RollbackOutcome::RolledBack {
                backup: plan.backup,
                replaced: replaced.to_string_lossy().to_string(),
                restored_as_files,
                left_behind: plan.left_behind,
            })
        }
        Err(error) => {
            let recovered = undo_journal(&journal);
            if !hub_preexisted && loc.hub_dir.exists() {
                let _ = fs::remove_dir(&loc.hub_dir);
            }
            if recovered {
                let _ = fs::remove_dir_all(&rollback_root);
                if !rollbacks_preexisted && rollbacks_root.exists() {
                    let _ = fs::remove_dir(&rollbacks_root);
                }
                Err(error)
            } else {
                Err(AppError::Message(format!(
                    "回退失败：{}；自动恢复未能完成，被替换的数据保留在 {}，请勿删除该目录",
                    rollback_failure_reason(&error),
                    rollback_root.display()
                )))
            }
        }
    }
}

/// 执行桌面重启前请求的回退；无论成败都删除一次性请求文件。
pub fn run_requested_rollback(loc: &LegacyLocations) -> Option<Result<RollbackOutcome, String>> {
    let request_path = loc.data_dir.join("migration").join("rollback-request.json");
    if !request_path.is_file() {
        return None;
    }
    let outcome = rollback(loc).map_err(|error| error.to_string());
    let _ = fs::remove_file(&request_path);
    Some(outcome)
}

/// 只读迁移状态；library 信息读不到时字段为 null，初始化状态仍按目录判定。
pub fn migration_status(loc: &LegacyLocations) -> MigrationStatus {
    let initialized = library_initialized(loc);
    let library_path = loc.data_dir.join("library");
    let library = if initialized {
        let value = fs::read_to_string(library_path.join("library.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        Some(MigrationStatusLibrary {
            path: library_path.to_string_lossy().to_string(),
            created_at: value
                .as_ref()
                .and_then(|value| value.get("createdAt"))
                .and_then(|value| value.as_str())
                .map(str::to_string),
            backup: value
                .as_ref()
                .and_then(|value| value.get("migration"))
                .and_then(|value| value.get("backup"))
                .and_then(|value| value.as_str())
                .map(str::to_string),
        })
    } else {
        None
    };
    MigrationStatus {
        library_initialized: initialized,
        legacy_data_present: crate::legacy_migration::has_legacy_data(loc),
        needs_preview: crate::legacy_migration::needs_preview(loc),
        library,
    }
}

#[cfg(test)]
mod tests {
    use super::fail_point_from;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn outside_symlinks_reports_absolute_targets_even_pointing_inside() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("content");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("SKILL.md"), "body\n").unwrap();
        let absolute_inside = root.join("SKILL.md").to_string_lossy().to_string();
        std::os::unix::fs::symlink(&absolute_inside, root.join("abs-inside")).unwrap();
        std::os::unix::fs::symlink("SKILL.md", root.join("rel-ok")).unwrap();
        let links = super::outside_symlinks(&root).expect("outside_symlinks 应成功");
        let paths: Vec<&str> = links.iter().map(|link| link.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["abs-inside"],
            "绝对目标一律算越界；相对内部链接不算：{links:?}"
        );
    }

    #[test]
    fn undo_journal_reports_failure_without_deleting_destination() {
        let temp = tempfile::tempdir().unwrap();
        let blocked_parent = temp.path().join("blocked-parent");
        fs::write(&blocked_parent, "not a directory").unwrap();
        let destination = temp.path().join("destination");
        fs::create_dir_all(&destination).unwrap();
        let journal = vec![super::MoveRecord {
            source: blocked_parent.join("original"),
            destination: destination.clone(),
        }];

        assert!(!super::undo_journal(&journal));
        assert!(
            destination.is_dir(),
            "恢复失败时不得删除仍在 replaced 中的数据"
        );
    }

    #[test]
    fn run_requested_rollback_absent_or_error_and_always_deletes_request() {
        let temp = tempfile::tempdir().unwrap();
        let loc = crate::legacy_migration::LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        };
        fs::create_dir_all(&loc.data_dir).unwrap();
        assert!(super::run_requested_rollback(&loc).is_none());

        let migration = loc.data_dir.join("migration");
        fs::create_dir_all(&migration).unwrap();
        let request = migration.join("rollback-request.json");
        fs::write(&request, "{}").unwrap();
        let outcome = super::run_requested_rollback(&loc).expect("请求存在时应有结果");
        let error = outcome.expect_err("未初始化资源库时回退应失败");
        assert!(error.contains("新版资源库未初始化"));
        assert!(!request.exists(), "失败也必须删除一次性请求文件");
    }

    #[test]
    fn fail_point_requires_active_isolation_and_exact_name() {
        assert!(!fail_point_from(
            false,
            Some("confirm:commit"),
            "confirm:commit"
        ));
        assert!(!fail_point_from(true, None, "confirm:commit"));
        assert!(!fail_point_from(
            true,
            Some("confirm:index"),
            "confirm:commit"
        ));
        assert!(fail_point_from(
            true,
            Some("confirm:commit"),
            "confirm:commit"
        ));
        let listed = Some("distribution:link,distribution:junction");
        assert!(fail_point_from(true, listed, "distribution:link"));
        assert!(fail_point_from(true, listed, "distribution:junction"));
        assert!(!fail_point_from(true, listed, "distribution:lin"));
        assert!(!fail_point_from(false, listed, "distribution:link"));
    }

    fn gate_locations(temp: &tempfile::TempDir) -> crate::legacy_migration::LegacyLocations {
        crate::legacy_migration::LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        }
    }

    #[test]
    fn service_gate_fresh_initializes_empty_library_then_stays_ready() {
        let temp = tempfile::tempdir().unwrap();
        let loc = gate_locations(&temp);
        fs::create_dir_all(&loc.data_dir).unwrap();
        fs::create_dir_all(&loc.hub_dir).unwrap();

        assert_eq!(
            super::service_gate(&loc).unwrap(),
            super::ServiceGate::Ready
        );
        let index_text = fs::read_to_string(loc.data_dir.join("library/library.json"))
            .expect("空资源库应已创建");
        let index: serde_json::Value = serde_json::from_str(&index_text).unwrap();
        assert_eq!(index["formatVersion"], serde_json::json!(1));
        assert_eq!(index["migration"], serde_json::Value::Null);
        assert_eq!(index["skills"], serde_json::json!([]));
        assert_eq!(index["categories"], serde_json::json!([]));
        assert!(
            !fs::read_dir(loc.data_dir.join("migration"))
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(false),
            "staging 不得残留"
        );

        // 新版自己写入 state.json 后不得误判为旧版数据。
        fs::write(loc.data_dir.join("state.json"), "{}").unwrap();
        assert!(!crate::legacy_migration::needs_preview(&loc));
        assert_eq!(
            super::service_gate(&loc).unwrap(),
            super::ServiceGate::Ready
        );
    }

    #[test]
    fn service_gate_legacy_data_is_pending_without_writes() {
        let temp = tempfile::tempdir().unwrap();
        let loc = gate_locations(&temp);
        fs::create_dir_all(&loc.data_dir).unwrap();
        fs::create_dir_all(&loc.hub_dir).unwrap();
        fs::write(loc.data_dir.join("state.json"), "{}").unwrap();

        assert_eq!(
            super::service_gate(&loc).unwrap(),
            super::ServiceGate::MigrationPending
        );
        assert!(!loc.data_dir.join("library").exists(), "守卫不得创建资源库");
        assert!(
            !loc.data_dir.join("migration").exists(),
            "守卫不得创建 staging"
        );
    }

    #[test]
    fn service_gate_initialized_library_with_legacy_data_is_ready_and_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let loc = gate_locations(&temp);
        let library = loc.data_dir.join("library");
        fs::create_dir_all(&library).unwrap();
        fs::write(library.join("library.json"), "{\"formatVersion\":1}").unwrap();
        fs::write(loc.data_dir.join("state.json"), "{}").unwrap();
        let before = fs::read(library.join("library.json")).unwrap();

        assert_eq!(
            super::service_gate(&loc).unwrap(),
            super::ServiceGate::Ready
        );
        assert_eq!(fs::read(library.join("library.json")).unwrap(), before);
    }
}
