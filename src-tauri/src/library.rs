//! 新版资源库初始化：由已验证备份与预览构建 staging，成功后原子提交。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{
        check_isolation_containment, library_initialized, preview_from_backup,
        revision_fingerprint, scan_legacy, sha256_bytes, LegacyLocations, MigrationPreview,
        PreviewSource,
    },
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryIndex {
    format_version: u32,
    created_at: String,
    migration: LibraryMigrationRecord,
    categories: Vec<String>,
    skills: Vec<LibrarySkill>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryMigrationRecord {
    backup: String,
    legacy_fingerprint: String,
    preview_id: String,
    decisions: BTreeMap<String, ConflictChoice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibrarySkill {
    name: String,
    categories: Vec<LibraryCategory>,
    variants: Vec<LibraryVariant>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryCategory {
    name: String,
    locked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryVariant {
    name: String,
    targets: Vec<String>,
    versions: Vec<LibraryVersion>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryVersion {
    version: String,
    version_inferred: bool,
    revisions: Vec<LibraryRevision>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryRevision {
    revision: String,
    imported_at: String,
    origins: Vec<LibraryOrigin>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryOrigin {
    legacy_dir: String,
    source: Option<PreviewSource>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionIndex {
    format_version: u32,
    revision: String,
    files: Vec<RevisionFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionFile {
    path: String,
    sha256: String,
    size: u64,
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
    let groups: BTreeSet<&str> = preview
        .name_conflicts
        .iter()
        .map(|conflict| conflict.group.as_str())
        .collect();
    for group in decisions.keys() {
        if !groups.contains(group.as_str()) {
            return Err(AppError::Message(format!("未知的同名组：{group}")));
        }
    }
    let missing: Vec<&str> = groups
        .into_iter()
        .filter(|group| !decisions.contains_key(*group))
        .collect();
    if !missing.is_empty() {
        return Err(AppError::Message(format!(
            "还有同名待决定的技能组未选择：{}（每组可选 history、variant、separate），未做任何改动",
            missing.join("、")
        )));
    }
    Ok(())
}

fn origins_for_dirs(preview: &MigrationPreview, legacy_dirs: &[String]) -> Vec<LibraryOrigin> {
    let mut origins: Vec<LibraryOrigin> = legacy_dirs
        .iter()
        .map(|legacy_dir| LibraryOrigin {
            legacy_dir: legacy_dir.clone(),
            source: preview
                .skills
                .iter()
                .find(|skill| skill.legacy_dir == *legacy_dir)
                .and_then(|skill| skill.source.clone()),
        })
        .collect();
    origins.sort_by(|a, b| a.legacy_dir.cmp(&b.legacy_dir));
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

    // 冲突组按用户决定映射；成员顺序沿用预览（primary 第一个）。
    for conflict in &preview.name_conflicts {
        let Some(choice) = decisions.get(&conflict.group).copied() else {
            continue;
        };
        match choice {
            ConflictChoice::History => {
                let mut build =
                    SkillBuild::new(allocate_skill_name(&conflict.title, &mut used_names));
                apply_categories(&mut build, preview, &conflict.group);
                for member in &conflict.members {
                    build.add_revision(
                        "general",
                        &member.version,
                        member.version_inferred,
                        &member.revision,
                        origins_for_dirs(preview, &member.legacy_dirs),
                    );
                }
                builds.push(build);
            }
            ConflictChoice::Variant => {
                let mut build =
                    SkillBuild::new(allocate_skill_name(&conflict.title, &mut used_names));
                apply_categories(&mut build, preview, &conflict.group);
                for (index, member) in conflict.members.iter().enumerate() {
                    let variant = if index == 0 {
                        "general".to_string()
                    } else {
                        member.legacy_dirs[0].clone()
                    };
                    build.add_revision(
                        &variant,
                        &member.version,
                        member.version_inferred,
                        &member.revision,
                        origins_for_dirs(preview, &member.legacy_dirs),
                    );
                }
                builds.push(build);
            }
            ConflictChoice::Separate => {
                for (index, member) in conflict.members.iter().enumerate() {
                    let desired = if index == 0 {
                        conflict.title.clone()
                    } else {
                        member.legacy_dirs[0].clone()
                    };
                    let mut build = SkillBuild::new(allocate_skill_name(&desired, &mut used_names));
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

    LibraryIndex {
        format_version: 1,
        created_at: created_at.to_string(),
        migration: LibraryMigrationRecord {
            backup: backup_name.to_string(),
            legacy_fingerprint: legacy_fingerprint.to_string(),
            preview_id: preview_id.to_string(),
            decisions: decisions.clone(),
        },
        categories: categories.into_iter().collect(),
        skills,
    }
}

/// 复制一个修订内容（跳过 .git）并写 revision.json；返回文件数。
fn copy_revision(source: &Path, revision_dir: &Path, revision: &str) -> AppResult<usize> {
    let content = revision_dir.join("content");
    fs::create_dir_all(&content)?;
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

pub(crate) fn fail_point_from(active: bool, value: Option<&str>, name: &str) -> bool {
    active && value == Some(name)
}

fn fail_point(name: &str) -> AppResult<()> {
    let value = std::env::var("SKILLS_MANAGER_TEST_FAIL_POINT").ok();
    if fail_point_from(crate::isolation::is_active(), value.as_deref(), name) {
        return Err(AppError::Message(format!("测试注入的失败：{name}")));
    }
    Ok(())
}

/// 确认迁移：所有拒绝都发生在第一次写入前；写入先进入 staging，最后原子 rename 提交。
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
                let _ = fs::remove_dir_all(&library_target);
            }
            if harness_committed {
                let _ = fs::remove_file(&harness_target);
            }
            if harness_original_saved && harness_previous.exists() {
                let _ = fs::rename(&harness_previous, &harness_target);
            }
            let _ = fs::remove_dir_all(&staging_root);
            Err(error)
        }
    }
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

    #[test]
    fn fail_point_requires_active_isolation_and_exact_name() {
        assert!(!fail_point_from(false, Some("confirm:commit"), "confirm:commit"));
        assert!(!fail_point_from(true, None, "confirm:commit"));
        assert!(!fail_point_from(true, Some("confirm:index"), "confirm:commit"));
        assert!(fail_point_from(true, Some("confirm:commit"), "confirm:commit"));
    }
}
