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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) server: Option<crate::mcp_library::StoredServer>,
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

fn trash_path_in(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("library/trash.json")
}

pub(crate) fn read_items(loc: &LegacyLocations) -> AppResult<Vec<TrashItem>> {
    read_items_in(&loc.data_dir)
}

pub(crate) fn read_items_in(data_dir: &std::path::Path) -> AppResult<Vec<TrashItem>> {
    let text = match std::fs::read_to_string(trash_path_in(data_dir)) {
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
    write_items_in(&loc.data_dir, items)
}

pub(crate) fn write_items_in(data_dir: &std::path::Path, items: &[TrashItem]) -> AppResult<()> {
    let file = TrashFile {
        format_version: 1,
        items: items.to_vec(),
    };
    crate::mcp_library::atomic_write_str(
        &trash_path_in(data_dir),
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
    if variant.versions.len() == 1 {
        return Err(AppError::Message(
            "删除后变体将没有版本，请改为删除变体".to_string(),
        ));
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
        server: None,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteVariantOutcome {
    pub kind: String,
    pub trash_id: String,
    pub skill: String,
    pub variant: String,
    pub revisions: Vec<String>,
    pub deleted_at: String,
    pub expires_at: String,
}

fn variant_meta_prefix(normalized: &str, variant: &str) -> String {
    format!(
        "variant/{}/{}",
        crate::library_sync_meta::encode_key_part(normalized),
        crate::library_sync_meta::encode_key_part(variant)
    )
}

/// 构造变体当前的 targets/recommended 元数据值（与 collect_local_items 一致）。
fn current_variant_meta(
    skill_position: usize,
    variant_position: usize,
    index: &LibraryIndex,
    normalized: &str,
    variant_name: &str,
    baseline: &BTreeMap<String, MetaItem>,
    now: &str,
) -> BTreeMap<String, MetaItem> {
    let variant = &index.skills[skill_position].variants[variant_position];
    let prefix = variant_meta_prefix(normalized, variant_name);
    let mut out = BTreeMap::new();
    let mut targets = variant.targets.clone();
    targets.sort();
    targets.dedup();
    let mut values = BTreeMap::new();
    values.insert(
        format!("{prefix}/targets"),
        Value::Array(targets.into_iter().map(Value::String).collect()),
    );
    if let Some(recommended) = &variant.recommended {
        if let Ok(value) = serde_json::to_value(recommended) {
            values.insert(format!("{prefix}/recommended"), value);
        }
    }
    for (key, value) in values {
        let item = match baseline.get(&key) {
            Some(base) => MetaItem {
                value,
                stamp: base.stamp.clone(),
                clock: base.clock.clone(),
            },
            None => MetaItem {
                value,
                stamp: crate::library_sync_meta::MetaStamp {
                    at: now.to_string(),
                    device: "local".to_string(),
                },
                clock: BTreeMap::new(),
            },
        };
        out.insert(key, item);
    }
    out
}

/// 删除整个变体：条目移入 trash.json，variant scoped 元数据停入 parkedMeta。
pub(crate) fn delete_variant(
    loc: &LegacyLocations,
    skill_name: &str,
    variant_name: &str,
) -> AppResult<DeleteVariantOutcome> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;
    let mut index = crate::library_revisions::read_index(loc)?;
    let normalized = crate::util::normalize_title(skill_name);
    let Some(skill_position) = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return Err(AppError::Message(format!(
            "资源库中没有 Skill {skill_name}"
        )));
    };
    let Some(variant_position) = index.skills[skill_position]
        .variants
        .iter()
        .position(|variant| variant.name == variant_name)
    else {
        return Err(AppError::Message(format!(
            "资源库中没有 {skill_name} 的变体 {variant_name}"
        )));
    };
    if index.skills[skill_position].variants.len() == 1 {
        return Err(AppError::Message(
            "删除后 Skill 将没有变体，请改为删除整个 Skill".to_string(),
        ));
    }

    // scoped 元数据：base 中的键停入 parkedMeta；值用本机当前值（保证无同步配置时也能恢复）。
    let now_time = now_text();
    let now = rfc3339(now_time);
    let mut state = crate::library_sync::load_state(loc)?;
    let prefix = variant_meta_prefix(&normalized, variant_name);
    let mut baseline = BTreeMap::new();
    if let Some(state) = state.as_mut() {
        let scoped: Vec<String> = state
            .meta_base
            .keys()
            .filter(|key| key.starts_with(&format!("{prefix}/")))
            .cloned()
            .collect();
        for key in scoped {
            if let Some(item) = state.meta_base.remove(&key) {
                baseline.insert(key, item);
            }
        }
    }
    let parked_meta = current_variant_meta(
        skill_position,
        variant_position,
        &index,
        &normalized,
        variant_name,
        &baseline,
        &now,
    );

    let display = index.skills[skill_position].name.clone();
    let variant = index.skills[skill_position]
        .variants
        .remove(variant_position);
    let mut entries = Vec::new();
    for version in &variant.versions {
        for revision in &version.revisions {
            entries.push(DeletionEntry {
                variant: variant.name.clone(),
                version: version.version.clone(),
                version_inferred: version.version_inferred,
                revision: revision.revision.clone(),
                imported_at: revision.imported_at.clone(),
                origins: revision.origins.clone(),
            });
        }
    }
    crate::library_revisions::sort_index(&mut index);
    crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;

    let expires = rfc3339(now_time + chrono::Duration::days(RETENTION_DAYS));
    let trash_id = format!("variant:{normalized}/{variant_name}");
    let value = json!({
        "skill": display,
        "variant": variant_name,
        "version": Value::Null,
        "entries": tombstone_entries(&entries),
        "deletedAt": now,
    });
    let mut revisions: Vec<String> = entries.iter().map(|entry| entry.revision.clone()).collect();
    revisions.sort();
    revisions.dedup();
    let item = TrashItem {
        id: trash_id.clone(),
        kind: "variant".to_string(),
        skill: Some(display.clone()),
        normalized: Some(normalized),
        variant: Some(variant_name.to_string()),
        version: None,
        entries,
        parked_meta,
        server: None,
        value,
        deleted_at: now.clone(),
        source: "local".to_string(),
        recorded_at: now.clone(),
        purged_at: None,
    };
    let mut items = read_items(loc)?;
    items.retain(|kept| kept.id != trash_id);
    items.push(item);
    write_items(loc, &items)?;
    if let Some(state) = state.as_mut() {
        crate::library_sync::save_state(loc, state)?;
    }

    Ok(DeleteVariantOutcome {
        kind: "variant".to_string(),
        trash_id,
        skill: display,
        variant: variant_name.to_string(),
        revisions,
        deleted_at: now,
        expires_at: expires,
    })
}

/// MCP 服务进回收站：删除前把完整 StoredServer 存入 trash.json。
pub(crate) fn record_mcp_trash_in(
    data_dir: &std::path::Path,
    server: &crate::mcp_library::StoredServer,
    source: &str,
) -> AppResult<()> {
    let now = rfc3339(now_text());
    let id = format!("mcp:{}", server.name.to_lowercase());
    let mut items = read_items_in(data_dir)?;
    items.retain(|kept| kept.id != id);
    items.push(TrashItem {
        id,
        kind: "mcpServer".to_string(),
        skill: None,
        normalized: None,
        variant: None,
        version: None,
        entries: Vec::new(),
        parked_meta: BTreeMap::new(),
        server: Some(server.clone()),
        value: Value::Null,
        deleted_at: now.clone(),
        source: source.to_string(),
        recorded_at: now,
        purged_at: None,
    });
    write_items_in(data_dir, &items)
}

fn restore_version_item(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    item: &TrashItem,
) -> AppResult<()> {
    let normalized = item.normalized.clone().unwrap_or_default();
    let Some(skill) = index
        .skills
        .iter_mut()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return Err(AppError::Message(
            "版本所属 Skill 已不存在，请先恢复变体/Skill".to_string(),
        ));
    };
    let variant_name = item.variant.clone().unwrap_or_default();
    let Some(variant) = skill
        .variants
        .iter_mut()
        .find(|variant| variant.name == variant_name)
    else {
        return Err(AppError::Message(
            "版本所属变体已不存在，请先恢复变体/Skill".to_string(),
        ));
    };
    let version_name = item.version.clone().unwrap_or_default();
    if variant.versions.iter().any(|v| v.version == version_name) {
        return Err(AppError::Message(format!(
            "版本 {version_name} 已存在于资源库"
        )));
    }
    let mut revisions: Vec<crate::library::LibraryRevision> = item
        .entries
        .iter()
        .map(|entry| crate::library::LibraryRevision {
            revision: entry.revision.clone(),
            imported_at: entry.imported_at.clone(),
            origins: entry.origins.clone(),
        })
        .collect();
    revisions.sort_by(|a, b| a.revision.cmp(&b.revision));
    let version_inferred = item
        .entries
        .first()
        .map(|entry| entry.version_inferred)
        .unwrap_or(false);
    variant.versions.push(crate::library::LibraryVersion {
        version: version_name,
        version_inferred,
        revisions,
    });
    crate::library_revisions::sort_index(index);
    crate::library_recommend::fill_missing_recommendations(index);
    crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), index)?;
    Ok(())
}

fn restore_variant_item(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    meta_base: &mut BTreeMap<String, MetaItem>,
    item: &TrashItem,
) -> AppResult<()> {
    let normalized = item.normalized.clone().unwrap_or_default();
    let Some(skill_position) = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return Err(AppError::Message(
            "变体所属 Skill 已不存在，请先恢复 Skill".to_string(),
        ));
    };
    let variant_name = item.variant.clone().unwrap_or_default();
    if index.skills[skill_position]
        .variants
        .iter()
        .any(|variant| variant.name == variant_name)
    {
        return Err(AppError::Message(format!(
            "变体 {variant_name} 已存在于资源库"
        )));
    }
    let mut versions: Vec<crate::library::LibraryVersion> = Vec::new();
    for entry in &item.entries {
        let position = versions
            .iter()
            .position(|version| version.version == entry.version)
            .unwrap_or_else(|| {
                versions.push(crate::library::LibraryVersion {
                    version: entry.version.clone(),
                    version_inferred: entry.version_inferred,
                    revisions: Vec::new(),
                });
                versions.len() - 1
            });
        versions[position]
            .revisions
            .push(crate::library::LibraryRevision {
                revision: entry.revision.clone(),
                imported_at: entry.imported_at.clone(),
                origins: entry.origins.clone(),
            });
    }
    index.skills[skill_position]
        .variants
        .push(crate::library::LibraryVariant {
            name: variant_name,
            targets: Vec::new(),
            recommended: None,
            versions,
        });
    for (scoped_key, meta) in &item.parked_meta {
        crate::library_sync_meta::apply_remote_item(loc, index, scoped_key, &meta.value)
            .map_err(|reason| AppError::Message(format!("回收站项元数据无法应用：{reason}")))?;
        meta_base.insert(scoped_key.clone(), meta.clone());
    }
    crate::library_revisions::sort_index(index);
    crate::library_recommend::fill_missing_recommendations(index);
    crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), index)?;
    Ok(())
}

/// 本机回收站恢复：用删除时的本机分类（含锁定）、变体目标与推荐覆盖按同步基线重建的元数据。
fn overlay_local_skill(
    index: &mut LibraryIndex,
    normalized: &str,
    local: Option<&crate::library::LibrarySkill>,
) {
    let Some(local) = local else {
        return;
    };
    let Some(skill) = index
        .skills
        .iter_mut()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return;
    };
    skill.categories = local.categories.clone();
    for variant in skill.variants.iter_mut() {
        let Some(local_variant) = local
            .variants
            .iter()
            .find(|candidate| candidate.name == variant.name)
        else {
            continue;
        };
        variant.targets = local_variant.targets.clone();
        if let Some(recommended) = &local_variant.recommended {
            let exists = variant
                .versions
                .iter()
                .flat_map(|version| version.revisions.iter())
                .any(|revision| revision.revision == recommended.revision);
            if exists {
                variant.recommended = Some(recommended.clone());
            }
        }
    }
}

/// 恢复回收站项：显式 id 即确认；不碰 Harness。
pub fn restore_trash_item(loc: &LegacyLocations, id: &str) -> AppResult<Value> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;

    if let Some(normalized) = id.strip_prefix("skill:") {
        let mut index = crate::library_revisions::read_index(loc)?;
        let records = crate::library_deletions::read_records(loc)?;
        let Some(record) = records
            .iter()
            .find(|record| record.normalized == normalized && !record.value.is_null())
        else {
            return Err(AppError::Message(format!("回收站中没有 {id}")));
        };
        if record.purged_at.is_some() {
            return Err(AppError::Message(format!(
                "回收站项 {id} 已被清理，不能恢复"
            )));
        }
        if index
            .skills
            .iter()
            .any(|skill| crate::util::normalize_title(&skill.name) == normalized)
        {
            return Err(AppError::Message("已有同名 Skill，不能恢复".to_string()));
        }
        let mut state = crate::library_sync::load_state(loc)?;
        let mut base = state
            .as_ref()
            .map(|state| state.meta_base.clone())
            .unwrap_or_default();
        let local_skill = record.local_skill.clone();
        let restored =
            crate::library_deletions::restore_from_record(loc, &mut index, &mut base, normalized)
                .map_err(|reason| AppError::Message(format!("恢复失败：{reason}")))?;
        if !restored {
            return Err(AppError::Message(format!("回收站中没有 {id}")));
        }
        overlay_local_skill(&mut index, normalized, local_skill.as_ref());
        crate::library_revisions::sort_index(&mut index);
        crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;
        if let Some(state) = state.as_mut() {
            state.meta_base = base;
            crate::library_sync::save_state(loc, state)?;
        }
        let display = index
            .skills
            .iter()
            .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
            .map(|skill| skill.name.clone())
            .unwrap_or_else(|| normalized.to_string());
        let impact = trash_harness_impact(loc, &display);
        return Ok(json!({
            "id": id,
            "kind": "skill",
            "restored": true,
            "harnessImpact": impact,
        }));
    }

    let kind = if id.starts_with("version:") {
        "version"
    } else if id.starts_with("variant:") {
        "variant"
    } else if id.starts_with("mcp:") {
        "mcpServer"
    } else {
        return Err(AppError::Message(format!("回收站中没有 {id}")));
    };
    let mut items = read_items(loc)?;
    let Some(position) = items.iter().position(|item| item.id == id) else {
        return Err(AppError::Message(format!("回收站中没有 {id}")));
    };
    if items[position].purged_at.is_some() {
        return Err(AppError::Message(format!(
            "回收站项 {id} 已被清理，不能恢复"
        )));
    }
    let item = items[position].clone();

    if kind == "mcpServer" {
        let Some(server) = item.server.clone() else {
            return Err(AppError::Message(format!("回收站项 {id} 缺少服务数据")));
        };
        let stored = crate::mcp_library::list_stored_servers(&loc.data_dir)?;
        if stored
            .iter()
            .any(|existing| existing.name.eq_ignore_ascii_case(&server.name))
        {
            return Err(AppError::Message(format!(
                "资源库中已有同名 MCP 服务 {}",
                server.name
            )));
        }
        let file = loc.data_dir.join("library/mcp/servers").join(format!(
            "{}.json",
            crate::mcp_library::encode_filename(&server.name)
        ));
        let text = format!("{}\n", serde_json::to_string_pretty(&server)?);
        crate::mcp_library::atomic_write_str(&file, &text)?;
        crate::library_history::capture(&loc.data_dir);
    } else {
        let mut index = crate::library_revisions::read_index(loc)?;
        let mut state = crate::library_sync::load_state(loc)?;
        let mut base = state
            .as_ref()
            .map(|state| state.meta_base.clone())
            .unwrap_or_default();
        if kind == "version" {
            restore_version_item(loc, &mut index, &item)?;
        } else {
            restore_variant_item(loc, &mut index, &mut base, &item)?;
        }
        if let Some(state) = state.as_mut() {
            state.meta_base = base;
            crate::library_sync::save_state(loc, state)?;
        }
    }

    items.remove(position);
    write_items(loc, &items)?;
    let impact = if kind == "mcpServer" {
        let server_name = item
            .server
            .as_ref()
            .map(|server| server.name.as_str())
            .unwrap_or_else(|| id.strip_prefix("mcp:").unwrap_or(id));
        crate::mcp_distribution::server_harness_impact(&loc.data_dir, server_name, "--target")
    } else {
        trash_harness_impact(loc, item.skill.as_deref().unwrap_or(id))
    };
    Ok(json!({
        "id": id,
        "kind": kind,
        "restored": true,
        "harnessImpact": impact,
    }))
}

/// 恢复对本机 Harness 的影响：该 Skill 的安装记录需要经分发预览确认才会变化。
fn trash_harness_impact(loc: &LegacyLocations, skill_display: &str) -> Vec<Value> {
    let records = crate::library_install::install_records(loc).unwrap_or_default();
    let index = crate::library_revisions::read_index(loc).ok();
    let normalized = crate::util::normalize_title(skill_display);
    let mut impact = Vec::new();
    for record in &records {
        if crate::util::normalize_title(&record.skill) != normalized {
            continue;
        }
        let to_revision = index.as_ref().and_then(|index| {
            index
                .skills
                .iter()
                .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
                .and_then(|skill| {
                    skill
                        .variants
                        .iter()
                        .find(|variant| variant.name == record.variant)
                })
                .and_then(|variant| variant.recommended.clone())
                .map(|recommended| recommended.revision)
        });
        let mut entry = json!({
            "skill": record.skill,
            "variant": record.variant,
            "target": record.target,
            "targetName": record.target_name,
            "fromRevision": record.revision,
            "toRevision": to_revision,
            "next": format!("library-distribute {}", record.skill),
        });
        crate::local_edits::annotate_guarded_impact(loc, record, &mut entry);
        impact.push(entry);
    }
    impact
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
        "source": item.source,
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
                    "source": record.source,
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
    // 整个 Skill 的回收站项来自 deletions.json（#29）。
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
                let protected = crate::library_usage::protected_list(protection, &revisions);
                let deleted_at = record
                    .value
                    .get("deletedAt")
                    .and_then(Value::as_str)
                    .unwrap_or(&record.recorded_at)
                    .to_string();
                let expires = expires_at(&deleted_at);
                let expired = expires.is_some_and(|time| now >= time);
                let (action, reason) = if !expired {
                    ("keep", Some("未到期"))
                } else if !protected.is_empty() {
                    ("keep", Some("受保护"))
                } else {
                    ("purge", None)
                };
                planned.push(json!({
                    "id": format!("skill:{}", record.normalized),
                    "kind": "skill",
                    "deletedAt": deleted_at,
                    "expiresAt": expires.map(rfc3339),
                    "expired": expired,
                    "action": action,
                    "reason": reason,
                    "protectedRevisions": protected,
                }));
            }
        }
    }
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
    let cutoff = now - chrono::Duration::days(RETENTION_DAYS);
    let expired_entries = crate::library_history::expired_count(&loc.data_dir, cutoff);
    let canonical = json!({
        "trash": items,
        "historyExpiredEntries": expired_entries,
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
        "trash": items,
        "history": {"expiredEntries": expired_entries},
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
    let now_time = now_text();
    let now = rfc3339(now_time);
    let mut items = read_items(loc)?;
    let mut records = crate::library_deletions::read_records(loc)?;
    let index = crate::library_revisions::read_index(loc)?;

    // 待清理 id 集合与各项修订。
    let mut purge_ids: Vec<String> = Vec::new();
    let mut kept = Vec::new();
    let mut revisions_by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for planned in plan["trash"].as_array().cloned().unwrap_or_default() {
        let id = planned["id"].as_str().unwrap_or_default().to_string();
        if planned["action"] != "purge" {
            kept.push(id);
            continue;
        }
        let revisions = if let Some(item) = items.iter().find(|item| item.id == id) {
            item_revisions(item)
        } else if let Some(normalized) = id.strip_prefix("skill:") {
            records
                .iter()
                .find(|record| record.normalized == normalized)
                .map(|record| {
                    let mut list: Vec<String> = record
                        .entries
                        .iter()
                        .map(|entry| entry.revision.clone())
                        .collect();
                    list.sort();
                    list.dedup();
                    list
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        revisions_by_id.insert(id.clone(), revisions);
        purge_ids.push(id);
    }

    // 引用检查：本机索引、不在清理集合内的未清理回收站项与删除记录。
    let purging: std::collections::BTreeSet<&str> = purge_ids.iter().map(String::as_str).collect();
    let referenced_elsewhere = |revision: &str| -> bool {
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
        if in_index {
            return true;
        }
        let in_trash = items.iter().any(|item| {
            !purging.contains(item.id.as_str())
                && item.purged_at.is_none()
                && item.entries.iter().any(|entry| entry.revision == revision)
        });
        if in_trash {
            return true;
        }
        records.iter().any(|record| {
            !purging.contains(format!("skill:{}", record.normalized).as_str())
                && record.purged_at.is_none()
                && !record.value.is_null()
                && record
                    .entries
                    .iter()
                    .any(|entry| entry.revision == revision)
        })
    };

    let library = loc.data_dir.join("library");
    let mut removed_revisions = Vec::new();
    for revisions in revisions_by_id.values() {
        for revision in revisions {
            if removed_revisions.contains(revision) || referenced_elsewhere(revision) {
                continue;
            }
            if let Some(hex) = revision_hex(revision) {
                let dir = library.join("revisions").join(hex);
                if dir.exists() {
                    remove_revision(&library, &dir)?;
                }
            }
            removed_revisions.push(revision.clone());
        }
    }
    removed_revisions.sort();
    removed_revisions.dedup();

    // 桶内对象：没有任何设备清单引用才删除；清单不可读则保留。
    let removed_remote = if removed_revisions.is_empty() {
        0
    } else {
        crate::library_sync::purge_remote_objects(loc, &removed_revisions)
    };

    // 回收站项：mcp 删除，其余写 purgedAt；Skill 记录写 purgedAt。
    let mut index_to_remove = Vec::new();
    for (position, item) in items.iter_mut().enumerate() {
        if !purging.contains(item.id.as_str()) {
            continue;
        }
        if item.kind == "mcpServer" {
            index_to_remove.push(position);
        } else {
            item.purged_at = Some(now.clone());
        }
    }
    for position in index_to_remove.into_iter().rev() {
        items.remove(position);
    }
    write_items(loc, &items)?;
    let mut records_changed = false;
    for record in records.iter_mut() {
        if purging.contains(format!("skill:{}", record.normalized).as_str()) {
            record.purged_at = Some(now.clone());
            records_changed = true;
        }
    }
    if records_changed {
        crate::library_deletions::write_records(loc, &records)?;
    }

    // 历史：删除 at 早于 now-30d 的条目。
    let cutoff = now_time - chrono::Duration::days(RETENTION_DAYS);
    let removed_history = crate::library_history::purge_expired(&loc.data_dir, cutoff).unwrap_or(0);

    Ok(json!({
        "purged": purge_ids,
        "kept": kept,
        "removedRevisions": removed_revisions,
        "removedRemoteObjects": removed_remote,
        "removedHistoryEntries": removed_history,
    }))
}

/// 清理一个修订：先整体移出资源库再删除。移不动（例如文件被占用）时原内容与保护都不变；
/// 移出后没删干净的部分留在 .staging，下次写入资源库时继续清理。
fn remove_revision(library: &std::path::Path, dir: &std::path::Path) -> AppResult<()> {
    let staging_base = library.join(".staging");
    let staging_root = staging_base.join(format!("purge-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&staging_root)?;
    let moved = crate::library::fail_point("library-purge:move")
        .and_then(|()| Ok(std::fs::rename(dir, staging_root.join("rev"))?));
    crate::library_revisions::cleanup_staging(&staging_root, &staging_base);
    moved.map_err(|error| {
        AppError::Message(format!(
            "清理修订失败，原内容未改动：{}：{error}",
            dir.display()
        ))
    })
}

// ---- 变体/版本墓碑同步（DESIGN §3）----

/// 版本/变体 trash 项对应的结构墓碑键；其他 kind 返回 None。
fn partial_tombstone_key(item: &TrashItem) -> Option<String> {
    let normalized = item.normalized.as_deref()?;
    let variant = item.variant.as_deref()?;
    match item.kind.as_str() {
        "version" => Some(format!(
            "tombstone/version/{}/{}/{}",
            crate::library_sync_meta::encode_key_part(normalized),
            crate::library_sync_meta::encode_key_part(variant),
            crate::library_sync_meta::encode_key_part(item.version.as_deref()?)
        )),
        "variant" => Some(format!(
            "tombstone/variant/{}/{}",
            crate::library_sync_meta::encode_key_part(normalized),
            crate::library_sync_meta::encode_key_part(variant)
        )),
        _ => None,
    }
}

/// 解析墓碑键：返回（是否版本级, normalized, variant, version）。
fn parse_partial_key(key: &str) -> Option<(bool, String, String, Option<String>)> {
    let rest = key.strip_prefix("tombstone/")?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["version", skill, variant, version] => Some((
            true,
            crate::library_sync_meta::decode_key_part(skill)?,
            crate::library_sync_meta::decode_key_part(variant)?,
            Some(crate::library_sync_meta::decode_key_part(version)?),
        )),
        ["variant", skill, variant] => Some((
            false,
            crate::library_sync_meta::decode_key_part(skill)?,
            crate::library_sync_meta::decode_key_part(variant)?,
            None,
        )),
        _ => None,
    }
}

fn item_id_for_key(
    is_version: bool,
    normalized: &str,
    variant: &str,
    version: Option<&str>,
) -> String {
    if is_version {
        format!(
            "version:{}/{}/{}",
            normalized,
            variant,
            version.unwrap_or_default()
        )
    } else {
        format!("variant:{}/{}", normalized, variant)
    }
}

/// 本机 trash 中活跃版本/变体项的墓碑键值（value 非 null），供结构层发布。
pub(crate) fn local_tombstone_entries(loc: &LegacyLocations) -> Vec<(String, Value)> {
    read_items(loc)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            if item.value.is_null() {
                return None;
            }
            partial_tombstone_key(item).map(|key| (key, item.value.clone()))
        })
        .collect()
}

/// 该修订是否被本机任一 version/variant 墓碑覆盖（value 非 null，含已 purged），用于拉取过滤。
pub(crate) fn revision_blocked(loc: &LegacyLocations, normalized: &str, revision: &str) -> bool {
    let Ok(items) = read_items(loc) else {
        return false;
    };
    items.iter().any(|item| {
        if item.value.is_null()
            || !matches!(item.kind.as_str(), "version" | "variant")
            || item.normalized.as_deref() != Some(normalized)
        {
            return false;
        }
        let in_item = item.entries.iter().any(|entry| entry.revision == revision);
        let in_value = item
            .value
            .get("entries")
            .and_then(Value::as_array)
            .is_some_and(|list| {
                list.iter()
                    .any(|entry| entry.get("revision").and_then(Value::as_str) == Some(revision))
            });
        in_item || in_value
    })
}

fn find_item_by_key(items: &[TrashItem], key: &str) -> Option<usize> {
    items.iter().position(|item| {
        matches!(item.kind.as_str(), "version" | "variant")
            && partial_tombstone_key(item).as_deref() == Some(key)
    })
}

/// 把 trash 项条目回索引（幂等：已存在的修订跳过）。调用方负责排序与写盘。
fn reinsert_entries(
    index: &mut LibraryIndex,
    display: &str,
    normalized: &str,
    variant_name: &str,
    entries: &[crate::library_deletions::DeletionEntry],
) -> bool {
    let mut changed = false;
    if entries.is_empty() {
        return false;
    }
    if !index
        .skills
        .iter()
        .any(|skill| crate::util::normalize_title(&skill.name) == normalized)
    {
        index.skills.push(crate::library::LibrarySkill {
            name: display.to_string(),
            categories: Vec::new(),
            variants: Vec::new(),
        });
        changed = true;
    }
    let skill = index
        .skills
        .iter_mut()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        .expect("刚插入");
    if !skill.variants.iter().any(|v| v.name == variant_name) {
        skill.variants.push(crate::library::LibraryVariant {
            name: variant_name.to_string(),
            targets: Vec::new(),
            recommended: None,
            versions: Vec::new(),
        });
        changed = true;
    }
    let variant = skill
        .variants
        .iter_mut()
        .find(|v| v.name == variant_name)
        .expect("刚插入");
    for entry in entries {
        let position = variant
            .versions
            .iter()
            .position(|v| v.version == entry.version)
            .unwrap_or_else(|| {
                variant.versions.push(crate::library::LibraryVersion {
                    version: entry.version.clone(),
                    version_inferred: entry.version_inferred,
                    revisions: Vec::new(),
                });
                changed = true;
                variant.versions.len() - 1
            });
        let version = &mut variant.versions[position];
        if !version
            .revisions
            .iter()
            .any(|revision| revision.revision == entry.revision)
        {
            version.revisions.push(crate::library::LibraryRevision {
                revision: entry.revision.clone(),
                imported_at: entry.imported_at.clone(),
                origins: entry.origins.clone(),
            });
            changed = true;
        }
    }
    changed
}

/// 应用收敛后的变体/版本墓碑（DESIGN §3）。不产生删改冲突；返回索引是否变化。
pub(crate) fn apply_partial_tombstone(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    next_base: &mut BTreeMap<String, MetaItem>,
    key: &str,
    value: &Value,
) -> Result<bool, String> {
    let Some((is_version, normalized, variant, version)) = parse_partial_key(key) else {
        return Err("malformed".to_string());
    };
    let id = item_id_for_key(is_version, &normalized, &variant, version.as_deref());
    let now = rfc3339(now_text());
    let mut items = read_items(loc).map_err(|_| "readFailed".to_string())?;

    if value.is_null() {
        // 恢复：有项且未 purged → 条目回索引、parkedMeta 重新应用并回 base、删项；
        // 已 purged → 只删项；无项 → 无操作。
        let Some(position) = find_item_by_key(&items, key) else {
            return Ok(false);
        };
        let item = items.remove(position);
        write_items(loc, &items).map_err(|_| "writeFailed".to_string())?;
        if item.purged_at.is_some() {
            return Ok(false);
        }
        let display = item.skill.clone().unwrap_or_else(|| normalized.clone());
        let variant_name = item.variant.clone().unwrap_or(variant.clone());
        let changed = reinsert_entries(index, &display, &normalized, &variant_name, &item.entries);
        for (scoped_key, meta) in &item.parked_meta {
            crate::library_sync_meta::apply_remote_item(loc, index, scoped_key, &meta.value)?;
            next_base.insert(scoped_key.clone(), meta.clone());
        }
        Ok(changed)
    } else {
        let covered: std::collections::BTreeSet<String> = value
            .get("entries")
            .and_then(Value::as_array)
            .ok_or_else(|| "malformed".to_string())?
            .iter()
            .filter_map(|entry| {
                entry
                    .get("revision")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        let display = value
            .get("skill")
            .and_then(Value::as_str)
            .ok_or_else(|| "malformed".to_string())?
            .to_string();
        let deleted_at = value
            .get("deletedAt")
            .and_then(Value::as_str)
            .unwrap_or(&now)
            .to_string();

        // 本机该范围内被墓碑覆盖的修订移出索引；空版本、空变体随之移除。
        let mut removed: Vec<crate::library_deletions::DeletionEntry> = Vec::new();
        let mut changed = false;
        let mut remove_skill = false;
        if let Some(skill_position) = index
            .skills
            .iter()
            .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
        {
            let skill = &mut index.skills[skill_position];
            if let Some(variant_position) = skill.variants.iter().position(|v| v.name == variant) {
                let variant_entry = &mut skill.variants[variant_position];
                let mut kept_versions: Vec<crate::library::LibraryVersion> = Vec::new();
                let versions = std::mem::take(&mut variant_entry.versions);
                for version_entry in versions {
                    if is_version && version_entry.version != version.clone().unwrap_or_default() {
                        kept_versions.push(version_entry);
                        continue;
                    }
                    let version_inferred = version_entry.version_inferred;
                    let version_label = version_entry.version.clone();
                    let mut kept_revisions = Vec::new();
                    for revision in version_entry.revisions {
                        if covered.contains(&revision.revision) {
                            removed.push(crate::library_deletions::DeletionEntry {
                                variant: variant.clone(),
                                version: version_label.clone(),
                                version_inferred,
                                revision: revision.revision,
                                imported_at: revision.imported_at,
                                origins: revision.origins,
                            });
                            changed = true;
                        } else {
                            kept_revisions.push(revision);
                        }
                    }
                    if !kept_revisions.is_empty() {
                        kept_versions.push(crate::library::LibraryVersion {
                            version: version_label,
                            version_inferred,
                            revisions: kept_revisions,
                        });
                    }
                }
                variant_entry.versions = kept_versions;
                if variant_entry.versions.is_empty() {
                    skill.variants.remove(variant_position);
                }
                remove_skill = skill.variants.is_empty();
            }
        }
        if remove_skill {
            index
                .skills
                .retain(|skill| crate::util::normalize_title(&skill.name) != normalized);
        }

        // variant 墓碑：next_base 中 variant/<s>/<v>/ 键停入 parkedMeta。
        let mut parked_meta = BTreeMap::new();
        if !is_version {
            let prefix = format!(
                "variant/{}/{}/",
                crate::library_sync_meta::encode_key_part(&normalized),
                crate::library_sync_meta::encode_key_part(&variant)
            );
            let scoped: Vec<String> = next_base
                .keys()
                .filter(|key| key.starts_with(&prefix))
                .cloned()
                .collect();
            for scoped_key in scoped {
                if let Some(item) = next_base.remove(&scoped_key) {
                    parked_meta.insert(scoped_key, item);
                }
            }
        }

        // 写 trash 项（source sync；本机先删的保持 local）。
        if let Some(position) = find_item_by_key(&items, key) {
            let existing = &mut items[position];
            for entry in removed {
                if !existing.entries.iter().any(|kept| {
                    kept.variant == entry.variant
                        && kept.version == entry.version
                        && kept.revision == entry.revision
                }) {
                    existing.entries.push(entry);
                }
            }
            existing.parked_meta.extend(parked_meta);
            existing.value = value.clone();
            if existing.source != "local" {
                existing.source = "sync".to_string();
            }
        } else {
            items.push(TrashItem {
                id,
                kind: if is_version { "version" } else { "variant" }.to_string(),
                skill: Some(display),
                normalized: Some(normalized),
                variant: Some(variant),
                version: if is_version { version } else { None },
                entries: removed,
                parked_meta,
                server: None,
                value: value.clone(),
                deleted_at,
                source: "sync".to_string(),
                recorded_at: now,
                purged_at: None,
            });
        }
        write_items(loc, &items).map_err(|_| "writeFailed".to_string())?;
        Ok(changed)
    }
}

/// 服务文件重建时清掉对应 mcp 回收站项（恢复经同步到达）。
pub(crate) fn clear_mcp_trash_in(data_dir: &std::path::Path, name: &str) {
    let id = format!("mcp:{}", name.to_lowercase());
    if let Ok(mut items) = read_items_in(data_dir) {
        let before = items.len();
        items.retain(|item| item.id != id);
        if items.len() != before {
            let _ = write_items_in(data_dir, &items);
        }
    }
}
