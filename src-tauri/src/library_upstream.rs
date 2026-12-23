//! 工单 23：上游更新检查与批量更新。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, LegacyLocations, PreviewModifiedDiff, PreviewSource},
    library::{LibraryOrigin, LibraryRevision, LibrarySkill, LibraryVariant},
    library_recommend::{compare_timestamps, effective_recommendation},
    library_revisions::{read_index, revision_integrity, RevisionIntegrity},
};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

pub struct UpstreamRequest {
    pub skills: Vec<String>,
    pub preview_id: Option<String>,
    pub select: Vec<String>,
    pub deselect: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamPreview {
    pub executed: bool,
    pub preview_id: String,
    pub skills: Vec<String>,
    pub items: Vec<UpstreamItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<UpstreamSummary>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamSummary {
    pub advanced: usize,
    pub imported: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamItem {
    pub id: String,
    pub skill: String,
    pub variant: String,
    pub source: Option<PreviewSource>,
    pub status: String,
    pub reason: String,
    pub current: Option<UpstreamVersionRef>,
    pub upstream: Option<UpstreamInfo>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<PreviewModifiedDiff>,
    pub selectable: bool,
    pub default_selected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<UpstreamResult>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamVersionRef {
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamInfo {
    pub commit: String,
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
    pub in_library: bool,
    pub passed_targets: Vec<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamRecommended {
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpstreamResult {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommended: Option<UpstreamRecommended>,
}

struct Evaluation {
    skills: Vec<String>,
    items: Vec<UpstreamItem>,
    upstream_dirs: Vec<Option<PathBuf>>,
    _clones: Vec<AppResult<crate::library_import::ClonedRepository>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpstreamFingerprint<'a> {
    format_version: u32,
    skills: &'a [String],
    items: &'a [UpstreamItem],
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

fn unique(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn short_revision(revision: &str) -> String {
    revision
        .strip_prefix("sha256:")
        .unwrap_or(revision)
        .chars()
        .take(12)
        .collect()
}

fn short_commit(commit: &str) -> String {
    commit.chars().take(12).collect()
}

fn revision_content_dir(loc: &LegacyLocations, revision: &str) -> Option<PathBuf> {
    let hex = revision.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit())).then(|| {
        loc.data_dir
            .join("library/revisions")
            .join(hex)
            .join("content")
    })
}

fn revision_source(revision: &LibraryRevision) -> Option<PreviewSource> {
    revision
        .origins
        .iter()
        .filter_map(|origin| origin.source.clone())
        .find(|source| !source.source_url.is_empty())
}

struct TrackedSource {
    source: PreviewSource,
    imported_at: String,
    recommended_has_source: bool,
}

fn revision_entry<'a>(variant: &'a LibraryVariant, revision: &str) -> Option<&'a LibraryRevision> {
    variant
        .versions
        .iter()
        .flat_map(|version| &version.revisions)
        .find(|entry| entry.revision == revision)
}

fn tracked_source(variant: &LibraryVariant, recommended_revision: &str) -> Option<TrackedSource> {
    let mut recommended_source = None;
    let mut latest: Option<(&LibraryRevision, PreviewSource)> = None;
    for version in &variant.versions {
        for revision in &version.revisions {
            let Some(source) = revision_source(revision) else {
                continue;
            };
            if revision.revision == recommended_revision {
                recommended_source = Some((revision, source.clone()));
            }
            let replace = latest.as_ref().is_none_or(|(current, _)| {
                compare_timestamps(&revision.imported_at, &current.imported_at).is_gt()
                    || (compare_timestamps(&revision.imported_at, &current.imported_at).is_eq()
                        && revision.revision > current.revision)
            });
            if replace {
                latest = Some((revision, source));
            }
        }
    }
    let recommended_has_source = recommended_source.is_some();
    let (revision, source) = recommended_source.or(latest)?;
    Some(TrackedSource {
        source,
        imported_at: revision.imported_at.clone(),
        recommended_has_source,
    })
}

fn upstream_dir(clone_dir: &Path, relative_path: Option<&str>) -> Option<PathBuf> {
    let Some(relative_path) = relative_path else {
        return Some(clone_dir.to_path_buf());
    };
    let relative = Path::new(relative_path);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    Some(clone_dir.join(relative))
}

fn revision_in_variant(variant: &LibraryVariant, revision: &str) -> bool {
    variant.versions.iter().any(|version| {
        version
            .revisions
            .iter()
            .any(|entry| entry.revision == revision)
    })
}

fn passed_targets(loc: &LegacyLocations, variant: &LibraryVariant, revision: &str) -> Vec<String> {
    let mut targets: Vec<String> = if variant.is_generic() {
        crate::variant_verification::revision_verifications(loc, revision)
            .iter()
            .map(|entry| entry.record.target.clone())
            .collect()
    } else {
        variant.targets.clone()
    };
    targets
        .retain(|target| crate::variant_verification::revision_verified_for(loc, revision, target));
    targets.sort();
    targets.dedup();
    targets
}

fn evaluate(loc: &LegacyLocations, req: &UpstreamRequest) -> AppResult<Evaluation> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let skills = unique(req.skills.clone());
    let index = read_index(loc)?;
    for skill in &skills {
        if !index.skills.iter().any(|entry| &entry.name == skill) {
            return Err(AppError::Message(format!("资源库中不存在 Skill：{skill}")));
        }
    }
    let filter: BTreeSet<&String> = skills.iter().collect();
    let mut candidates: Vec<(&LibrarySkill, &LibraryVariant)> = index
        .skills
        .iter()
        .filter(|skill| filter.is_empty() || filter.contains(&skill.name))
        .flat_map(|skill| skill.variants.iter().map(move |variant| (skill, variant)))
        .filter(|(_, variant)| {
            variant.versions.iter().any(|version| {
                version.revisions.iter().any(|revision| {
                    revision
                        .origins
                        .iter()
                        .filter_map(|origin| origin.source.as_ref())
                        .any(|source| !source.source_url.is_empty())
                })
            })
        })
        .collect();
    candidates.sort_by(|(skill_a, variant_a), (skill_b, variant_b)| {
        (&skill_a.name, &variant_a.name).cmp(&(&skill_b.name, &variant_b.name))
    });

    let mut clones = Vec::new();
    let mut clone_slots: BTreeMap<(String, Option<String>), usize> = BTreeMap::new();
    let mut items = Vec::new();
    let mut upstream_dirs = Vec::new();
    for (skill, variant) in candidates {
        let Some(recommended) = effective_recommendation(variant) else {
            continue;
        };
        let Some(tracked) = tracked_source(variant, &recommended.revision) else {
            continue;
        };
        let source = tracked.source.clone();
        let key = (source.source_url.clone(), source.git_ref.clone());
        let clone_index = if let Some(index) = clone_slots.get(&key) {
            *index
        } else {
            let clone = crate::library_import::clone_repository(
                &source.source_url,
                source.git_ref.as_deref(),
            );
            clones.push(clone);
            clone_slots.insert(key, clones.len() - 1);
            clones.len() - 1
        };
        let id = format!("{}/{}", skill.name, variant.name);
        let mut item = UpstreamItem {
            id: id.clone(),
            skill: skill.name.clone(),
            variant: variant.name.clone(),
            source: Some(source.clone()),
            status: "failed".to_string(),
            reason: String::new(),
            current: Some(UpstreamVersionRef {
                version: recommended.version.clone(),
                version_inferred: recommended.version_inferred,
                revision: recommended.revision.clone(),
            }),
            upstream: None,
            added: Vec::new(),
            removed: Vec::new(),
            modified: Vec::new(),
            selectable: false,
            default_selected: false,
            result: None,
        };
        let mut item_upstream_dir = None;
        let clone = match &clones[clone_index] {
            Ok(clone) => clone,
            Err(error) => {
                item.reason = error.to_string();
                items.push(item);
                upstream_dirs.push(None);
                continue;
            }
        };
        if let Some(directory) = upstream_dir(&clone.clone_dir, source.relative_path.as_deref()) {
            if !directory.is_dir() {
                item.reason = format!(
                    "来源中已不存在 {}（提交 {}）",
                    source
                        .relative_path
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    short_commit(&clone.commit)
                );
            } else if !crate::library_revisions::has_skill_manifest(&directory) {
                item.reason = format!(
                    "来源中 {} 没有技能清单（提交 {}）",
                    source
                        .relative_path
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    short_commit(&clone.commit)
                );
            } else if let Err(error) = crate::storable_names::reject_lossy_checkout(&directory) {
                item.reason = error.to_string();
            } else {
                let (_, detected_version, _, _) =
                    crate::skill_scan::read_agent_skill_info(&directory, false);
                let version_inferred = detected_version.is_none();
                let version = detected_version.unwrap_or_else(|| "1.0.0".to_string());
                let revision = crate::legacy_migration::revision_fingerprint(&directory)?;
                let in_library = revision_in_variant(variant, &revision);
                let passed = if in_library {
                    passed_targets(loc, variant, &revision)
                } else {
                    Vec::new()
                };
                item.upstream = Some(UpstreamInfo {
                    commit: clone.commit.clone(),
                    version: version.clone(),
                    version_inferred,
                    revision: revision.clone(),
                    in_library,
                    passed_targets: passed.clone(),
                });

                let mut locally_modified = None;
                if !tracked.recommended_has_source {
                    if let Some(entry) = revision_entry(variant, &recommended.revision) {
                        if compare_timestamps(&entry.imported_at, &tracked.imported_at).is_gt() {
                            locally_modified = Some(format!(
                                "推荐修订 {} 不是来自该来源（本机修改或另行入库），上游更新暂不处理；如要采用上游内容，请先用 library-recommend 改选",
                                short_revision(&recommended.revision)
                            ));
                        }
                    }
                }
                if locally_modified.is_none()
                    && revision_integrity(loc, &recommended.revision) != RevisionIntegrity::Ok
                {
                    locally_modified = Some(format!(
                        "推荐修订 {} 的内容与指纹不符或缺失（可能被直接修改，例如经链接安装在 Harness 里改动），上游更新暂不处理",
                        short_revision(&recommended.revision)
                    ));
                }

                if let Some(reason) = locally_modified {
                    item.status = "locallyModified".to_string();
                    item.reason = reason;
                } else if revision == recommended.revision {
                    item.status = "upToDate".to_string();
                    item.reason = format!("与推荐修订一致（提交 {}）", short_commit(&clone.commit));
                } else {
                    item.status = "updateAvailable".to_string();
                    let base = revision_content_dir(loc, &recommended.revision)
                        .ok_or_else(|| AppError::Message("推荐修订路径无效".to_string()))?;
                    let (added, removed, modified) =
                        crate::legacy_migration::content_diff(&base, &directory)?;
                    item.added = added;
                    item.removed = removed;
                    item.modified = modified;
                    if !in_library {
                        item.selectable = true;
                        item.default_selected = true;
                        item.reason = format!(
                            "上游有新内容：{}（{}）→ {}（{}），确认后入库为新版本，验证通过后推进推荐",
                            recommended.version,
                            short_revision(&recommended.revision),
                            version,
                            short_revision(&revision)
                        );
                    } else if !passed.is_empty() {
                        item.selectable = true;
                        item.default_selected = true;
                        item.reason = format!(
                            "新内容已入库并通过 {} 验证，确认后推进推荐到 {}",
                            passed.join("、"),
                            version
                        );
                    } else {
                        item.reason = format!(
                            "新内容已入库为 {}（{}），尚未通过任何目标验证，推荐保持 {}，旧版本继续使用；用 library-verify {} --target <目标> 验证后重新检查",
                            version,
                            short_revision(&revision),
                            recommended.version,
                            revision
                        );
                    }
                    if item.selectable
                        && crate::library_recommend::compare_versions(
                            &version,
                            &recommended.version,
                        ) == Ordering::Less
                    {
                        item.default_selected = false;
                        item.reason.push_str(&format!(
                            "；上游版本 {} 低于当前推荐 {}，默认不勾选；确认采用请加 --select {}",
                            version, recommended.version, id
                        ));
                    }
                }
                item_upstream_dir = Some(directory);
            }
        } else {
            item.reason = "来源记录中的相对路径不安全，无法检查".to_string();
        }
        items.push(item);
        upstream_dirs.push(item_upstream_dir);
    }
    Ok(Evaluation {
        skills,
        items,
        upstream_dirs,
        _clones: clones,
    })
}

fn finish_preview(evaluation: &Evaluation) -> AppResult<UpstreamPreview> {
    let fingerprint = crate::hash::stable_fingerprint(&UpstreamFingerprint {
        format_version: 1,
        skills: &evaluation.skills,
        items: &evaluation.items,
    })?;
    Ok(UpstreamPreview {
        executed: false,
        preview_id: format!("up-{}", &fingerprint[..32]),
        skills: evaluation.skills.clone(),
        items: evaluation.items.clone(),
        summary: None,
    })
}

/// 只读检查上游更新；绝不写资源库、验证记录、安装记录或 Harness。
pub fn preview_upstream(
    loc: &LegacyLocations,
    req: &UpstreamRequest,
) -> AppResult<UpstreamPreview> {
    let evaluation = evaluate(loc, req)?;
    finish_preview(&evaluation)
}

fn resolve_selection(
    items: &[UpstreamItem],
    select: &[String],
    deselect: &[String],
) -> AppResult<BTreeSet<String>> {
    let ids: BTreeSet<String> = items.iter().map(|item| item.id.clone()).collect();
    for id in select.iter().chain(deselect.iter()) {
        if !ids.contains(id) {
            return Err(AppError::Message(format!("更新项不存在：{id}")));
        }
    }
    for id in select {
        let item = items.iter().find(|item| &item.id == id).expect("已校验");
        if !item.selectable {
            return Err(AppError::Message(format!("更新项不可执行，不能选择：{id}")));
        }
    }
    for id in deselect {
        let item = items.iter().find(|item| &item.id == id).expect("已校验");
        if !item.selectable {
            return Err(AppError::Message(format!(
                "更新项不可执行，不能取消选择：{id}"
            )));
        }
    }
    let deselected: BTreeSet<String> = deselect.iter().cloned().collect();
    Ok(items
        .iter()
        .filter(|item| item.default_selected)
        .map(|item| item.id.clone())
        .chain(select.iter().cloned())
        .filter(|id| !deselected.contains(id))
        .collect())
}

fn check_confirmation(
    preview: &UpstreamPreview,
    req: &UpstreamRequest,
) -> AppResult<BTreeSet<String>> {
    let expected = req
        .preview_id
        .as_ref()
        .ok_or_else(|| AppError::Message("缺少 --preview-id".to_string()))?;
    if expected != &preview.preview_id {
        return Err(AppError::Message(format!(
            "预览生成后来源或资源库发生了变化，预览编号已失效，需要重新确认；新的预览编号：{}",
            preview.preview_id
        )));
    }
    resolve_selection(&preview.items, &req.select, &req.deselect)
}

pub(crate) struct UpstreamPlan {
    pub(crate) preview: UpstreamPreview,
    pub(crate) selected: BTreeSet<String>,
    pub(crate) risks: Vec<String>,
    /// 勾选项里新内容的权限声明与文件对照。
    pub(crate) changes: Vec<serde_json::Value>,
}

/// 统一维护入口用的计划：预览、将执行的项，以及新内容带来的可执行文件与权限变化。
/// 没给预览编号时按本次预览核对勾选。
pub(crate) fn plan_upstream(
    loc: &LegacyLocations,
    mut req: UpstreamRequest,
) -> AppResult<UpstreamPlan> {
    let evaluation = evaluate(loc, &req)?;
    let preview = finish_preview(&evaluation)?;
    req.preview_id
        .get_or_insert_with(|| preview.preview_id.clone());
    let selected = check_confirmation(&preview, &req)?;
    let mut risks = Vec::new();
    let mut changes = Vec::new();
    for (item, directory) in preview.items.iter().zip(&evaluation.upstream_dirs) {
        let new_content = item
            .upstream
            .as_ref()
            .is_some_and(|upstream| !upstream.in_library);
        if !selected.contains(&item.id) || !new_content {
            continue;
        }
        let current: Vec<PathBuf> = item
            .current
            .iter()
            .filter_map(|current| revision_content_dir(loc, &current.revision))
            .collect();
        risks.extend(crate::change_gate::content_risks(
            &format!("Skill「{}」的上游更新", item.skill),
            &current,
            directory.as_deref(),
            false,
        )?);
        if let (Some(upstream), Some(directory)) = (&item.upstream, directory) {
            changes.push(crate::change_details::content_change(
                &crate::change_details::Incoming {
                    skill: &item.skill,
                    variant: &item.variant,
                    version: &upstream.version,
                    new_skill: false,
                },
                current.first().map(PathBuf::as_path),
                directory,
            )?);
        }
    }
    Ok(UpstreamPlan {
        preview,
        selected,
        risks,
        changes,
    })
}

fn execute_item(loc: &LegacyLocations, item: &mut UpstreamItem, upstream_dir: Option<&Path>) {
    let result = (|| -> AppResult<UpstreamResult> {
        let upstream = item
            .upstream
            .clone()
            .ok_or_else(|| AppError::Message("没有可入库的上游内容".to_string()))?;
        let current = item
            .current
            .clone()
            .ok_or_else(|| AppError::Message("没有当前推荐修订".to_string()))?;
        if !upstream.in_library {
            let source = item
                .source
                .clone()
                .ok_or_else(|| AppError::Message("缺少上游来源记录".to_string()))?;
            let directory =
                upstream_dir.ok_or_else(|| AppError::Message("缺少上游目录".to_string()))?;
            crate::library_revisions::add_to_library_at(
                loc,
                &crate::library_revisions::AddRequest {
                    source: directory.to_path_buf(),
                    skill: None,
                    origin: Some(LibraryOrigin {
                        legacy_dir: None,
                        source: Some(PreviewSource {
                            source_url: source.source_url,
                            relative_path: source.relative_path,
                            git_ref: source.git_ref,
                            commit: Some(upstream.commit.clone()),
                        }),
                        folder: None,
                        archive: None,
                        derived_from: None,
                    }),
                },
                &crate::library_revisions::AddTarget::ExistingVariant {
                    skill: item.skill.clone(),
                    variant: item.variant.clone(),
                },
            )?;
        }
        if upstream.passed_targets.is_empty() {
            return Ok(UpstreamResult {
                status: "imported".to_string(),
                reason: Some(format!(
                    "已入库为新版本 {}（{}），尚未通过任何目标验证，推荐保持 {}，旧版本继续使用；用 library-verify {} --target <目标> 验证后重新检查并确认即可推进",
                    upstream.version,
                    short_revision(&upstream.revision),
                    current.version,
                    upstream.revision
                )),
                recommended: None,
            });
        }
        let outcome = crate::library_recommend::set_recommended(
            loc,
            &crate::library_recommend::RecommendRequest {
                skill: item.skill.clone(),
                variant: Some(item.variant.clone()),
                version: None,
                revision: Some(upstream.revision.clone()),
            },
        )?;
        Ok(UpstreamResult {
            status: "advanced".to_string(),
            reason: Some(format!(
                "推荐已从 {}（{}）推进到 {}（{}）",
                current.version,
                short_revision(&current.revision),
                upstream.version,
                short_revision(&upstream.revision)
            )),
            recommended: Some(UpstreamRecommended {
                version: outcome.recommended.version,
                version_inferred: outcome.recommended.version_inferred,
                revision: outcome.recommended.revision,
            }),
        })
    })();
    item.result = Some(match result {
        Ok(result) => result,
        Err(error) => UpstreamResult {
            status: "failed".to_string(),
            reason: Some(error.to_string()),
            recommended: None,
        },
    });
}

/// 重新检查并核对预览编号，然后只执行勾选项；单项失败不影响其他项。
pub fn confirm_upstream(
    loc: &LegacyLocations,
    req: &UpstreamRequest,
) -> AppResult<UpstreamPreview> {
    let evaluation = evaluate(loc, req)?;
    let mut preview = finish_preview(&evaluation)?;
    let selected = check_confirmation(&preview, req)?;
    for (index, item) in preview.items.iter_mut().enumerate() {
        if !item.selectable || !selected.contains(&item.id) {
            item.result = Some(UpstreamResult {
                status: "skipped".to_string(),
                reason: Some(if item.selectable {
                    "未勾选，未执行".to_string()
                } else {
                    item.reason.clone()
                }),
                recommended: None,
            });
            continue;
        }
        execute_item(loc, item, evaluation.upstream_dirs[index].as_deref());
    }
    let count = |wanted: &str| {
        preview
            .items
            .iter()
            .filter(|item| {
                item.result
                    .as_ref()
                    .is_some_and(|result| result.status == wanted)
            })
            .count()
    };
    preview.summary = Some(UpstreamSummary {
        advanced: count("advanced"),
        imported: count("imported"),
        skipped: count("skipped"),
        failed: count("failed"),
    });
    preview.executed = true;
    Ok(preview)
}
