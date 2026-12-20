//! 草稿内容、草稿验证与验证后入库。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{
        check_isolation_containment, library_initialized, revision_fingerprint, LegacyLocations,
    },
    library::{copy_content_tree, LibraryIndex, LibraryOrigin},
    library_revisions::{
        add_prepared_to_library, has_skill_manifest, revision_integrity, source_within_isolation,
        PreparedAddRequest, RevisionIntegrity,
    },
    variant_verification::{
        content_check_from_files, evaluate_content, read_revision_index, scan_content_files,
        validate_target, ManualVerdict, VerificationOutcome, VerificationRecord,
        VerificationSubject,
    },
};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftDetail {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) fingerprint: String,
    pub(crate) created_at: String,
    pub(crate) expires_at: String,
    pub(crate) source: DraftSource,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum DraftSource {
    Revision {
        revision: String,
        skill: String,
        variant: String,
        version: String,
    },
    Folder {
        folder: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftFile {
    format_version: u32,
    id: String,
    created_at: String,
    expires_at: String,
    warned_at: Option<String>,
    source: DraftSource,
    #[serde(default)]
    verifications: Vec<VerificationRecord>,
    #[serde(default)]
    promoted: Vec<PromotedRecord>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromotedRecord {
    revision: String,
    skill: String,
    variant: String,
    version: String,
    at: String,
}

pub struct PromoteRequest {
    pub id: String,
    pub skill: Option<String>,
    pub variant: Option<String>,
    pub targets: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromoteOutcome {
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

fn draft_now() -> chrono::DateTime<Utc> {
    Utc::now()
}

fn now_text(time: chrono::DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn drafts_root(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("drafts")
}

fn valid_id(id: &str) -> bool {
    id.len() == 12
        && id
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase())
}

fn draft_dir(loc: &LegacyLocations, id: &str) -> AppResult<PathBuf> {
    if !valid_id(id) {
        return Err(AppError::Message(format!("草稿不存在：{id}")));
    }
    Ok(drafts_root(loc).join(id))
}

fn draft_json_path(dir: &std::path::Path) -> PathBuf {
    dir.join("draft.json")
}

fn write_draft_atomic(dir: &std::path::Path, draft: &DraftFile) -> AppResult<()> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = dir.join(format!(".draft.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_vec_pretty(draft)?)
        .and_then(|()| fs::rename(&temporary, draft_json_path(dir)));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(Into::into)
}

fn read_draft(loc: &LegacyLocations, id: &str) -> AppResult<(PathBuf, DraftFile)> {
    let dir = draft_dir(loc, id)?;
    let text = fs::read_to_string(draft_json_path(&dir))
        .map_err(|error| AppError::Message(format!("草稿不存在或不可读：{id}（{error}）")))?;
    let draft: DraftFile = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("草稿元数据无法解析：{error}")))?;
    if draft.format_version != 1 || draft.id != id {
        return Err(AppError::Message(format!("草稿元数据无效：{id}")));
    }
    Ok((dir, draft))
}

fn read_library_index(loc: &LegacyLocations) -> AppResult<LibraryIndex> {
    let path = loc.data_dir.join("library").join("library.json");
    let text = fs::read_to_string(&path)
        .map_err(|error| AppError::Message(format!("资源库索引不可读：{error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("资源库索引无法解析：{error}")))
}

fn revision_hex(revision: &str) -> AppResult<&str> {
    let hex = revision.strip_prefix("sha256:").unwrap_or(revision);
    if hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Ok(hex)
    } else {
        Err(AppError::Message(format!("修订不存在：{revision}")))
    }
}

fn find_revision(index: &LibraryIndex, revision: &str) -> Option<(String, String, String)> {
    index.skills.iter().find_map(|skill| {
        skill.variants.iter().find_map(|variant| {
            variant.versions.iter().find_map(|version| {
                version
                    .revisions
                    .iter()
                    .any(|entry| entry.revision == revision)
                    .then(|| {
                        (
                            skill.name.clone(),
                            variant.name.clone(),
                            version.version.clone(),
                        )
                    })
            })
        })
    })
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

fn create_draft_copy(
    loc: &LegacyLocations,
    source_content: &std::path::Path,
    fingerprint: &str,
    source: DraftSource,
) -> AppResult<DraftDetail> {
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let dir = drafts_root(loc).join(&id);
    let content = dir.join("content");
    let now = draft_now();
    let created_at = now_text(now);
    let expires_at = now_text(now + chrono::Duration::days(7));
    let result = (|| -> AppResult<()> {
        fs::create_dir_all(&dir)?;
        copy_content_tree(source_content, &content)?;
        if revision_fingerprint(&content)? != fingerprint {
            return Err(AppError::Message(
                "源内容在创建草稿过程中发生变化".to_string(),
            ));
        }
        let draft = DraftFile {
            format_version: 1,
            id: id.clone(),
            created_at: created_at.clone(),
            expires_at: expires_at.clone(),
            warned_at: None,
            source: source.clone(),
            verifications: Vec::new(),
            promoted: Vec::new(),
        };
        write_draft_atomic(&dir, &draft)
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&dir);
        return Err(error);
    }

    Ok(DraftDetail {
        id,
        path: std::path::absolute(&content)?.to_string_lossy().to_string(),
        fingerprint: fingerprint.to_string(),
        created_at,
        expires_at,
        source,
    })
}

/// 从资源库修订复制一个可编辑草稿；源修订必须先存在且完整，校验失败时不写入。
pub fn create_from_revision(loc: &LegacyLocations, revision: &str) -> AppResult<DraftDetail> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let revision = crate::variant_verification::normalize_revision(revision)?;
    let index = read_library_index(loc)?;
    let Some((skill, variant, version)) = find_revision(&index, &revision) else {
        return Err(AppError::Message(format!("修订不存在：{revision}")));
    };
    if revision_integrity(loc, &revision) != RevisionIntegrity::Ok {
        return Err(AppError::Message(format!(
            "修订 {revision} 完整性不符（指纹不符或缺失），不能创建草稿"
        )));
    }

    let source_content = loc
        .data_dir
        .join("library/revisions")
        .join(revision_hex(&revision)?)
        .join("content");
    create_draft_copy(
        loc,
        &source_content,
        &revision,
        DraftSource::Revision {
            revision: revision.clone(),
            skill,
            variant,
            version,
        },
    )
}

/// 将隔离根目录内的外部文件夹复制为草稿；源文件夹只读。
pub fn import_folder(loc: &LegacyLocations, folder: &std::path::Path) -> AppResult<DraftDetail> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    source_within_isolation(folder)?;
    if !folder.is_dir() || !has_skill_manifest(folder) {
        return Err(AppError::Message(format!(
            "草稿导入来源必须是含 SKILL.md、skill.json、skill.yaml 或 skill.yml 的目录：{}",
            folder.display()
        )));
    }
    let fingerprint = revision_fingerprint(folder)?;
    let folder = std::path::absolute(folder)?.to_string_lossy().to_string();
    create_draft_copy(
        loc,
        std::path::Path::new(&folder),
        &fingerprint,
        DraftSource::Folder {
            folder: folder.clone(),
        },
    )
}

fn record_draft_verification(draft: &mut DraftFile, record: &VerificationRecord) -> bool {
    if let Some(position) = draft
        .verifications
        .iter()
        .position(|entry| entry.target == record.target)
    {
        let existing = &draft.verifications[position];
        if existing.revision == record.revision
            && record.status == "unverified"
            && matches!(existing.status.as_str(), "passed" | "failed")
        {
            return false;
        }
        draft.verifications[position] = record.clone();
    } else {
        draft.verifications.push(record.clone());
    }
    draft
        .verifications
        .sort_by(|a, b| (&a.revision, &a.target).cmp(&(&b.revision, &b.target)));
    true
}

fn draft_content_check(
    loc: &LegacyLocations,
    content_dir: &std::path::Path,
    draft: &DraftFile,
) -> AppResult<crate::variant_verification::ContentCheck> {
    let current_files = scan_content_files(content_dir)?;
    let (previous_revision, previous_files) = match &draft.source {
        DraftSource::Revision { revision, .. } => {
            let files = read_revision_index(loc, revision)?
                .files
                .into_iter()
                .map(|file| (file.path, file.sha256))
                .collect::<BTreeMap<_, _>>();
            (Some(revision.clone()), files)
        }
        DraftSource::Folder { .. } => (None, BTreeMap::new()),
    };
    Ok(content_check_from_files(
        content_dir,
        current_files,
        previous_revision,
        previous_files,
    ))
}

/// 验证草稿当前内容；非待人工结果写入 draft.json。
pub fn verify_draft(
    loc: &LegacyLocations,
    id: &str,
    target: &str,
    manual: Option<ManualVerdict>,
) -> AppResult<VerificationOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let (dir, mut draft) = read_draft(loc, id)?;
    let content_dir = dir.join("content");
    if !content_dir.is_dir() {
        return Err(AppError::Message(format!("草稿内容缺失：{id}")));
    }
    let fingerprint = revision_fingerprint(&content_dir)?;
    let fallback_skill_name = match &draft.source {
        DraftSource::Revision { skill, .. } => skill.clone(),
        DraftSource::Folder { .. } => "draft".to_string(),
    };
    let content = draft_content_check(loc, &content_dir, &draft)?;
    let subject = VerificationSubject {
        fingerprint,
        content_dir: content_dir.clone(),
        fallback_skill_name,
        content,
        subject_label: format!("草稿 {id}（{}）", content_dir.display()),
        record_command: format!("skills-manager draft-verify {id}"),
    };
    let mut outcome = evaluate_content(loc, &subject, target, manual.as_ref())?;
    if outcome.steps.is_none() {
        outcome.recorded = record_draft_verification(&mut draft, &outcome.record);
        write_draft_atomic(&dir, &draft)?;
    }
    Ok(outcome)
}

fn fingerprint_in_library(index: &LibraryIndex, fingerprint: &str) -> bool {
    index.skills.iter().any(|skill| {
        skill.variants.iter().any(|variant| {
            variant.versions.iter().any(|version| {
                version
                    .revisions
                    .iter()
                    .any(|entry| entry.revision == fingerprint)
            })
        })
    })
}

fn existing_variant_targets(
    index: &LibraryIndex,
    skill: &str,
    variant: &str,
) -> Option<Vec<String>> {
    let normalized = crate::util::normalize_title(skill);
    index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        .and_then(|skill| {
            skill
                .variants
                .iter()
                .find(|entry| entry.name == variant)
                .map(|entry| entry.targets.clone())
        })
}

/// 将通过验证的草稿作为通用或专用变体入库；草稿本身保留。
pub fn promote_draft(loc: &LegacyLocations, request: &PromoteRequest) -> AppResult<PromoteOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let (dir, mut draft) = read_draft(loc, &request.id)?;
    let content_dir = dir.join("content");
    if !content_dir.is_dir() {
        return Err(AppError::Message(format!("草稿内容缺失：{}", request.id)));
    }
    let fingerprint = revision_fingerprint(&content_dir)?;
    let index = read_library_index(loc)?;
    if fingerprint_in_library(&index, &fingerprint) {
        return Err(AppError::Message(format!(
            "草稿内容与资源库已有修订 {fingerprint} 相同，不能重复入库，未做任何改动"
        )));
    }

    let (title, detected_version, _, _) =
        crate::skill_scan::read_agent_skill_info(&content_dir, false);
    let version_inferred = detected_version.is_none();
    let version = detected_version.unwrap_or_else(|| "1.0.0".to_string());
    let (default_skill, default_variant, derived_from, folder) = match &draft.source {
        DraftSource::Revision {
            revision,
            skill,
            variant,
            ..
        } => (skill.clone(), variant.clone(), Some(revision.clone()), None),
        DraftSource::Folder { folder } => (
            title.clone(),
            "general".to_string(),
            None,
            Some(folder.clone()),
        ),
    };
    let skill = request.skill.clone().unwrap_or(default_skill);
    let variant = request.variant.clone().unwrap_or(default_variant);
    let targets = request.targets.clone();

    if variant == "general" && !targets.is_empty() {
        return Err(AppError::Message(
            "通用变体不限目标，不能带 --target，未做任何改动".to_string(),
        ));
    }
    for target in &targets {
        validate_target(loc, target)?;
    }
    let effective_targets = if variant == "general" {
        Vec::new()
    } else if let Some(existing) = existing_variant_targets(&index, &skill, &variant) {
        if !targets.is_empty() {
            let left: std::collections::BTreeSet<_> = targets.iter().collect();
            let right: std::collections::BTreeSet<_> = existing.iter().collect();
            if left != right {
                return Err(AppError::Message(format!(
                    "专用变体「{variant}」已有目标 [{}]，--target 必须完全相同，未做任何改动",
                    existing.join("、")
                )));
            }
        }
        existing
    } else {
        if targets.is_empty() {
            return Err(AppError::Message(
                "新专用变体必须至少提供一个 --target，未做任何改动".to_string(),
            ));
        }
        targets.clone()
    };

    let current_records: Vec<&VerificationRecord> = draft
        .verifications
        .iter()
        .filter(|record| record.revision == fingerprint)
        .collect();
    let passed: Vec<&VerificationRecord> = current_records
        .iter()
        .copied()
        .filter(|record| record.status == "passed")
        .collect();
    if passed.is_empty() {
        return Err(AppError::Message(
            "草稿尚未通过任何目标的当前内容验证，不能入库，未做任何改动".to_string(),
        ));
    }
    if variant != "general"
        && !passed.iter().any(|record| {
            effective_targets
                .iter()
                .any(|target| target == &record.target)
        })
    {
        return Err(AppError::Message(format!(
            "专用变体「{variant}」的目标 [{}] 均未通过当前内容验证，不能入库，未做任何改动",
            effective_targets.join("、")
        )));
    }

    let transfer_records = draft
        .verifications
        .iter()
        .filter(|record| {
            record.revision == fingerprint && matches!(record.status.as_str(), "passed" | "failed")
        })
        .cloned()
        .collect::<Vec<_>>();
    let prepared_skill = match &draft.source {
        DraftSource::Revision { .. } => Some(skill.clone()),
        DraftSource::Folder { .. } => request.skill.clone(),
    };

    let outcome = add_prepared_to_library(
        loc,
        &PreparedAddRequest {
            source: content_dir,
            skill: prepared_skill,
            title,
            variant: variant.clone(),
            targets,
            version: version.clone(),
            version_inferred,
            revision: fingerprint.clone(),
            origin: LibraryOrigin {
                legacy_dir: None,
                source: None,
                folder,
                derived_from,
            },
            verifications: transfer_records,
        },
    )?;

    draft.promoted.push(PromotedRecord {
        revision: outcome.revision.clone(),
        skill: outcome.skill.clone(),
        variant: outcome.variant.clone(),
        version: outcome.version.clone(),
        at: now_text(draft_now()),
    });
    write_draft_atomic(&dir, &draft)?;

    Ok(PromoteOutcome {
        status: outcome.status,
        skill: outcome.skill,
        variant: outcome.variant,
        targets: outcome.targets,
        version: outcome.version,
        version_inferred: outcome.version_inferred,
        revision: outcome.revision,
        new_skill: outcome.new_skill,
        new_variant: outcome.new_variant,
    })
}
