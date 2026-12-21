//! 工单 12：资源库变体的推荐版本：初始自动推荐、读取时的有效推荐与手动改选。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library::{LibraryIndex, LibraryRecommendation, LibraryVariant, RecommendationMode},
};
use serde::Serialize;
use std::cmp::Ordering;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecommendationEntry {
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revision: String,
    pub(crate) mode: RecommendationMode,
    pub(crate) set_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerificationSummary {
    pub(crate) status: VerificationStatus,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) targets: Vec<HistoryTargetVerification>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryTargetVerification {
    pub(crate) target: String,
    pub(crate) target_name: String,
    pub(crate) status: String,
    pub(crate) method: String,
    pub(crate) recorded_at: String,
    pub(crate) target_configured: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum VerificationStatus {
    Passed,
    Failed,
    Unverified,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecommendOutcome {
    pub(crate) status: String,
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) previous: Option<RecommendationEntry>,
    pub(crate) recommended: RecommendationEntry,
}

pub(crate) struct RecommendRequest {
    pub skill: String,
    pub variant: Option<String>,
    pub version: Option<String>,
    pub revision: Option<String>,
}

/// 语义化版本核心：1–3 段纯数字，不足 3 段补 0；预发布标识逐段拆分。
struct SemverCore {
    numbers: [u64; 3],
    prerelease: Option<Vec<String>>,
}

fn parse_semver(text: &str) -> Option<SemverCore> {
    let text = text
        .strip_prefix('v')
        .or_else(|| text.strip_prefix('V'))
        .unwrap_or(text);
    let text = text.split_once('+').map(|(head, _)| head).unwrap_or(text);
    let (core, prerelease) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let segments: Vec<&str> = core.split('.').collect();
    if segments.is_empty() || segments.len() > 3 {
        return None;
    }
    let mut numbers = [0u64; 3];
    for (index, segment) in segments.iter().enumerate() {
        if segment.is_empty() || !segment.chars().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
        numbers[index] = segment.parse().ok()?;
    }
    let prerelease = prerelease.map(|pre| {
        pre.split('.')
            .map(|item| item.to_string())
            .collect::<Vec<String>>()
    });
    if let Some(items) = &prerelease {
        if items
            .iter()
            .any(|item| item.is_empty() || !item.chars().all(|ch| ch.is_ascii_alphanumeric()))
        {
            return None;
        }
    }
    Some(SemverCore {
        numbers,
        prerelease,
    })
}

fn compare_prerelease(a: &[String], b: &[String]) -> Ordering {
    for (left, right) in a.iter().zip(b.iter()) {
        let left_numeric = left.chars().all(|ch| ch.is_ascii_digit());
        let right_numeric = right.chars().all(|ch| ch.is_ascii_digit());
        let ordering = match (left_numeric, right_numeric) {
            (true, true) => left
                .parse::<u64>()
                .unwrap_or(u64::MAX)
                .cmp(&right.parse::<u64>().unwrap_or(u64::MAX)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => left.cmp(right),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.len().cmp(&b.len())
}

/// 时间先后比较：按 RFC3339 解析后比较；解析失败的排在可解析的之后、彼此按字符串比较。
pub(crate) fn compare_timestamps(a: &str, b: &str) -> Ordering {
    let parsed_a = chrono::DateTime::parse_from_rfc3339(a);
    let parsed_b = chrono::DateTime::parse_from_rfc3339(b);
    match (parsed_a, parsed_b) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

///  semver 优先级比较；非语义化版本排在任何语义化版本之下。
/// 优先级相同但字符串不同的按原字符串比较，保证确定性。
pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    let ordering = match (parse_semver(a), parse_semver(b)) {
        (Some(left), Some(right)) => left.numbers.cmp(&right.numbers).then_with(|| {
            match (&left.prerelease, &right.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => compare_prerelease(left, right),
            }
        }),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    };
    ordering.then_with(|| a.cmp(b))
}

struct RevisionCandidate<'a> {
    version: &'a str,
    revision: &'a str,
    imported_at: &'a str,
    min_legacy_dir: Option<&'a str>,
}

fn candidates<'a>(variant: &'a LibraryVariant) -> Vec<RevisionCandidate<'a>> {
    let mut out = Vec::new();
    for version in &variant.versions {
        for revision in &version.revisions {
            let min_legacy_dir = revision
                .origins
                .iter()
                .filter_map(|origin| origin.legacy_dir.as_deref())
                .min();
            out.push(RevisionCandidate {
                version: &version.version,
                revision: &revision.revision,
                imported_at: &revision.imported_at,
                min_legacy_dir,
            });
        }
    }
    out
}

/// 初始推荐：① importedAt 最早；② 并列取版本最高；③ 仍并列取 origins 中最小
/// legacyDir 最小者（无 legacyDir 排后）；④ 再并列取 revision 字符串最小。
pub(crate) fn initial_recommendation(variant: &LibraryVariant) -> Option<LibraryRecommendation> {
    let all = candidates(variant);
    let best = all.iter().min_by(|a, b| {
        compare_timestamps(a.imported_at, b.imported_at)
            .then_with(|| compare_versions(b.version, a.version))
            .then_with(|| match (a.min_legacy_dir, b.min_legacy_dir) {
                (Some(left), Some(right)) => left.cmp(right),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            })
            .then_with(|| a.revision.cmp(b.revision))
    })?;
    Some(LibraryRecommendation {
        version: best.version.to_string(),
        revision: best.revision.to_string(),
        mode: RecommendationMode::Auto,
        set_at: None,
    })
}

/// 为 recommended 缺失且存在修订的变体按初始规则补上推荐。
pub(crate) fn fill_missing_recommendations(index: &mut LibraryIndex) {
    for skill in &mut index.skills {
        for variant in &mut skill.variants {
            if variant.recommended.is_none() {
                variant.recommended = initial_recommendation(variant);
            }
        }
    }
}

/// 读取时的有效推荐：存了就用存的；没存就按初始规则现场算，不写盘。
pub(crate) fn effective_recommendation(variant: &LibraryVariant) -> Option<RecommendationEntry> {
    let stored = variant
        .recommended
        .clone()
        .or_else(|| initial_recommendation(variant))?;
    let version_entry = variant
        .versions
        .iter()
        .find(|entry| entry.version == stored.version);
    let version_inferred = version_entry
        .map(|entry| entry.version_inferred)
        .unwrap_or(false);
    let imported_at = version_entry
        .and_then(|entry| {
            entry
                .revisions
                .iter()
                .find(|revision| revision.revision == stored.revision)
        })
        .map(|revision| revision.imported_at.clone());
    let set_at = match stored.mode {
        RecommendationMode::Manual => stored.set_at.clone().unwrap_or_default(),
        RecommendationMode::Auto => imported_at.unwrap_or_default(),
    };
    Some(RecommendationEntry {
        version: stored.version,
        version_inferred,
        revision: stored.revision,
        mode: stored.mode,
        set_at,
    })
}

/// 汇总 #10 的按目标验证记录：任一目标当前可验证通过即总体通过，否则任一失败即总体未通过。
pub(crate) fn revision_verification(loc: &LegacyLocations, revision: &str) -> VerificationSummary {
    let entries = crate::variant_verification::revision_verifications(loc, revision);
    let any_passed = entries.iter().any(|entry| {
        crate::variant_verification::revision_verified_for(loc, revision, &entry.record.target)
    });
    let any_failed = entries.iter().any(|entry| entry.record.status == "failed");
    let status = if any_passed {
        VerificationStatus::Passed
    } else if any_failed {
        VerificationStatus::Failed
    } else {
        VerificationStatus::Unverified
    };
    let targets = entries
        .into_iter()
        .map(|entry| HistoryTargetVerification {
            target: entry.record.target,
            target_name: entry.record.target_name,
            status: entry.record.status,
            method: entry.record.method,
            recorded_at: entry.record.recorded_at,
            target_configured: entry.target_configured,
        })
        .collect();
    VerificationSummary { status, targets }
}

/// #30 回收站接入点：版本或修订是否被未清理的 version/variant 回收站项覆盖。
/// version 命中：变体级项覆盖全部版本，版本级项按版本号匹配；revision 命中：项内修订 hex 前缀匹配。
pub(crate) fn version_in_trash(
    loc: &LegacyLocations,
    skill: &str,
    variant: &str,
    version: &str,
    revision: &str,
) -> bool {
    let normalized = crate::util::normalize_title(skill);
    let Ok(items) = crate::library_trash::read_items(loc) else {
        return false;
    };
    let hex = revision.strip_prefix("sha256:").unwrap_or(revision);
    items.iter().any(|item| {
        if item.purged_at.is_some()
            || !matches!(item.kind.as_str(), "version" | "variant")
            || item.normalized.as_deref() != Some(normalized.as_str())
            || item.variant.as_deref() != Some(variant)
        {
            return false;
        }
        let version_hit = !version.is_empty()
            && (item.kind == "variant" || item.version.as_deref() == Some(version));
        let revision_hit = !hex.is_empty()
            && item.entries.iter().any(|entry| {
                entry
                    .revision
                    .strip_prefix("sha256:")
                    .unwrap_or(&entry.revision)
                    .starts_with(hex)
            });
        version_hit || revision_hit
    })
}

fn resolve_revision(text: &str, candidates: &[String]) -> AppResult<String> {
    let hex = text.strip_prefix("sha256:").unwrap_or(text);
    let valid = hex.len() >= 8 && hex.len() <= 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit());
    if !valid {
        return Err(AppError::Message(format!(
            "修订应为 sha256:<64hex>、64 位 hex 或至少 8 位 hex 的唯一前缀：{text}"
        )));
    }
    let matches: Vec<&String> = candidates
        .iter()
        .filter(|revision| {
            revision
                .strip_prefix("sha256:")
                .unwrap_or(revision)
                .starts_with(hex)
        })
        .collect();
    match matches.len() {
        1 => Ok(matches[0].clone()),
        0 => Err(AppError::Message(format!(
            "候选修订中没有匹配 {text} 的修订"
        ))),
        _ => Err(AppError::Message(format!(
            "修订前缀 {text} 不唯一，候选：{}",
            matches
                .iter()
                .map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ))),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryHistory {
    pub(crate) skill: String,
    pub(crate) variants: Vec<LibraryHistoryVariant>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryHistoryVariant {
    pub(crate) name: String,
    pub(crate) targets: Vec<String>,
    pub(crate) recommended: Option<RecommendationEntry>,
    pub(crate) history: Vec<LibraryHistoryEntry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryHistoryEntry {
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revision: String,
    pub(crate) imported_at: String,
    pub(crate) origins: Vec<crate::library::LibraryOrigin>,
    pub(crate) integrity: crate::library_revisions::RevisionIntegrity,
    pub(crate) distributable: bool,
    pub(crate) recommended: bool,
    pub(crate) verification: VerificationSummary,
}

/// 只读历史：按 importedAt 降序（新的在前）；并列时版本降序；再并列 revision 升序。
pub(crate) fn library_history(
    loc: &LegacyLocations,
    name: &str,
    variant: Option<&str>,
) -> AppResult<LibraryHistory> {
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let index = crate::library_revisions::read_index(loc)?;
    let normalized = crate::util::normalize_title(name);
    let skill = index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        .ok_or_else(|| AppError::Message(format!("资源库中没有名为「{name}」的 Skill")))?;

    let mut variants = Vec::new();
    for entry in &skill.variants {
        if let Some(wanted) = variant {
            if entry.name != wanted {
                continue;
            }
        }
        let recommended = effective_recommendation(entry);
        let mut history = Vec::new();
        for version in &entry.versions {
            for revision in &version.revisions {
                let integrity =
                    crate::library_revisions::revision_integrity(loc, &revision.revision);
                history.push(LibraryHistoryEntry {
                    version: version.version.clone(),
                    version_inferred: version.version_inferred,
                    revision: revision.revision.clone(),
                    imported_at: revision.imported_at.clone(),
                    origins: revision.origins.clone(),
                    integrity,
                    distributable: integrity == crate::library_revisions::RevisionIntegrity::Ok,
                    recommended: recommended
                        .as_ref()
                        .is_some_and(|item| item.revision == revision.revision),
                    verification: revision_verification(loc, &revision.revision),
                });
            }
        }
        history.sort_by(|a, b| {
            compare_timestamps(&b.imported_at, &a.imported_at)
                .then_with(|| compare_versions(&b.version, &a.version))
                .then_with(|| a.revision.cmp(&b.revision))
        });
        variants.push(LibraryHistoryVariant {
            name: entry.name.clone(),
            targets: entry.targets.clone(),
            recommended,
            history,
        });
    }
    if variants.is_empty() {
        if let Some(wanted) = variant {
            return Err(AppError::Message(format!(
                "Skill「{}」中没有变体「{wanted}」",
                skill.name
            )));
        }
    }
    Ok(LibraryHistory {
        skill: skill.name.clone(),
        variants,
    })
}

/// 手动改选推荐版本：只原子写 library.json，不动 Harness、state.json、中枢或任何其他文件。
pub(crate) fn set_recommended(
    loc: &LegacyLocations,
    request: &RecommendRequest,
) -> AppResult<RecommendOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let library = loc.data_dir.join("library");
    let mut index = crate::library_revisions::read_index(loc)?;
    fill_missing_recommendations(&mut index);

    let normalized = crate::util::normalize_title(&request.skill);
    let skill_position = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
        .ok_or_else(|| {
            AppError::Message(format!(
                "资源库中没有名为「{}」的 Skill，未做任何改动",
                request.skill
            ))
        })?;
    let variant_name = request
        .variant
        .clone()
        .unwrap_or_else(|| "general".to_string());
    let skill = &mut index.skills[skill_position];
    let has_variant = skill
        .variants
        .iter()
        .any(|variant| variant.name == variant_name);
    if !has_variant {
        let hint = if request.variant.is_none() {
            "；该 Skill 没有 general 变体，请加 --variant 指定变体"
        } else {
            ""
        };
        return Err(AppError::Message(format!(
            "Skill「{}」中没有变体「{variant_name}」{hint}，未做任何改动",
            skill.name
        )));
    }
    if request.version.is_none() && request.revision.is_none() {
        return Err(AppError::Message(
            "请用 --version 指定版本或用 --revision 指定修订，未做任何改动".to_string(),
        ));
    }

    let skill_name = skill.name.clone();
    let variant = skill
        .variants
        .iter()
        .find(|variant| variant.name == variant_name)
        .expect("变体存在");
    let all = candidates(variant);
    if all.is_empty() {
        return Err(AppError::Message(format!(
            "变体「{variant_name}」没有任何修订，未做任何改动"
        )));
    }

    // 回收站判定（#30）：版本/修订已不在索引中时，先查回收站再报「没有」。
    if let Some(version) = &request.version {
        let in_index = variant
            .versions
            .iter()
            .any(|entry| &entry.version == version);
        if !in_index && version_in_trash(loc, &skill_name, &variant_name, version, "") {
            return Err(AppError::Message(
                "该版本已进入回收站，不能设为推荐，未做任何改动".to_string(),
            ));
        }
    }
    if let Some(revision_text) = &request.revision {
        let hex = revision_text
            .strip_prefix("sha256:")
            .unwrap_or(revision_text);
        let in_index = all.iter().any(|candidate| {
            candidate
                .revision
                .strip_prefix("sha256:")
                .unwrap_or(candidate.revision)
                .starts_with(hex)
        });
        if !in_index && version_in_trash(loc, &skill_name, &variant_name, "", revision_text) {
            return Err(AppError::Message(
                "该版本已进入回收站，不能设为推荐，未做任何改动".to_string(),
            ));
        }
    }

    // 候选范围：指定 --version 时只取该版本下的修订，否则取变体全部修订。
    let scoped: Vec<&RevisionCandidate> = if let Some(version) = &request.version {
        if !variant
            .versions
            .iter()
            .any(|entry| &entry.version == version)
        {
            return Err(AppError::Message(format!(
                "变体「{variant_name}」中没有版本「{version}」，未做任何改动"
            )));
        }
        all.iter()
            .filter(|candidate| candidate.version == version.as_str())
            .collect()
    } else {
        all.iter().collect()
    };

    let (version, revision) = match (&request.version, &request.revision) {
        (Some(version), None) => {
            if scoped.len() > 1 {
                let list = scoped
                    .iter()
                    .map(|candidate| candidate.revision.to_string())
                    .collect::<Vec<_>>()
                    .join("、");
                return Err(AppError::Message(format!(
                    "版本「{version}」下有多个修订，请加 --revision 指定其一：{list}；未做任何改动"
                )));
            }
            let candidate = scoped[0];
            (
                candidate.version.to_string(),
                candidate.revision.to_string(),
            )
        }
        (_, Some(revision_text)) => {
            let pool: Vec<String> = scoped
                .iter()
                .map(|candidate| candidate.revision.to_string())
                .collect();
            let revision = resolve_revision(revision_text, &pool)
                .map_err(|error| AppError::Message(format!("{error}，未做任何改动")))?;
            let candidate = scoped
                .iter()
                .find(|candidate| candidate.revision == revision)
                .expect("匹配的修订在候选范围内");
            (
                candidate.version.to_string(),
                candidate.revision.to_string(),
            )
        }
        (None, None) => unreachable!("已校验至少一个"),
    };

    if version_in_trash(loc, &skill_name, &variant_name, &version, &revision) {
        return Err(AppError::Message(
            "该版本已进入回收站，不能设为推荐，未做任何改动".to_string(),
        ));
    }

    let previous = effective_recommendation(variant);
    if previous
        .as_ref()
        .is_some_and(|entry| entry.revision == revision)
    {
        let recommended = previous.clone().expect("当前推荐");
        return Ok(RecommendOutcome {
            status: "unchanged".to_string(),
            skill: skill_name,
            variant: variant_name,
            previous,
            recommended,
        });
    }

    let set_at = chrono::Utc::now().to_rfc3339();
    {
        let variant = skill
            .variants
            .iter_mut()
            .find(|variant| variant.name == variant_name)
            .expect("变体存在");
        variant.recommended = Some(LibraryRecommendation {
            version: version.clone(),
            revision: revision.clone(),
            mode: RecommendationMode::Manual,
            set_at: Some(set_at),
        });
    }
    crate::library_revisions::write_index_atomic(&library, &index)?;

    let variant = index.skills[skill_position]
        .variants
        .iter()
        .find(|variant| variant.name == variant_name)
        .expect("变体存在");
    let recommended = effective_recommendation(variant).expect("改选后必有推荐");
    Ok(RecommendOutcome {
        status: "changed".to_string(),
        skill: skill_name,
        variant: variant_name,
        previous,
        recommended,
    })
}

#[cfg(test)]
mod tests {
    use super::compare_versions;
    use std::cmp::Ordering;

    #[test]
    fn short_core_matches_padded_semver() {
        assert_eq!(
            compare_versions("1.0", "1.0.0"),
            Ordering::Less,
            "同序时按原字符串决胜"
        );
        assert_eq!(compare_versions("1.0.0", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn numeric_segments_compare_numerically() {
        assert_eq!(compare_versions("1.10.0", "1.9.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.9.0", "1.10.0"), Ordering::Less);
    }

    #[test]
    fn prerelease_ranks_below_release() {
        assert_eq!(compare_versions("1.0.0-rc.1", "1.0.0"), Ordering::Less);
    }

    #[test]
    fn prerelease_numeric_identifiers_compare_numerically() {
        assert_eq!(
            compare_versions("1.0.0-rc.2", "1.0.0-rc.10"),
            Ordering::Less
        );
    }

    #[test]
    fn leading_v_is_stripped() {
        assert_eq!(compare_versions("v2.0.0", "1.9.9"), Ordering::Greater);
    }

    #[test]
    fn non_semver_ranks_below_any_semver() {
        assert_eq!(compare_versions("zzz", "0.0.1"), Ordering::Less);
        assert_eq!(compare_versions("latest", "1.0.0"), Ordering::Less);
        assert_eq!(compare_versions("0.0.1", "zzz"), Ordering::Greater);
    }
}
