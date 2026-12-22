//! 草稿内容、草稿验证与验证后入库。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{
        check_isolation_containment, library_initialized, revision_fingerprint, LegacyLocations,
    },
    library::{copy_content_tree, LibraryIndex, LibraryOrigin, RevisionFile},
    library_revisions::{
        add_prepared_to_library, has_skill_manifest, revision_integrity, source_within_isolation,
        PreparedAddRequest, RevisionIntegrity,
    },
    variant_verification::{
        canonical_target, content_check_from_files, evaluate_content, frontmatter_name,
        read_revision_index, scan_content_files, ManualVerdict, VerificationOutcome,
        VerificationRecord, VerificationSubject,
    },
};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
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
pub(crate) struct PromotedRecord {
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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftNotice {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) expires_at: String,
    pub(crate) message: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanedDraft {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) expires_at: String,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SweepReport {
    pub(crate) notices: Vec<DraftNotice>,
    pub(crate) cleaned: Vec<CleanedDraft>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftListItem {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) created_at: String,
    pub(crate) expires_at: String,
    pub(crate) expiring_soon: bool,
    pub(crate) source: DraftSource,
    pub(crate) fingerprint: String,
    pub(crate) passed_targets: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftListOutcome {
    pub(crate) drafts: Vec<DraftListItem>,
    pub(crate) notices: Vec<DraftNotice>,
    pub(crate) cleaned: Vec<CleanedDraft>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftShowVerification {
    #[serde(flatten)]
    pub(crate) record: VerificationRecord,
    pub(crate) stale: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftShow {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) created_at: String,
    pub(crate) expires_at: String,
    pub(crate) expiring_soon: bool,
    pub(crate) source: DraftSource,
    pub(crate) fingerprint: String,
    pub(crate) files: Vec<RevisionFile>,
    pub(crate) verifications: Vec<DraftShowVerification>,
    pub(crate) promotable: bool,
    pub(crate) blockers: Vec<String>,
    pub(crate) promoted: Vec<PromotedRecord>,
}

pub(crate) fn test_now_from(active: bool, value: Option<&str>) -> Option<DateTime<Utc>> {
    if !active {
        return None;
    }
    value
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|time| time.with_timezone(&Utc))
}

pub(crate) fn draft_now() -> DateTime<Utc> {
    let value = std::env::var("SKILLS_MANAGER_TEST_NOW").ok();
    test_now_from(crate::isolation::is_active(), value.as_deref()).unwrap_or_else(Utc::now)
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

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn draft_display_name(content_dir: &std::path::Path, draft: &DraftFile, id: &str) -> String {
    frontmatter_name(content_dir)
        .or_else(|| match &draft.source {
            DraftSource::Revision { skill, .. } => Some(skill.clone()),
            DraftSource::Folder { .. } => None,
        })
        .unwrap_or_else(|| id.to_string())
}

fn draft_notice(id: &str, name: &str, expires_at: &str) -> DraftNotice {
    DraftNotice {
        id: id.to_string(),
        name: name.to_string(),
        expires_at: expires_at.to_string(),
        message: format!("草稿 {id}（{name}）将于 {expires_at} 自动清理，如需保留请尽快入库"),
    }
}

/// 清理前 24 小时开始提醒；已提醒过的过期草稿在后续 sweep 中删除。
pub fn sweep_drafts(loc: &LegacyLocations, now: DateTime<Utc>) -> AppResult<SweepReport> {
    let root = drafts_root(loc);
    let mut report = SweepReport::default();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(error) => return Err(error.into()),
    };
    let mut dirs = entries.collect::<Result<Vec<_>, _>>()?;
    dirs.sort_by_key(|entry| entry.file_name());
    for entry in dirs {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if !valid_id(&id) {
            continue;
        }
        let Ok((dir, mut draft)) = read_draft(loc, &id) else {
            continue;
        };
        let Some(expires_at) = parse_time(&draft.expires_at) else {
            continue;
        };
        let warning_start = expires_at - Duration::hours(24);
        let name = draft_display_name(&dir.join("content"), &draft, &id);
        if now >= expires_at && draft.warned_at.is_some() {
            fs::remove_dir_all(&dir)?;
            report.cleaned.push(CleanedDraft {
                id,
                name,
                expires_at: draft.expires_at,
            });
        } else if now >= warning_start {
            if draft.warned_at.is_none() {
                draft.warned_at = Some(now_text(now));
                write_draft_atomic(&dir, &draft)?;
            }
            report
                .notices
                .push(draft_notice(&id, &name, &draft.expires_at));
        }
    }
    Ok(report)
}

/// 构造草稿列表条目；不清理、不写 warnedAt，供 CLI sweep 后与只读 MCP 共用。
pub(crate) fn list_draft_items(
    loc: &LegacyLocations,
    now: DateTime<Utc>,
) -> AppResult<Vec<DraftListItem>> {
    let root = drafts_root(loc);
    let mut drafts = Vec::new();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(drafts);
        }
        Err(error) => return Err(error.into()),
    };
    let mut dirs = entries.collect::<Result<Vec<_>, _>>()?;
    dirs.sort_by_key(|entry| entry.file_name());
    for entry in dirs {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if !valid_id(&id) {
            continue;
        }
        let Ok((dir, draft)) = read_draft(loc, &id) else {
            continue;
        };
        let Some(expires_at) = parse_time(&draft.expires_at) else {
            continue;
        };
        let content_dir = dir.join("content");
        let Ok(fingerprint) = revision_fingerprint(&content_dir) else {
            continue;
        };
        let mut passed_targets = draft
            .verifications
            .iter()
            .filter(|record| record.revision == fingerprint && record.status == "passed")
            .map(|record| record.target.clone())
            .collect::<Vec<_>>();
        passed_targets.sort();
        passed_targets.dedup();
        let warning_start = expires_at - Duration::hours(24);
        drafts.push(DraftListItem {
            name: draft_display_name(&content_dir, &draft, &id),
            path: std::path::absolute(&content_dir)?
                .to_string_lossy()
                .to_string(),
            created_at: draft.created_at,
            expires_at: draft.expires_at.clone(),
            expiring_soon: now >= warning_start && now < expires_at,
            source: draft.source,
            fingerprint,
            passed_targets,
            id,
        });
    }
    Ok(drafts)
}

/// 只读列出当前草稿；sweep 结果由调用方传入，保持命令输出与本次清理一致。
pub fn list_drafts(
    loc: &LegacyLocations,
    now: DateTime<Utc>,
    sweep: SweepReport,
) -> AppResult<DraftListOutcome> {
    Ok(DraftListOutcome {
        drafts: list_draft_items(loc, now)?,
        notices: sweep.notices,
        cleaned: sweep.cleaned,
    })
}

fn draft_promotable(records: &[VerificationRecord], fingerprint: &str) -> bool {
    records
        .iter()
        .any(|record| record.revision == fingerprint && record.status == "passed")
}

fn promotion_blockers(records: &[VerificationRecord], fingerprint: &str) -> Vec<String> {
    if draft_promotable(records, fingerprint) {
        return Vec::new();
    }
    if records.is_empty() {
        return vec!["尚未验证任何目标，请先运行 draft-verify".to_string()];
    }
    let mut sorted = records.to_vec();
    sorted.sort_by(|left, right| left.target.cmp(&right.target));
    sorted
        .iter()
        .map(|record| {
            let prefix = format!("{}（{}）", record.target_name, record.target);
            if record.revision != fingerprint {
                return format!("{prefix}验证后内容已变化，需要重新验证");
            }
            match record.status.as_str() {
                "failed" => {
                    let mut reasons = Vec::new();
                    if !record.structure.ok {
                        reasons.extend(record.structure.reasons.iter().cloned());
                    }
                    if let Some(note) = &record.note {
                        reasons.push(note.clone());
                    }
                    if reasons.is_empty() {
                        if let Some(reason) = &record.load.reason {
                            reasons.push(reason.clone());
                        }
                    }
                    let detail = if reasons.is_empty() {
                        "未识别技能".to_string()
                    } else {
                        reasons.join("、")
                    };
                    format!("{prefix}未通过：{detail}")
                }
                "unverified" => {
                    let reason = record
                        .load
                        .reason
                        .clone()
                        .unwrap_or_else(|| "无法确认加载结果".to_string());
                    format!("{prefix}未验证：{reason}")
                }
                _ => format!("{prefix}验证后内容已变化，需要重新验证"),
            }
        })
        .collect()
}

/// 查看草稿内容、文件清单、验证状态与当前能否入库。
pub fn show_draft(loc: &LegacyLocations, id: &str, now: DateTime<Utc>) -> AppResult<DraftShow> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let (dir, draft) = read_draft(loc, id)?;
    let content_dir = dir.join("content");
    if !content_dir.is_dir() {
        return Err(AppError::Message(format!("草稿内容缺失：{id}")));
    }
    let fingerprint = revision_fingerprint(&content_dir)?;
    let files = scan_content_files(&content_dir)?;
    let mut records = draft.verifications.clone();
    records.sort_by(|left, right| left.target.cmp(&right.target));
    let verifications = records
        .iter()
        .cloned()
        .map(|record| {
            let stale = record.revision != fingerprint;
            DraftShowVerification { record, stale }
        })
        .collect::<Vec<_>>();
    let promotable = draft_promotable(&records, &fingerprint);
    let blockers = promotion_blockers(&records, &fingerprint);
    let expires_at = parse_time(&draft.expires_at)
        .ok_or_else(|| AppError::Message(format!("草稿元数据无效：{id}")))?;
    let warning_start = expires_at - Duration::hours(24);
    Ok(DraftShow {
        name: draft_display_name(&content_dir, &draft, id),
        path: std::path::absolute(&content_dir)?
            .to_string_lossy()
            .to_string(),
        created_at: draft.created_at,
        expires_at: draft.expires_at.clone(),
        expiring_soon: now >= warning_start && now < expires_at,
        source: draft.source,
        fingerprint,
        files,
        verifications,
        promotable,
        blockers,
        promoted: draft.promoted,
        id: id.to_string(),
    })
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

/// 把本机安装目录复制为草稿；来源优先记为原始资源库修订，修订不在索引时退化为文件夹来源。
pub(crate) fn create_from_local_edit(
    loc: &LegacyLocations,
    source_content: &std::path::Path,
    fingerprint: &str,
    base_revision: &str,
) -> AppResult<DraftDetail> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    source_within_isolation(source_content)?;
    let index = read_library_index(loc)?;
    let source = match find_revision(&index, base_revision) {
        Some((skill, variant, version)) => DraftSource::Revision {
            revision: base_revision.to_string(),
            skill,
            variant,
            version,
        },
        None => DraftSource::Folder {
            folder: std::path::absolute(source_content)?
                .to_string_lossy()
                .to_string(),
        },
    };
    create_draft_copy(loc, source_content, fingerprint, source)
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
/// 草稿里一个文件的位置：只接受草稿内容目录里的普通相对路径，沿途不得经过链接。
fn draft_file_path(loc: &LegacyLocations, id: &str, relative: &str) -> AppResult<PathBuf> {
    check_isolation_containment(loc)?;
    let (dir, _) = read_draft(loc, id)?;
    let bad = || AppError::Message(format!("草稿文件路径不安全：{relative}，未做任何改动"));
    let unified = relative.replace('\\', "/");
    // Windows 会把冒号当作备用数据流，结尾的点和空格会被去掉。
    let plain = !unified.starts_with('/')
        && !unified.contains(':')
        && !unified.chars().any(char::is_control)
        && unified.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && !part.ends_with(['.', ' '])
        });
    if !plain {
        return Err(bad());
    }
    crate::storable_names::reject_unstorable_names([unified.as_str()], &dir)?;
    let mut path = dir.join("content");
    for part in unified.split('/') {
        path.push(part);
        if crate::hash::is_symlink_path(&path) {
            return Err(bad());
        }
    }
    Ok(path)
}

/// 外部 Agent 修改内容的唯一写入位置：只写指定草稿，资源库与 Harness 不变。
pub(crate) fn write_draft_file(
    loc: &LegacyLocations,
    id: &str,
    relative: &str,
    content: &str,
) -> AppResult<serde_json::Value> {
    const MAX_BYTES: usize = 1024 * 1024;
    if content.len() > MAX_BYTES {
        return Err(AppError::Message(format!(
            "单个草稿文件不能超过 1 MB：{relative}，未做任何改动"
        )));
    }
    let path = draft_file_path(loc, id, relative)?;
    if path.is_dir() {
        return Err(AppError::Message(format!(
            "{relative} 是目录，不能写成文件，未做任何改动"
        )));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, content)?;
    draft_file_result(loc, id, "written", relative)
}

pub(crate) fn delete_draft_file(
    loc: &LegacyLocations,
    id: &str,
    relative: &str,
) -> AppResult<serde_json::Value> {
    let path = draft_file_path(loc, id, relative)?;
    if !path.is_file() {
        return Err(AppError::Message(format!("草稿里没有文件：{relative}")));
    }
    fs::remove_file(&path)?;
    draft_file_result(loc, id, "deleted", relative)
}

pub(crate) fn read_draft_file(
    loc: &LegacyLocations,
    id: &str,
    relative: &str,
) -> AppResult<serde_json::Value> {
    let path = draft_file_path(loc, id, relative)?;
    let bytes = fs::read(&path)
        .map_err(|error| AppError::Message(format!("无法读取草稿文件 {relative}：{error}")))?;
    let content = String::from_utf8(bytes)
        .map_err(|_| AppError::Message(format!("草稿文件 {relative} 不是文本，不能显示")))?;
    Ok(serde_json::json!({"id": id, "path": relative, "content": content}))
}

fn draft_file_result(
    loc: &LegacyLocations,
    id: &str,
    status: &str,
    relative: &str,
) -> AppResult<serde_json::Value> {
    let content = draft_dir(loc, id)?.join("content");
    Ok(serde_json::json!({
        "id": id,
        "status": status,
        "path": relative,
        "fingerprint": revision_fingerprint(&content)?,
        "note": "只改了草稿；入库前需要重新验证，再用 promote_draft 提交",
    }))
}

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
    let mut targets = Vec::new();
    for target in &request.targets {
        targets.push(canonical_target(loc, target)?);
    }
    targets.sort();
    targets.dedup();

    if variant == "general" && !targets.is_empty() {
        return Err(AppError::Message(
            "通用变体不限目标，不能带 --target，未做任何改动".to_string(),
        ));
    }
    let effective_targets = if variant == "general" {
        Vec::new()
    } else if let Some(existing) = existing_variant_targets(&index, &skill, &variant) {
        if !targets.is_empty() {
            if existing.is_empty() {
                return Err(AppError::Message(format!(
                    "变体「{variant}」没有目标，按通用变体对待，不能用 --target 把它改成专用变体（目前没有命令可以修改变体目标）；请去掉 --target 归入这个通用变体，或用新的变体名加 --target 新建专用变体，未做任何改动"
                )));
            }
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
        let blockers = promotion_blockers(&draft.verifications, &fingerprint);
        return Err(AppError::Message(format!(
            "草稿未通过任何目标验证，不能入库：{}。未做任何改动",
            blockers.join("；")
        )));
    }
    if variant != "general"
        && !effective_targets.is_empty()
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
                archive: None,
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

#[cfg(test)]
mod tests {
    use super::test_now_from;

    #[test]
    fn test_now_requires_active_isolation_and_valid_rfc3339() {
        let valid = "2026-01-01T00:00:00Z";
        assert_eq!(test_now_from(false, Some(valid)), None);
        assert_eq!(test_now_from(true, None), None);
        assert_eq!(test_now_from(true, Some("not-a-time")), None);
        assert!(test_now_from(true, Some(valid)).is_some());
    }
}
