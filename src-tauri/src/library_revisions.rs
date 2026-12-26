//! 新版资源库的多修订列表与文件夹入库。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{
        check_isolation_containment, library_initialized, revision_fingerprint, LegacyLocations,
    },
    library::{
        copy_revision, fail_point, LibraryIndex, LibraryOrigin, LibraryRevision, LibrarySkill,
        LibraryVariant, LibraryVersion, RevisionFile, RevisionIndex,
    },
    local_copies::Check,
    variant_verification::{
        passed_verification_targets, pending_targets, record_verification, revision_verifications,
        revision_verified_for, PendingTarget, RevisionVerificationEntry, VerificationRecord,
    },
};
use serde::Serialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RevisionIntegrity {
    Ok,
    Mismatch,
    Missing,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryListing {
    pub(crate) initialized: bool,
    pub(crate) path: Option<String>,
    pub(crate) skills: Vec<LibrarySkillEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySkillEntry {
    pub(crate) name: String,
    /// 推荐修订里 SKILL.md 的简介；没有或读不出时为空。
    pub(crate) description: Option<String>,
    pub(crate) categories: Vec<LibraryCategoryEntry>,
    pub(crate) categories_locked: bool,
    pub(crate) variants: Vec<LibraryVariantEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCategoryEntry {
    pub(crate) name: String,
    pub(crate) locked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryVariantEntry {
    pub(crate) name: String,
    pub(crate) targets: Vec<String>,
    pub(crate) recommended: Option<crate::library_recommend::RecommendationEntry>,
    pub(crate) versions: Vec<LibraryVersionEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryVersionEntry {
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revisions: Vec<LibraryRevisionEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRevisionEntry {
    pub(crate) revision: String,
    pub(crate) imported_at: String,
    pub(crate) origins: Vec<LibraryOrigin>,
    pub(crate) integrity: RevisionIntegrity,
    /// 只读保护是否覆盖整个修订；只在详情中核对。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) write_protected: Option<bool>,
    pub(crate) distributable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) distributable_to: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) files: Option<Vec<RevisionFile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) verifications: Option<Vec<RevisionVerificationEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending_targets: Option<Vec<PendingTarget>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddOutcome {
    pub(crate) status: String,
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revision: String,
    pub(crate) new_skill: bool,
}

pub struct AddRequest {
    pub source: PathBuf,
    pub skill: Option<String>,
    pub(crate) origin: Option<LibraryOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AddTarget {
    Default,
    ExistingVariant { skill: String, variant: String },
    NewVariant { skill: String, variant: String },
    NewSkill { name: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionFileText {
    pub(crate) revision: String,
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

/// 桌面端按需补读的修订文件清单。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionFileList {
    pub(crate) revision: String,
    pub(crate) files: Vec<RevisionFile>,
    pub(crate) write_protected: bool,
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

fn library_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library")
}

fn revision_hex(revision: &str) -> Option<&str> {
    let hex = revision.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit())).then_some(hex)
}

pub(crate) fn read_index(loc: &LegacyLocations) -> AppResult<LibraryIndex> {
    let path = library_path(loc).join("library.json");
    let text = fs::read_to_string(&path)
        .map_err(|error| AppError::Message(format!("资源库索引不可读：{error}")))?;
    let index: LibraryIndex = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("资源库索引无法解析：{error}")))?;
    if index.format_version != 1 {
        return Err(AppError::Message(format!(
            "资源库索引格式版本不受支持：{}",
            index.format_version
        )));
    }
    Ok(index)
}

fn revision_files(loc: &LegacyLocations, revision: &str) -> Vec<RevisionFile> {
    let Some(hex) = revision_hex(revision) else {
        return Vec::new();
    };
    let path = library_path(loc)
        .join("revisions")
        .join(hex)
        .join("revision.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<RevisionIndex>(&text).ok())
        .map(|index| index.files)
        .unwrap_or_default()
}

fn revision_protected(loc: &LegacyLocations, revision: &str) -> bool {
    revision_hex(revision).is_some_and(|hex| {
        crate::revision_guard::is_fully_protected(&library_path(loc).join("revisions").join(hex))
    })
}

/// 详情读到哪一层。
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryDepth {
    /// 列表：只有完整性。
    List,
    /// 桌面详情：另有验证记录；文件清单和只读核对打开「验证与文件」时再读。
    Desktop,
    /// 命令行与 MCP 的详情：全部都有。
    Full,
}

fn revision_entry(
    loc: &LegacyLocations,
    revision: &LibraryRevision,
    variant_targets: &[String],
    general: bool,
    depth: EntryDepth,
    check: &Check,
) -> LibraryRevisionEntry {
    let integrity = check.integrity(loc, &revision.revision);
    let detail = depth != EntryDepth::List;
    let full = depth == EntryDepth::Full;
    let verifications = detail.then(|| revision_verifications(loc, &revision.revision));
    let distributable_to = detail.then(|| {
        passed_verification_targets(loc)
            .into_iter()
            .filter(|target| check.distributable_to(loc, &revision.revision, target))
            .collect()
    });
    let pending_targets =
        detail.then(|| pending_targets(loc, &revision.revision, variant_targets, general));
    LibraryRevisionEntry {
        revision: revision.revision.clone(),
        imported_at: revision.imported_at.clone(),
        origins: revision.origins.clone(),
        integrity,
        write_protected: full.then(|| revision_protected(loc, &revision.revision)),
        distributable: integrity == RevisionIntegrity::Ok,
        distributable_to,
        files: full.then(|| revision_files(loc, &revision.revision)),
        verifications,
        pending_targets,
    }
}

/// 只把元数据当文字读：不跟随链接、只读开头一段，并限制展示长度。
fn skill_description(loc: &LegacyLocations, skill: &LibrarySkill) -> Option<String> {
    const READ_LIMIT: u64 = 64 * 1024;
    const SHOWN: usize = 300;
    let variant = skill
        .variants
        .iter()
        .find(|variant| variant.name == "general")
        .or(skill.variants.first())?;
    let revision = crate::library_recommend::effective_recommendation(variant)?.revision;
    let path = library_path(loc)
        .join("revisions")
        .join(revision_hex(&revision)?)
        .join("content")
        .join("SKILL.md");
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .ok()?
        .take(READ_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let text = crate::manifest::parse_skill_frontmatter(&text)?.description?;
    let words: Vec<&str> = text
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let line = words.join(" ");
    if !crate::skill_scan::is_valid_description(&line) {
        return None;
    }
    if line.chars().count() <= SHOWN {
        return Some(line);
    }
    Some(line.chars().take(SHOWN).collect::<String>() + "…")
}

fn skill_entry(
    loc: &LegacyLocations,
    skill: &LibrarySkill,
    depth: EntryDepth,
    check: &Check,
) -> LibrarySkillEntry {
    LibrarySkillEntry {
        name: skill.name.clone(),
        description: skill_description(loc, skill),
        categories_locked: crate::library_categories::categories_locked(&skill.categories),
        categories: skill
            .categories
            .iter()
            .map(|category| LibraryCategoryEntry {
                name: category.name.clone(),
                locked: category.locked,
            })
            .collect(),
        variants: skill
            .variants
            .iter()
            .map(|variant| LibraryVariantEntry {
                name: variant.name.clone(),
                targets: variant.targets.clone(),
                recommended: crate::library_recommend::effective_recommendation(variant),
                versions: variant
                    .versions
                    .iter()
                    .map(|version| LibraryVersionEntry {
                        version: version.version.clone(),
                        version_inferred: version.version_inferred,
                        revisions: version
                            .revisions
                            .iter()
                            .map(|revision| {
                                revision_entry(
                                    loc,
                                    revision,
                                    &variant.targets,
                                    variant.is_generic(),
                                    depth,
                                    check,
                                )
                            })
                            .collect(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// 只读列出资源库；内容没动过的修订沿用上次的核对结果。
pub fn list_library(loc: &LegacyLocations) -> AppResult<LibraryListing> {
    let path = library_path(loc);
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let check = Check::shown();
    let skills = index
        .skills
        .iter()
        .map(|skill| skill_entry(loc, skill, EntryDepth::List, &check))
        .collect();
    Ok(LibraryListing {
        initialized: true,
        path: Some(path.to_string_lossy().to_string()),
        skills,
    })
}

fn skill_at(loc: &LegacyLocations, name: &str, depth: EntryDepth) -> AppResult<LibrarySkillEntry> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let normalized = crate::util::normalize_title(name);
    let skill = index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        .ok_or_else(|| AppError::Message(format!("资源库中没有名为「{name}」的 Skill")))?;
    Ok(skill_entry(loc, skill, depth, &Check::shown()))
}

/// 按规范化名称只读查看一个 Skill；详情包含 revision.json 中的文件清单。
pub fn show_library_skill(loc: &LegacyLocations, name: &str) -> AppResult<LibrarySkillEntry> {
    skill_at(loc, name, EntryDepth::Full)
}

/// 桌面端详情：验证与可分发目标立即可用，文件清单按需另读。
pub fn library_skill_detail(loc: &LegacyLocations, name: &str) -> AppResult<LibrarySkillEntry> {
    skill_at(loc, name, EntryDepth::Desktop)
}

/// 只读列出一个修订的文件清单与保护状态。
pub fn revision_file_list(loc: &LegacyLocations, revision: &str) -> AppResult<RevisionFileList> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    if revision_hex(revision).is_none() {
        return Err(AppError::Message(format!("修订不存在：{revision}")));
    }
    Ok(RevisionFileList {
        revision: revision.to_string(),
        files: revision_files(loc, revision),
        write_protected: revision_protected(loc, revision),
    })
}

/// 读取修订中列出的一个文本文件；最多返回 256 KiB，路径不得越出修订内容。
pub fn read_revision_file(
    loc: &LegacyLocations,
    revision: &str,
    path: &str,
) -> AppResult<RevisionFileText> {
    const LIMIT: usize = 256 * 1024;

    let relative = Path::new(path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(AppError::Message(format!("非法的修订文件路径：{path}")));
    }
    let Some(hex) = revision_hex(revision) else {
        return Err(AppError::Message(format!("修订不存在：{revision}")));
    };
    let revision_dir = library_path(loc).join("revisions").join(hex);
    let index_text = fs::read_to_string(revision_dir.join("revision.json"))
        .map_err(|error| AppError::Message(format!("修订索引不可读：{error}")))?;
    let index: RevisionIndex = serde_json::from_str(&index_text)
        .map_err(|error| AppError::Message(format!("修订索引无法解析：{error}")))?;
    if !index.files.iter().any(|file| file.path == path) {
        return Err(AppError::Message(format!("修订中没有文件：{path}")));
    }

    let content_dir = revision_dir.join("content");
    let file_path = content_dir.join(relative);
    let components: Vec<_> = relative.components().collect();
    let mut parent = content_dir;
    for component in components.iter().take(components.len().saturating_sub(1)) {
        parent.push(component.as_os_str());
        if fs::symlink_metadata(&parent)
            .ok()
            .is_some_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(AppError::Message(format!(
                "修订文件路径经过符号链接：{path}"
            )));
        }
    }

    if fs::symlink_metadata(&file_path)
        .ok()
        .is_some_and(|metadata| metadata.file_type().is_symlink())
    {
        let target = fs::read_link(&file_path)?;
        let target = target.to_string_lossy().to_string();
        return Ok(RevisionFileText {
            revision: revision.to_string(),
            path: path.to_string(),
            size: target.len() as u64,
            text: format!("符号链接 → {target}"),
            truncated: false,
        });
    }

    let mut file = fs::File::open(&file_path)
        .map_err(|error| AppError::Message(format!("修订文件不可读：{error}")))?;
    let size = file.metadata()?.len();
    let mut bytes = Vec::new();
    file.by_ref()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > LIMIT;
    bytes.truncate(LIMIT);
    Ok(RevisionFileText {
        revision: revision.to_string(),
        path: path.to_string(),
        size,
        text: String::from_utf8_lossy(&bytes).to_string(),
        truncated,
    })
}

/// 修订的内容目录；revision.json 或 content 缺失时没有。
pub(crate) fn existing_content(loc: &LegacyLocations, revision: &str) -> Option<PathBuf> {
    let hex = revision_hex(revision)?;
    let dir = library_path(loc).join("revisions").join(hex);
    let content = dir.join("content");
    (content.is_dir() && dir.join("revision.json").is_file()).then_some(content)
}

/// 现场校验一个修订：revision.json 或 content 缺失为 missing，指纹不符为 mismatch。
pub fn revision_integrity(loc: &LegacyLocations, revision: &str) -> RevisionIntegrity {
    let Some(hex) = revision_hex(revision) else {
        return RevisionIntegrity::Missing;
    };
    let dir = library_path(loc).join("revisions").join(hex);
    let content = dir.join("content");
    if !content.is_dir() || !dir.join("revision.json").is_file() {
        return RevisionIntegrity::Missing;
    }
    match revision_fingerprint(&content) {
        Ok(actual) if actual == revision => RevisionIntegrity::Ok,
        Ok(_) => RevisionIntegrity::Mismatch,
        Err(_) => RevisionIntegrity::Mismatch,
    }
}

pub fn revision_distributable(loc: &LegacyLocations, revision: &str) -> bool {
    revision_integrity(loc, revision) == RevisionIntegrity::Ok
}

/// #16/#17 的分发决策：只有修订完好且该目标已有 passed 验证记录时才可分发。
pub fn revision_distributable_to(loc: &LegacyLocations, revision: &str, target: &str) -> bool {
    revision_distributable(loc, revision) && revision_verified_for(loc, revision, target)
}

fn sort_origins(origins: &mut [LibraryOrigin]) {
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
}

pub(crate) fn sort_index(index: &mut LibraryIndex) {
    index.skills.sort_by(|a, b| a.name.cmp(&b.name));
    for skill in &mut index.skills {
        skill.variants.sort_by(|a, b| {
            if a.name == "general" && b.name != "general" {
                std::cmp::Ordering::Less
            } else if b.name == "general" && a.name != "general" {
                std::cmp::Ordering::Greater
            } else {
                a.name.cmp(&b.name)
            }
        });
        for variant in &mut skill.variants {
            variant.versions.sort_by(|a, b| a.version.cmp(&b.version));
            for version in &mut variant.versions {
                version
                    .revisions
                    .sort_by(|a, b| a.revision.cmp(&b.revision));
                for revision in &mut version.revisions {
                    sort_origins(&mut revision.origins);
                }
            }
        }
    }
}

fn write_index_file(index: &LibraryIndex, path: &std::path::Path) -> AppResult<()> {
    fs::write(path, serde_json::to_string_pretty(index)?)?;
    Ok(())
}

/// 在资源库目录内写临时文件并 rename 覆盖索引，避免留下半个 JSON。
pub(crate) fn write_index_atomic(library: &std::path::Path, index: &LibraryIndex) -> AppResult<()> {
    if let Some(data_dir) = library.parent() {
        crate::library_history::capture(data_dir);
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = library.join(format!(".library.json.tmp-{}", &id[..8]));
    let result = write_index_file(index, &temporary)
        .and_then(|()| fs::rename(&temporary, library.join("library.json")).map_err(Into::into));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    if result.is_ok() {
        if let Some(data_dir) = library.parent() {
            crate::library_history::capture(data_dir);
        }
    }
    result
}

pub(crate) fn source_within_isolation(source: &std::path::Path) -> AppResult<()> {
    let Some(root) = crate::isolation::root() else {
        return Ok(());
    };
    let root = fs::canonicalize(root)?;
    let source = fs::canonicalize(source).map_err(|error| {
        AppError::Message(format!(
            "隔离模式下只能从隔离根目录内入库：{}（无法解析：{error}）",
            source.display()
        ))
    })?;
    if !source.starts_with(&root) {
        return Err(AppError::Message(format!(
            "隔离模式下只能从隔离根目录内入库：{}",
            source.display()
        )));
    }
    Ok(())
}

pub(crate) fn has_skill_manifest(source: &std::path::Path) -> bool {
    ["SKILL.md", "skill.json", "skill.yaml", "skill.yml"]
        .iter()
        .any(|name| source.join(name).is_file())
}

fn add_failure(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("入库失败：{reason}；已恢复，未留下不完整的修订"))
}

pub(crate) fn cleanup_staging(staging_root: &std::path::Path, staging_base: &std::path::Path) {
    let _ = crate::revision_guard::remove_tree(staging_root);
    if staging_base
        .read_dir()
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false)
    {
        let _ = fs::remove_dir(staging_base);
    }
}

pub(crate) struct PreparedAddRequest {
    pub(crate) source: PathBuf,
    pub(crate) skill: Option<String>,
    pub(crate) title: String,
    pub(crate) variant: String,
    pub(crate) targets: Vec<String>,
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revision: String,
    pub(crate) origin: LibraryOrigin,
    pub(crate) verifications: Vec<VerificationRecord>,
}

pub(crate) struct PreparedAddOutcome {
    pub(crate) status: String,
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) targets: Vec<String>,
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revision: String,
    pub(crate) new_skill: bool,
    pub(crate) new_variant: bool,
}

fn same_targets(left: &[String], right: &[String]) -> bool {
    let left: std::collections::BTreeSet<_> = left.iter().collect();
    let right: std::collections::BTreeSet<_> = right.iter().collect();
    left == right
}

/// 已确定元数据的内容入库：通用与专用变体共用同一 staging/rename/index 提交路径。
pub(crate) fn add_prepared_to_library(
    loc: &LegacyLocations,
    request: &PreparedAddRequest,
) -> AppResult<PreparedAddOutcome> {
    add_prepared_to_library_at(loc, request, &AddTarget::Default)
}

/// 按指定归并目标入库；Default 保持 library-add 与专用变体入库的原有行为，
/// 其余目标供同名比较的 --decide 使用（变体名取自目标）。
pub(crate) fn add_prepared_to_library_at(
    loc: &LegacyLocations,
    request: &PreparedAddRequest,
    target: &AddTarget,
) -> AppResult<PreparedAddOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    source_within_isolation(&request.source)?;
    if !request.source.is_dir() || !has_skill_manifest(&request.source) {
        return Err(AppError::Message(format!(
            "入库来源必须是含 SKILL.md、skill.json、skill.yaml 或 skill.yml 的目录：{}",
            request.source.display()
        )));
    }

    let library = library_path(loc);
    let staging_base = library.join(".staging");
    if staging_base.is_dir() {
        if let Ok(entries) = fs::read_dir(&staging_base) {
            for entry in entries.flatten() {
                let _ = crate::revision_guard::remove_tree(&entry.path());
            }
        }
    }

    let mut index = read_index(loc)?;
    crate::library_recommend::fill_missing_recommendations(&mut index);
    let title = request.title.clone();
    let version_inferred = request.version_inferred;
    let version = request.version.clone();
    let revision = request.revision.clone();
    let origin = request.origin.clone();
    let mut variant_name = request.variant.clone();
    let targets = request.targets.clone();

    if variant_name == "general" && !targets.is_empty() {
        return Err(AppError::Message(
            "通用变体不限目标，不能带 --target，未做任何改动".to_string(),
        ));
    }

    let normalized = crate::util::normalize_title(&title);
    let mut new_skill = false;
    let skill_position = match target {
        AddTarget::Default => {
            if let Some(name) = &request.skill {
                let wanted = crate::util::normalize_title(name);
                index
                    .skills
                    .iter()
                    .position(|skill| crate::util::normalize_title(&skill.name) == wanted)
                    .ok_or_else(|| {
                        AppError::Message(format!("资源库中没有名为「{name}」的 Skill"))
                    })?
            } else if let Some(position) = index
                .skills
                .iter()
                .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
            {
                let existing = &index.skills[position].name;
                return Err(AppError::Message(format!(
                    "资源库已有同名 Skill「{existing}」；如确认是同一技能请加 --skill {existing}（不会自动合并同名技能），未做任何改动"
                )));
            } else {
                if crate::maintenance_skills::is_reserved(&title) {
                    return Err(crate::maintenance_skills::reserved_error(&title));
                }
                new_skill = true;
                index.skills.push(LibrarySkill {
                    name: title.clone(),
                    categories: Vec::new(),
                    variants: Vec::new(),
                });
                index.skills.len() - 1
            }
        }
        AddTarget::ExistingVariant { skill, variant } => {
            let wanted = crate::util::normalize_title(skill);
            let position = index
                .skills
                .iter()
                .position(|entry| crate::util::normalize_title(&entry.name) == wanted)
                .ok_or_else(|| AppError::Message(format!("资源库中没有名为「{skill}」的 Skill")))?;
            let wanted_variant = crate::util::normalize_title(variant);
            variant_name = index.skills[position]
                .variants
                .iter()
                .find(|entry| crate::util::normalize_title(&entry.name) == wanted_variant)
                .ok_or_else(|| {
                    AppError::Message(format!(
                        "Skill「{}」中没有变体「{variant}」",
                        index.skills[position].name
                    ))
                })?
                .name
                .clone();
            position
        }
        AddTarget::NewVariant { skill, variant } => {
            let wanted = crate::util::normalize_title(skill);
            let position = index
                .skills
                .iter()
                .position(|entry| crate::util::normalize_title(&entry.name) == wanted)
                .ok_or_else(|| AppError::Message(format!("资源库中没有名为「{skill}」的 Skill")))?;
            let wanted_variant = crate::util::normalize_title(variant);
            if index.skills[position]
                .variants
                .iter()
                .any(|entry| crate::util::normalize_title(&entry.name) == wanted_variant)
            {
                return Err(AppError::Message(format!(
                    "Skill「{}」中已有变体「{variant}」",
                    index.skills[position].name
                )));
            }
            index.skills[position].variants.push(LibraryVariant {
                name: variant.clone(),
                targets: Vec::new(),
                recommended: None,
                versions: Vec::new(),
            });
            variant_name = variant.clone();
            position
        }
        AddTarget::NewSkill { name } => {
            let wanted = crate::util::normalize_title(name);
            if index
                .skills
                .iter()
                .any(|entry| crate::util::normalize_title(&entry.name) == wanted)
            {
                return Err(AppError::Message(format!(
                    "资源库已有同名 Skill「{name}」，未做任何改动"
                )));
            }
            if crate::maintenance_skills::is_reserved(name) {
                return Err(crate::maintenance_skills::reserved_error(name));
            }
            new_skill = true;
            index.skills.push(LibrarySkill {
                name: name.clone(),
                categories: Vec::new(),
                variants: Vec::new(),
            });
            index.skills.len() - 1
        }
    };
    let new_variant_target = matches!(target, AddTarget::NewVariant { .. });

    let skill_name;
    let outcome_targets;
    let mut new_variant = new_variant_target;
    let duplicate: Option<(usize, usize)> = {
        let skill = &mut index.skills[skill_position];
        skill_name = skill.name.clone();
        if let Some(existing_variant) = skill
            .variants
            .iter()
            .find(|variant| variant.name == variant_name)
        {
            if variant_name != "general" {
                if !targets.is_empty() && existing_variant.targets.is_empty() {
                    return Err(AppError::Message(format!(
                        "变体「{variant_name}」没有目标，按通用变体对待，不能用 --target 把它改成专用变体（目前没有命令可以修改变体目标）；请去掉 --target 归入这个通用变体，或用新的变体名加 --target 新建专用变体，未做任何改动"
                    )));
                }
                if !targets.is_empty() && !same_targets(&targets, &existing_variant.targets) {
                    return Err(AppError::Message(format!(
                        "专用变体「{variant_name}」已有目标 [{}]，--target 必须完全相同，未做任何改动",
                        existing_variant.targets.join("、")
                    )));
                }
            }
        } else {
            if variant_name != "general" && targets.is_empty() {
                return Err(AppError::Message(
                    "新专用变体必须至少提供一个 --target，未做任何改动".to_string(),
                ));
            }
            skill.variants.push(LibraryVariant {
                name: variant_name.clone(),
                targets: targets.clone(),
                recommended: None,
                versions: Vec::new(),
            });
            new_variant = true;
        }
        let variant = skill
            .variants
            .iter_mut()
            .find(|variant| variant.name == variant_name)
            .expect("入库变体");
        outcome_targets = variant.targets.clone();
        variant
            .versions
            .iter()
            .enumerate()
            .find_map(|(version_index, version_entry)| {
                version_entry
                    .revisions
                    .iter()
                    .position(|entry| entry.revision == revision)
                    .map(|revision_index| (version_index, revision_index))
            })
    };

    if let Some((version_index, revision_index)) = duplicate {
        if revision_integrity(loc, &revision) != RevisionIntegrity::Ok {
            return Err(AppError::Message(format!(
                "修订 {revision} 的磁盘内容与指纹不符（或缺失），拒绝覆盖已入库修订，未做任何改动"
            )));
        }
        let skill = &mut index.skills[skill_position];
        let variant = skill
            .variants
            .iter_mut()
            .find(|variant| variant.name == variant_name)
            .expect("入库变体");
        let version_entry = &mut variant.versions[version_index];
        let existing = &mut version_entry.revisions[revision_index];
        let mut changed = false;
        if !existing.origins.iter().any(|item| item == &origin) {
            existing.origins.push(origin.clone());
            sort_origins(&mut existing.origins);
            changed = true;
        }
        let outcome = PreparedAddOutcome {
            status: "duplicate".to_string(),
            skill: skill_name,
            variant: variant_name,
            targets: outcome_targets,
            version: version_entry.version.clone(),
            version_inferred: version_entry.version_inferred,
            revision,
            new_skill,
            new_variant,
        };
        if changed {
            sort_index(&mut index);
            write_index_atomic(&library, &index)?;
        }
        return Ok(outcome);
    }

    {
        let skill = &mut index.skills[skill_position];
        let variant = skill
            .variants
            .iter_mut()
            .find(|variant| variant.name == variant_name)
            .expect("入库变体");
        if !variant
            .versions
            .iter()
            .any(|entry| entry.version == version)
        {
            variant.versions.push(LibraryVersion {
                version: version.clone(),
                version_inferred,
                revisions: Vec::new(),
            });
        }
    }

    let revision_hex = revision_hex(&revision).expect("指纹格式").to_string();
    let revision_dir = library.join("revisions").join(&revision_hex);
    let imported_at = chrono::Utc::now().to_rfc3339();

    if revision_dir.exists() {
        if revision_integrity(loc, &revision) != RevisionIntegrity::Ok {
            return Err(AppError::Message(format!(
                "修订 {revision} 的磁盘内容与指纹不符（或缺失），拒绝覆盖已入库修订，未做任何改动"
            )));
        }
        let skill = &mut index.skills[skill_position];
        let variant = skill
            .variants
            .iter_mut()
            .find(|variant| variant.name == variant_name)
            .expect("入库变体");
        let version_entry = variant
            .versions
            .iter_mut()
            .find(|entry| entry.version == version)
            .expect("版本条目");
        version_entry.revisions.push(LibraryRevision {
            revision: revision.clone(),
            imported_at,
            origins: vec![origin],
        });
        sort_index(&mut index);
        crate::library_recommend::fill_missing_recommendations(&mut index);
        for record in &request.verifications {
            let mut record = record.clone();
            record.revision = revision.clone();
            record_verification(loc, &record)?;
        }
        write_index_atomic(&library, &index)?;
        return Ok(PreparedAddOutcome {
            status: "added".to_string(),
            skill: skill_name,
            variant: variant_name,
            targets: outcome_targets,
            version,
            version_inferred,
            revision,
            new_skill,
            new_variant,
        });
    }

    crate::change_gate::check_new_revision(&revision)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging_root = staging_base.join(&id[..8]);
    let staging_revision = staging_root.join("rev");
    let mut created_revision = false;

    let result = (|| -> AppResult<()> {
        fs::create_dir_all(&staging_root).map_err(add_failure)?;
        copy_revision(&request.source, &staging_revision, &revision).map_err(add_failure)?;
        fail_point("library-add:staging").map_err(add_failure)?;
        let copied =
            revision_fingerprint(&staging_revision.join("content")).map_err(add_failure)?;
        if copied != revision {
            return Err(add_failure("源内容在入库过程中发生变化"));
        }
        // 先保护再提交，资源库里不出现未受保护的新修订；保护失败不影响入库，下次启动重试。
        let _ = crate::revision_guard::protect_revision(&staging_revision);
        fs::create_dir_all(library.join("revisions")).map_err(add_failure)?;
        fs::rename(&staging_revision, &revision_dir).map_err(add_failure)?;
        created_revision = true;
        fail_point("library-add:revision").map_err(add_failure)?;

        let skill = &mut index.skills[skill_position];
        let variant = skill
            .variants
            .iter_mut()
            .find(|variant| variant.name == variant_name)
            .expect("入库变体");
        let version_entry = variant
            .versions
            .iter_mut()
            .find(|entry| entry.version == version)
            .expect("版本条目");
        version_entry.revisions.push(LibraryRevision {
            revision: revision.clone(),
            imported_at,
            origins: vec![origin],
        });
        sort_index(&mut index);
        crate::library_recommend::fill_missing_recommendations(&mut index);
        write_index_file(&index, &staging_root.join("library.json")).map_err(add_failure)?;
        fail_point("library-add:index").map_err(add_failure)?;
        for record in &request.verifications {
            let mut record = record.clone();
            record.revision = revision.clone();
            record_verification(loc, &record).map_err(add_failure)?;
        }
        fs::rename(
            staging_root.join("library.json"),
            library.join("library.json"),
        )
        .map_err(add_failure)?;
        Ok(())
    })();

    cleanup_staging(&staging_root, &staging_base);
    if let Err(error) = result {
        if created_revision {
            let _ = crate::revision_guard::remove_tree(&revision_dir);
        }
        return Err(error);
    }

    Ok(PreparedAddOutcome {
        status: "added".to_string(),
        skill: skill_name,
        variant: variant_name,
        targets: outcome_targets,
        version,
        version_inferred,
        revision,
        new_skill,
        new_variant,
    })
}

/// 文件夹入库：内容寻址、先 staging 校验再原子提交修订与索引。
pub fn add_to_library(loc: &LegacyLocations, request: &AddRequest) -> AppResult<AddOutcome> {
    add_to_library_at(loc, request, &AddTarget::Default)
}

/// 按指定归并目标入库；Default 保持 library-add 的原有行为。
pub(crate) fn add_to_library_at(
    loc: &LegacyLocations,
    request: &AddRequest,
    target: &AddTarget,
) -> AppResult<AddOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    source_within_isolation(&request.source)?;
    if !request.source.is_dir() || !has_skill_manifest(&request.source) {
        return Err(AppError::Message(format!(
            "入库来源必须是含 SKILL.md、skill.json、skill.yaml 或 skill.yml 的目录：{}",
            request.source.display()
        )));
    }
    let (title, detected_version, _, _) =
        crate::skill_scan::read_agent_skill_info(&request.source, false);
    let version_inferred = detected_version.is_none();
    let version = detected_version.unwrap_or_else(|| "1.0.0".to_string());
    crate::storable_names::reject_unstorable_tree(
        &crate::hash::resolve_dir_source(&request.source),
        &loc.data_dir.join("library"),
    )?;
    let revision = revision_fingerprint(&request.source)?;
    let folder = std::path::absolute(&request.source)?
        .to_string_lossy()
        .to_string();
    let origin = request.origin.clone().unwrap_or(LibraryOrigin {
        legacy_dir: None,
        source: None,
        folder: Some(folder),
        archive: None,
        derived_from: None,
    });
    let outcome = add_prepared_to_library_at(
        loc,
        &PreparedAddRequest {
            source: request.source.clone(),
            skill: request.skill.clone(),
            title,
            variant: "general".to_string(),
            targets: Vec::new(),
            version,
            version_inferred,
            revision,
            origin,
            verifications: Vec::new(),
        },
        target,
    )?;
    Ok(AddOutcome {
        status: outcome.status,
        skill: outcome.skill,
        variant: outcome.variant,
        version: outcome.version,
        version_inferred: outcome.version_inferred,
        revision: outcome.revision,
        new_skill: outcome.new_skill,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    pub(crate) fn revision_fixture(
        files: &[(&str, &[u8])],
    ) -> (tempfile::TempDir, LegacyLocations, String) {
        let temp = tempfile::tempdir().unwrap();
        let loc = LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        };
        let revision = format!("sha256:{}", "a".repeat(64));
        let dir = loc.data_dir.join("library/revisions").join("a".repeat(64));
        fs::create_dir_all(dir.join("content")).unwrap();
        let mut index_files = Vec::new();
        for (path, bytes) in files {
            let target = dir.join("content").join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, bytes).unwrap();
            index_files.push(serde_json::json!({
                "path": path,
                "sha256": "0".repeat(64),
                "size": bytes.len(),
            }));
        }
        fs::write(
            dir.join("revision.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "formatVersion": 1,
                "revision": revision,
                "files": index_files,
            }))
            .unwrap(),
        )
        .unwrap();
        (temp, loc, revision)
    }

    #[test]
    fn read_revision_file_reads_listed_utf8_file() {
        let (_temp, loc, revision) =
            revision_fixture(&[("docs/note.txt", "你好，修订。\n".as_bytes())]);
        let file = read_revision_file(&loc, &revision, "docs/note.txt").expect("读取应成功");
        assert_eq!(file.revision, revision);
        assert_eq!(file.path, "docs/note.txt");
        assert_eq!(file.size, "你好，修订。\n".len() as u64);
        assert_eq!(file.text, "你好，修订。\n");
        assert!(!file.truncated);
    }

    #[test]
    fn read_revision_file_rejects_unlisted_parent_and_absolute_paths() {
        let absolute = if cfg!(windows) {
            "C:/abs.txt"
        } else {
            "/abs.txt"
        };
        let (_temp, loc, revision) = revision_fixture(&[("note.txt", b"note")]);
        for path in ["missing.txt", "../secret.txt", absolute] {
            assert!(
                read_revision_file(&loc, &revision, path).is_err(),
                "{path} 应被拒绝"
            );
        }
    }

    #[test]
    fn read_revision_file_truncates_at_256_kib() {
        let large = vec![b'x'; 256 * 1024 + 17];
        let (_temp, loc, revision) = revision_fixture(&[("large.txt", &large)]);
        let file = read_revision_file(&loc, &revision, "large.txt").expect("读取应成功");
        assert!(file.truncated);
        assert_eq!(file.size, large.len() as u64);
        assert!(file.text.len() <= 256 * 1024);
        assert_eq!(file.text.len(), 256 * 1024);
    }
}

#[cfg(test)]
mod distributable_tests {
    use super::*;
    use std::fs;

    #[test]
    fn revision_distributable_only_for_intact_revision() {
        let temp = tempfile::tempdir().unwrap();
        let loc = LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        };
        let content = loc
            .data_dir
            .join("library/revisions/content-holder/content");
        fs::create_dir_all(&content).unwrap();
        fs::write(content.join("note.txt"), b"intact\n").unwrap();
        let revision = revision_fingerprint(&content).unwrap();
        let hex = revision.strip_prefix("sha256:").unwrap();
        let revision_dir = loc.data_dir.join("library/revisions").join(hex);
        fs::create_dir_all(&revision_dir).unwrap();
        fs::rename(&content, revision_dir.join("content")).unwrap();
        fs::remove_dir_all(loc.data_dir.join("library/revisions/content-holder")).unwrap();
        fs::write(
            revision_dir.join("revision.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "formatVersion": 1,
                "revision": revision,
                "files": [{
                    "path": "note.txt",
                    "sha256": "0".repeat(64),
                    "size": 7,
                }],
            }))
            .unwrap(),
        )
        .unwrap();

        assert!(revision_distributable(&loc, &revision), "完好修订应可分发");
        fs::write(revision_dir.join("content/note.txt"), b"tampered\n").unwrap();
        assert!(!revision_distributable(&loc, &revision), "篡改后不可分发");
        fs::remove_dir_all(revision_dir.join("content")).unwrap();
        assert!(!revision_distributable(&loc, &revision), "缺失后不可分发");
        assert!(
            !revision_distributable(&loc, "not-a-revision"),
            "非法指纹串不可分发"
        );
    }
}

#[cfg(test)]
mod distributable_to_tests {
    use super::*;
    use crate::variant_verification::{ContentCheck, LoadResult, StructureCheck};
    use std::fs;

    fn intact_revision_fixture() -> (tempfile::TempDir, LegacyLocations, String, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let loc = LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        };
        let content = loc
            .data_dir
            .join("library/revisions/content-holder/content");
        fs::create_dir_all(&content).unwrap();
        fs::write(content.join("note.txt"), b"intact\n").unwrap();
        let revision = revision_fingerprint(&content).unwrap();
        let hex = revision.strip_prefix("sha256:").unwrap();
        let revision_dir = loc.data_dir.join("library/revisions").join(hex);
        fs::create_dir_all(&revision_dir).unwrap();
        fs::rename(&content, revision_dir.join("content")).unwrap();
        fs::remove_dir_all(loc.data_dir.join("library/revisions/content-holder")).unwrap();
        fs::write(
            revision_dir.join("revision.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "formatVersion": 1,
                "revision": revision,
                "files": [],
            }))
            .unwrap(),
        )
        .unwrap();
        (temp, loc, revision, revision_dir)
    }

    fn record(revision: &str, target: &str, status: &str, method: &str) -> VerificationRecord {
        VerificationRecord {
            revision: revision.to_string(),
            target: target.to_string(),
            target_name: target.to_string(),
            status: status.to_string(),
            method: method.to_string(),
            structure: StructureCheck {
                ok: true,
                reasons: Vec::new(),
            },
            content: ContentCheck {
                previous_revision: None,
                flags: Vec::new(),
            },
            load: LoadResult {
                status: "recognized".to_string(),
                harness: None,
                harness_version: None,
                skills: Vec::new(),
                reason: None,
            },
            note: None,
            recorded_at: "2026-01-01T00:00:00.000Z".to_string(),
        }
    }

    #[test]
    fn revision_distributable_to_requires_intact_revision_and_passed_target() {
        let (_temp, loc, revision, revision_dir) = intact_revision_fixture();

        assert!(!revision_distributable_to(&loc, &revision, "cursor"));

        record_verification(&loc, &record(&revision, "cursor", "passed", "automatic")).unwrap();
        assert!(revision_distributable_to(&loc, &revision, "cursor"));

        record_verification(&loc, &record(&revision, "trae", "failed", "manual")).unwrap();
        assert!(!revision_distributable_to(&loc, &revision, "trae"));

        record_verification(
            &loc,
            &record(&revision, "opencode", "unverified", "automatic"),
        )
        .unwrap();
        assert!(!revision_distributable_to(&loc, &revision, "opencode"));

        record_verification(&loc, &record(&revision, "custom:abc", "passed", "manual")).unwrap();
        assert!(revision_distributable_to(&loc, &revision, "custom:abc"));

        fs::write(revision_dir.join("content/note.txt"), b"tampered\n").unwrap();
        for target in ["cursor", "trae", "opencode", "custom:abc"] {
            assert!(
                !revision_distributable_to(&loc, &revision, target),
                "篡改后 {target} 不可分发"
            );
        }
    }
}

#[cfg(all(test, unix))]
mod symlink_tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn read_revision_file_does_not_follow_symlinks() {
        let (temp, loc, revision) =
            crate::library_revisions::tests::revision_fixture(&[("link.txt", b"placeholder")]);
        let secret = temp.path().join("secret.txt");
        fs::write(&secret, "SECRET").unwrap();
        let link = loc
            .data_dir
            .join("library/revisions")
            .join("a".repeat(64))
            .join("content/link.txt");
        fs::remove_file(&link).unwrap();
        symlink(&secret, &link).unwrap();

        let file = read_revision_file(&loc, &revision, "link.txt").expect("读取链接应成功");
        let target = secret.to_string_lossy().to_string();
        assert!(!file.text.contains("SECRET"), "不得读出链接目标内容");
        assert_eq!(file.text, format!("符号链接 → {target}"));
        assert!(!file.truncated);
        assert_eq!(file.size, target.len() as u64);
    }
}
