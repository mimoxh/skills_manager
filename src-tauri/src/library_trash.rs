//! 变体/版本回收站与手动清理（#30 S1）。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library::LibraryIndex,
    library_deletions::DeletionEntry,
    library_sync_meta::MetaItem,
};
use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const RETENTION_DAYS: i64 = 30;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrashItem {
    pub(crate) id: String,
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) normalized: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    #[serde(default)]
    pub(crate) entries: Vec<DeletionEntry>,
    #[serde(default)]
    pub(crate) parked_meta: BTreeMap<String, MetaItem>,
    pub(crate) value: Value,
    pub(crate) deleted_at: String,
    pub(crate) source: String,
    pub(crate) recorded_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) purged_at: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrashFile {
    format_version: u32,
    #[serde(default)]
    items: Vec<TrashItem>,
}

fn trash_path(loc: &LegacyLocations) -> std::path::PathBuf {
    loc.data_dir.join("library/trash.json")
}

pub(crate) fn read_items(loc: &LegacyLocations) -> AppResult<Vec<TrashItem>> {
    let text = match std::fs::read_to_string(trash_path(loc)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let file: TrashFile = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("回收站数据无法解析：{error}")))?;
    if file.format_version != 1 {
        return Err(AppError::Message(format!(
            "回收站数据格式版本不受支持：{}",
            file.format_version
        )));
    }
    Ok(file.items)
}

pub(crate) fn write_items(loc: &LegacyLocations, items: &[TrashItem]) -> AppResult<()> {
    let file = TrashFile {
        format_version: 1,
        items: items.to_vec(),
    };
    crate::mcp_library::atomic_write_str(
        &trash_path(loc),
        &format!("{}\n", serde_json::to_string_pretty(&file)?),
    )
}

fn now_text() -> chrono::DateTime<chrono::Utc> {
    crate::library_drafts::draft_now()
}

fn rfc3339(time: chrono::DateTime<chrono::Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_time(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&chrono::Utc))
}

fn expires_at(deleted_at: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    parse_time(deleted_at).map(|time| time + chrono::Duration::days(RETENTION_DAYS))
}

fn tombstone_entries(entries: &[DeletionEntry]) -> Vec<Value> {
    let mut list: Vec<(&str, &str, &str)> = entries
        .iter()
        .map(|entry| {
            (
                entry.variant.as_str(),
                entry.version.as_str(),
                entry.revision.as_str(),
            )
        })
        .collect();
    list.sort();
    list.dedup();
    list.into_iter()
        .map(|(variant, version, revision)| {
            json!({"variant": variant, "version": version, "revision": revision})
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteVersionOutcome {
    pub kind: String,
    pub trash_id: String,
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub revisions: Vec<String>,
    pub deleted_at: String,
    pub expires_at: String,
}

fn find_positions(
    index: &LibraryIndex,
    skill: &str,
    variant: &str,
    version: &str,
) -> Option<(usize, usize, usize)> {
    let normalized = crate::util::normalize_title(skill);
    let skill_position = index
        .skills
        .iter()
        .position(|entry| crate::util::normalize_title(&entry.name) == normalized)?;
    let variant_position = index.skills[skill_position]
        .variants
        .iter()
        .position(|entry| entry.name == variant)?;
    let version_position = index.skills[skill_position].variants[variant_position]
        .versions
        .iter()
        .position(|entry| entry.version == version)?;
    Some((skill_position, variant_position, version_position))
}

/// 删除一个版本：索引条目移入 trash.json，修订内容保留，Harness 不受影响。
pub(crate) fn delete_version(
    loc: &LegacyLocations,
    skill_name: &str,
    variant_name: &str,
    version_name: &str,
) -> AppResult<DeleteVersionOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;
    let mut index = crate::library_revisions::read_index(loc)?;
    let normalized = crate::util::normalize_title(skill_name);
    if !index
        .skills
        .iter()
        .any(|skill| crate::util::normalize_title(&skill.name) == normalized)
    {
        return Err(AppError::Message(format!(
            "资源库中没有 Skill {skill_name}"
        )));
    }
    let Some((skill_position, variant_position, version_position)) =
        find_positions(&index, skill_name, variant_name, version_name)
    else {
        return Err(AppError::Message(format!(
            "资源库中没有 {skill_name} / {variant_name} / {version_name}"
        )));
    };
    let variant = &index.skills[skill_position].variants[variant_position];
    if variant.versions.len() == 1 {
        return Err(AppError::Message(
            "删除后变体将没有版本，请改为删除变体".to_string(),
        ));
    }
    let version = &variant.versions[version_position];
    if let Some(recommended) = &variant.recommended {
        if recommended.version == version.version
            && version
                .revisions
                .iter()
                .any(|revision| revision.revision == recommended.revision)
        {
            return Err(AppError::Message(
                "不能删除变体当前推荐修订所在的版本，请先改选推荐版本".to_string(),
            ));
        }
    }

    let display = index.skills[skill_position].name.clone();
    let version = index.skills[skill_position].variants[variant_position]
        .versions
        .remove(version_position);
    let entries: Vec<DeletionEntry> = version
        .revisions
        .iter()
        .map(|revision| DeletionEntry {
            variant: variant_name.to_string(),
            version: version.version.clone(),
            version_inferred: version.version_inferred,
            revision: revision.revision.clone(),
            imported_at: revision.imported_at.clone(),
            origins: revision.origins.clone(),
        })
        .collect();
    crate::library_revisions::sort_index(&mut index);
    crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;

    let now = now_text();
    let deleted_at = rfc3339(now);
    let expires = rfc3339(now + chrono::Duration::days(RETENTION_DAYS));
    let trash_id = format!("version:{normalized}/{variant_name}/{version_name}");
    let value = json!({
        "skill": display,
        "variant": variant_name,
        "version": version_name,
        "entries": tombstone_entries(&entries),
        "deletedAt": deleted_at,
    });
    let mut revisions: Vec<String> = entries.iter().map(|entry| entry.revision.clone()).collect();
    revisions.sort();
    revisions.dedup();
    let item = TrashItem {
        id: trash_id.clone(),
        kind: "version".to_string(),
        skill: Some(display.clone()),
        normalized: Some(normalized),
        variant: Some(variant_name.to_string()),
        version: Some(version.version.clone()),
        entries,
        parked_meta: BTreeMap::new(),
        value,
        deleted_at: deleted_at.clone(),
        source: "local".to_string(),
        recorded_at: deleted_at.clone(),
        purged_at: None,
    };
    let mut items = read_items(loc)?;
    items.retain(|kept| kept.id != trash_id);
    items.push(item);
    write_items(loc, &items)?;

    Ok(DeleteVersionOutcome {
        kind: "version".to_string(),
        trash_id,
        skill: display,
        variant: variant_name.to_string(),
        version: version_name.to_string(),
        revisions,
        deleted_at,
        expires_at: expires,
    })
}

fn item_revisions(item: &TrashItem) -> Vec<String> {
    let mut revisions: Vec<String> = item
        .entries
        .iter()
        .map(|entry| entry.revision.clone())
        .collect();
    revisions.sort();
    revisions.dedup();
    revisions
}

fn trash_view_item(
    item: &TrashItem,
    now: chrono::DateTime<chrono::Utc>,
    protection: &BTreeMap<String, Vec<String>>,
) -> Value {
    let expires = expires_at(&item.deleted_at);
    let expired = expires.is_some_and(|time| now >= time);
    let revisions = item_revisions(item);
    let protected = crate::library_usage::protected_list(protection, &revisions);
    let mut value = json!({
        "id": item.id,
        "kind": item.kind,
        "skill": item.skill,
        "variant": item.variant,
        "version": item.version,
        "revisions": revisions,
        "deletedAt": item.deleted_at,
        "expiresAt": expires.map(rfc3339),
        "expired": expired,
        "protectedRevisions": protected,
    });
    if let Some(purged_at) = &item.purged_at {
        value["purgedAt"] = json!(purged_at);
    }
    value
}

/// 回收站只读视图。Skill 项来自 deletions.json，变体/版本项来自 trash.json。
pub fn list_trash(loc: &LegacyLocations) -> AppResult<Value> {
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let now = now_text();
    let protection = crate::library_usage::cached_protection_map(loc);
    let mut items = Vec::new();
    for item in read_items(loc)? {
        if item.purged_at.is_none() {
            items.push(trash_view_item(&item, now, &protection));
        }
    }
    // 整个 Skill 的回收站项沿用 deletions.json（#29）。
    if let Ok(index) = crate::library_revisions::read_index(loc) {
        if let Ok(records) = crate::library_deletions::read_records(loc) {
            for record in records {
                if record.value.is_null()
                    || record.purged_at.is_some()
                    || index
                        .skills
                        .iter()
                        .any(|skill| crate::util::normalize_title(&skill.name) == record.normalized)
                {
                    continue;
                }
                let mut revisions: Vec<String> = record
                    .entries
                    .iter()
                    .map(|entry| entry.revision.clone())
                    .collect();
                revisions.sort();
                revisions.dedup();
                let expires = expires_at(
                    record
                        .value
                        .get("deletedAt")
                        .and_then(Value::as_str)
                        .unwrap_or(&record.recorded_at),
                );
                items.push(json!({
                    "id": format!("skill:{}", record.normalized),
                    "kind": "skill",
                    "skill": record.value.get("skill").and_then(Value::as_str).unwrap_or(&record.normalized),
                    "revisions": revisions,
                    "deletedAt": record.value.get("deletedAt").and_then(Value::as_str).unwrap_or(&record.recorded_at),
                    "expiresAt": expires.map(rfc3339),
                    "expired": expires.is_some_and(|time| now >= time),
                    "protectedRevisions": crate::library_usage::protected_list(&protection, &revisions),
                }));
            }
        }
    }
    items.sort_by(|left, right| {
        left.get("id")
            .and_then(Value::as_str)
            .cmp(&right.get("id").and_then(Value::as_str))
    });
    Ok(json!({"items": items}))
}

fn plan_items(
    loc: &LegacyLocations,
    now: chrono::DateTime<chrono::Utc>,
    protection: &BTreeMap<String, Vec<String>>,
) -> AppResult<Vec<Value>> {
    let mut planned = Vec::new();
    for item in read_items(loc)? {
        if item.purged_at.is_some() {
            continue;
        }
        let expires = expires_at(&item.deleted_at);
        let expired = expires.is_some_and(|time| now >= time);
        let revisions = item_revisions(&item);
        let protected = crate::library_usage::protected_list(protection, &revisions);
        let (action, reason) = if !expired {
            ("keep", Some("未到期"))
        } else if !protected.is_empty() {
            ("keep", Some("受保护"))
        } else {
            ("purge", None)
        };
        planned.push(json!({
            "id": item.id,
            "kind": item.kind,
            "deletedAt": item.deleted_at,
            "expiresAt": expires.map(rfc3339),
            "expired": expired,
            "action": action,
            "reason": reason,
            "protectedRevisions": protected,
        }));
    }
    planned.sort_by(|left, right| {
        left.get("id")
            .and_then(Value::as_str)
            .cmp(&right.get("id").and_then(Value::as_str))
    });
    Ok(planned)
}

struct UsageAssessment {
    protection: BTreeMap<String, Vec<String>>,
    readable: bool,
    source: &'static str,
    error: Option<String>,
}

fn usage_and_protection(loc: &LegacyLocations) -> UsageAssessment {
    let local_error = crate::library_install::install_records(loc)
        .err()
        .map(|error| error.to_string());
    let (devices, mut unreadable, source, remote_error) =
        match crate::library_usage::read_fresh_usage(loc) {
            Ok(fresh) => (fresh.devices, fresh.unreadable, fresh.source, None),
            Err(error) => (Vec::new(), Vec::new(), "remote", Some(error)),
        };
    unreadable.extend(local_error.iter().cloned());
    let state = crate::library_sync::load_state(loc).ok().flatten();
    let retired = crate::library_usage::retired_set(state.as_ref(), &devices);
    let protection = crate::library_usage::protection_map(
        loc,
        state.as_ref().map(|state| state.device_id.as_str()),
        &devices,
        &retired,
    );
    let error = remote_error.or(local_error);
    UsageAssessment {
        protection,
        readable: unreadable.is_empty() && error.is_none(),
        source,
        error,
    }
}

fn purge_plan(loc: &LegacyLocations) -> Result<Value, String> {
    let now = now_text();
    let usage = usage_and_protection(loc);
    let items = plan_items(loc, now, &usage.protection).map_err(|error| error.to_string())?;
    let canonical = json!({
        "trash": items,
        "historyExpiredEntries": 0,
    });
    let digest = crate::sync::sha256_hex(canonical.to_string().as_bytes());
    let mut usage_view = json!({
        "readable": usage.readable,
        "source": usage.source,
    });
    if let Some(error) = usage.error {
        usage_view["error"] = json!(error);
    }
    Ok(json!({
        "previewId": format!("purge-{}", &digest[..16]),
        "now": rfc3339(now),
        "usage": usage_view,
        "items": items.clone(),
        "trash": items,
        "history": {"expiredEntries": 0},
    }))
}

/// library-purge 预览（零写入）。
pub fn preview_purge(loc: &LegacyLocations) -> AppResult<Value> {
    check_isolation_containment(loc)?;
    purge_plan(loc).map_err(AppError::Message)
}

fn revision_hex(revision: &str) -> Option<&str> {
    revision.strip_prefix("sha256:")
}

fn revision_referenced_elsewhere(
    index: &LibraryIndex,
    items: &[TrashItem],
    purging: &TrashItem,
    revision: &str,
) -> bool {
    let in_index = index.skills.iter().any(|skill| {
        skill.variants.iter().any(|variant| {
            variant.versions.iter().any(|version| {
                version
                    .revisions
                    .iter()
                    .any(|entry| entry.revision == revision)
            })
        })
    });
    in_index
        || items.iter().any(|item| {
            item.id != purging.id
                && item.purged_at.is_none()
                && item.entries.iter().any(|entry| entry.revision == revision)
        })
}

/// library-purge 确认：现读使用记录重算计划，编号不一致则零写入。
pub fn confirm_purge(loc: &LegacyLocations, preview_id: &str) -> AppResult<Value> {
    check_isolation_containment(loc)?;
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;
    let plan = purge_plan(loc).map_err(AppError::Message)?;
    if plan["usage"]["readable"] != true {
        return Err(AppError::Message(
            "使用记录不可读，未清理任何内容".to_string(),
        ));
    }
    if plan["previewId"].as_str() != Some(preview_id) {
        return Err(AppError::Message("清理预览已过期，请重新预览".to_string()));
    }
    let mut items = read_items(loc)?;
    let index = crate::library_revisions::read_index(loc)?;
    let now = rfc3339(now_text());
    let mut purged = Vec::new();
    let mut kept = Vec::new();
    let mut removed_revisions = Vec::new();
    for planned in plan["trash"].as_array().cloned().unwrap_or_default() {
        let id = planned["id"].as_str().unwrap_or_default();
        if planned["action"] != "purge" {
            kept.push(id.to_string());
            continue;
        }
        let Some(position) = items.iter().position(|item| item.id == id) else {
            continue;
        };
        let revisions = item_revisions(&items[position]);
        for revision in revisions {
            if revision_referenced_elsewhere(&index, &items, &items[position], &revision) {
                continue;
            }
            if let Some(hex) = revision_hex(&revision) {
                let dir = loc.data_dir.join("library/revisions").join(hex);
                if dir.exists() {
                    std::fs::remove_dir_all(&dir)?;
                }
                removed_revisions.push(revision.clone());
            }
        }
        if items[position].kind == "mcpServer" {
            items.remove(position);
        } else {
            items[position].purged_at = Some(now.clone());
        }
        purged.push(id.to_string());
    }
    write_items(loc, &items)?;
    Ok(json!({
        "purged": purged,
        "kept": kept,
        "removedRevisions": removed_revisions,
        "removedRemoteObjects": 0,
        "removedHistoryEntries": 0,
    }))
}
