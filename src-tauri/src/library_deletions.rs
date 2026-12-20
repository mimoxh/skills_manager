//! 资源库删除记录（墓碑）：本机 deletions.json 的读写、Skill 删除与远端墓碑应用（#29）。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library::LibraryIndex,
    library_sync_meta::{normalized_clock, MetaItem},
};
use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeletionEntry {
    pub(crate) variant: String,
    pub(crate) version: String,
    pub(crate) version_inferred: bool,
    pub(crate) revision: String,
    pub(crate) imported_at: String,
    #[serde(default)]
    pub(crate) origins: Vec<crate::library::LibraryOrigin>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeletionRecord {
    pub(crate) normalized: String,
    pub(crate) value: Value,
    #[serde(default)]
    pub(crate) entries: Vec<DeletionEntry>,
    #[serde(default)]
    pub(crate) parked_meta: BTreeMap<String, MetaItem>,
    pub(crate) source: String,
    pub(crate) recorded_at: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeletionsFile {
    format_version: u32,
    #[serde(default)]
    skills: Vec<DeletionRecord>,
}

fn deletions_path(loc: &LegacyLocations) -> std::path::PathBuf {
    loc.data_dir.join("library/deletions.json")
}

pub(crate) fn read_records(loc: &LegacyLocations) -> AppResult<Vec<DeletionRecord>> {
    let path = deletions_path(loc);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let file: DeletionsFile = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("删除记录无法解析：{error}")))?;
    if file.format_version != 1 {
        return Err(AppError::Message(format!(
            "删除记录格式版本不受支持：{}",
            file.format_version
        )));
    }
    Ok(file.skills)
}

fn write_records(loc: &LegacyLocations, records: &[DeletionRecord]) -> AppResult<()> {
    let file = DeletionsFile {
        format_version: 1,
        skills: records.to_vec(),
    };
    crate::mcp_library::atomic_write_str(
        &deletions_path(loc),
        &format!("{}\n", serde_json::to_string_pretty(&file)?),
    )
}

pub(crate) fn record_for<'a>(
    records: &'a [DeletionRecord],
    normalized: &str,
) -> Option<&'a DeletionRecord> {
    records
        .iter()
        .find(|record| record.normalized == normalized)
}

pub(crate) fn tombstone_key(normalized: &str) -> String {
    format!(
        "tombstone/skill/{}",
        crate::library_sync_meta::encode_key_part(normalized)
    )
}

/// 该 Skill 的元数据键前缀（skill/<enc>/… 与 variant/<enc>/…）。
pub(crate) fn key_scoped_to(key: &str, normalized: &str) -> bool {
    let encoded = crate::library_sync_meta::encode_key_part(normalized);
    key.starts_with(&format!("skill/{encoded}/")) || key.starts_with(&format!("variant/{encoded}/"))
}

fn sorted_tombstone_entries(entries: &[DeletionEntry]) -> Vec<Value> {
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

fn build_tombstone_value(
    display: &str,
    entries: &[DeletionEntry],
    clocks: &BTreeMap<String, BTreeMap<String, u64>>,
    deleted_at: &str,
) -> Value {
    json!({
        "skill": display,
        "entries": sorted_tombstone_entries(entries),
        "deletedAt": deleted_at,
        "clocks": clocks,
    })
}

fn collect_skill_entries(index: &LibraryIndex, skill_position: usize) -> Vec<DeletionEntry> {
    let skill = &index.skills[skill_position];
    let mut entries = Vec::new();
    for variant in &skill.variants {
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
    }
    entries
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedSkill {
    pub skill: String,
    pub revisions: Vec<String>,
    pub deleted_at: String,
}

/// 从资源库删除整个 Skill：索引移除、scoped 元数据停入删除记录、生成墓碑值。
/// 修订内容目录保留在磁盘上；不碰任何 Harness 安装。
pub(crate) fn delete_skill(loc: &LegacyLocations, name: &str) -> AppResult<DeletedSkill> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;
    let mut index = crate::library_revisions::read_index(loc)?;
    let normalized = crate::util::normalize_title(name);
    let Some(skill_position) = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return Err(AppError::Message(format!("资源库中没有 Skill {name}")));
    };
    let display = index.skills[skill_position].name.clone();
    let mut entries = collect_skill_entries(&index, skill_position);

    // scoped 元数据从 meta_base 停入删除记录（无同步配置时没有 meta_base）。
    let mut state = crate::library_sync::load_state(loc)?;
    let mut parked_meta = BTreeMap::new();
    if let Some(state) = state.as_mut() {
        let scoped: Vec<String> = state
            .meta_base
            .keys()
            .filter(|key| key_scoped_to(key, &normalized))
            .cloned()
            .collect();
        for key in scoped {
            if let Some(item) = state.meta_base.remove(&key) {
                parked_meta.insert(key, item);
            }
        }
    }

    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut records = read_records(loc)?;
    let mut clocks: BTreeMap<String, BTreeMap<String, u64>> = parked_meta
        .iter()
        .map(|(key, item)| (key.clone(), normalized_clock(item)))
        .collect();
    if let Some(existing) = record_for(&records, &normalized) {
        // 再次删除同名 Skill：条目与 clock 取并集。
        let mut known: BTreeSet<(String, String, String)> = existing
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.variant.clone(),
                    entry.version.clone(),
                    entry.revision.clone(),
                )
            })
            .collect();
        for entry in &entries {
            known.insert((
                entry.variant.clone(),
                entry.version.clone(),
                entry.revision.clone(),
            ));
        }
        let _ = known;
        let mut merged_entries = existing.entries.clone();
        for entry in entries.iter() {
            if !merged_entries.iter().any(|kept| {
                kept.variant == entry.variant
                    && kept.version == entry.version
                    && kept.revision == entry.revision
            }) {
                merged_entries.push(entry.clone());
            }
        }
        entries = merged_entries;
        if let Some(existing_clocks) = existing.value.get("clocks").and_then(Value::as_object) {
            for (key, clock) in existing_clocks {
                if clocks.contains_key(key) {
                    continue;
                }
                if let Ok(clock) = serde_json::from_value::<BTreeMap<String, u64>>(clock.clone()) {
                    clocks.insert(key.clone(), clock);
                }
            }
        }
    }
    let value = build_tombstone_value(&display, &entries, &clocks, &now);

    index.skills.remove(skill_position);
    crate::library_revisions::sort_index(&mut index);
    crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;

    let parked_meta = if let Some(existing) = record_for(&records, &normalized) {
        let mut merged = existing.parked_meta.clone();
        merged.extend(parked_meta);
        merged
    } else {
        parked_meta
    };
    let record = DeletionRecord {
        normalized: normalized.clone(),
        value,
        entries: entries.clone(),
        parked_meta,
        source: "local".to_string(),
        recorded_at: now.clone(),
    };
    records.retain(|kept| kept.normalized != normalized);
    records.push(record);
    write_records(loc, &records)?;

    if let Some(state) = state.as_mut() {
        crate::library_sync::save_state(loc, state)?;
    }

    let mut revisions: Vec<String> = entries.iter().map(|entry| entry.revision.clone()).collect();
    revisions.sort();
    revisions.dedup();
    Ok(DeletedSkill {
        skill: display,
        revisions,
        deleted_at: now,
    })
}

fn parse_tombstone(
    value: &Value,
) -> Result<
    (
        String,
        BTreeSet<String>,
        BTreeMap<String, BTreeMap<String, u64>>,
    ),
    String,
> {
    let skill = value
        .get("skill")
        .and_then(Value::as_str)
        .ok_or_else(|| "malformed".to_string())?
        .to_string();
    let mut revisions = BTreeSet::new();
    for entry in value
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| "malformed".to_string())?
    {
        let revision = entry
            .get("revision")
            .and_then(Value::as_str)
            .ok_or_else(|| "malformed".to_string())?;
        if entry.get("variant").and_then(Value::as_str).is_none()
            || entry.get("version").and_then(Value::as_str).is_none()
        {
            return Err("malformed".to_string());
        }
        revisions.insert(revision.to_string());
    }
    let mut clocks = BTreeMap::new();
    if let Some(map) = value.get("clocks").and_then(Value::as_object) {
        for (key, clock) in map {
            let clock: BTreeMap<String, u64> =
                serde_json::from_value(clock.clone()).map_err(|_| "malformed".to_string())?;
            clocks.insert(key.clone(), clock);
        }
    }
    Ok((skill, revisions, clocks))
}

fn upsert_sync_record(
    loc: &LegacyLocations,
    normalized: &str,
    value: &Value,
    entries: Vec<DeletionEntry>,
    parked_meta: BTreeMap<String, MetaItem>,
) -> Result<(), String> {
    let mut records = read_records(loc).map_err(|_| "writeFailed".to_string())?;
    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    if let Some(existing) = records
        .iter_mut()
        .find(|record| record.normalized == normalized)
    {
        existing.value = value.clone();
        for entry in entries {
            if !existing.entries.iter().any(|kept| {
                kept.variant == entry.variant
                    && kept.version == entry.version
                    && kept.revision == entry.revision
            }) {
                existing.entries.push(entry);
            }
        }
        existing.parked_meta.extend(parked_meta);
        existing.source = "sync".to_string();
        existing.recorded_at = now;
    } else {
        records.push(DeletionRecord {
            normalized: normalized.to_string(),
            value: value.clone(),
            entries,
            parked_meta,
            source: "sync".to_string(),
            recorded_at: now,
        });
    }
    write_records(loc, &records).map_err(|_| "writeFailed".to_string())
}

/// 应用远端墓碑。返回 Ok(index 是否变化)；Err 由调用方按推迟/冲突处理。
pub(crate) fn apply_tombstone(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    meta_base: &BTreeMap<String, MetaItem>,
    next_base: &mut BTreeMap<String, MetaItem>,
    key: &str,
    value: &Value,
) -> Result<bool, String> {
    let normalized = key
        .strip_prefix("tombstone/skill/")
        .and_then(crate::library_sync_meta::decode_key_part)
        .ok_or_else(|| "malformed".to_string())?;
    if value.is_null() {
        // 恢复（删除被撤销）在后续切片实现；本机没有记录时是无操作。
        let records = read_records(loc).map_err(|_| "readFailed".to_string())?;
        if record_for(&records, &normalized).is_none() {
            return Ok(false);
        }
        return Err("unsupported".to_string());
    }
    let (_display, tombstone_revisions, clocks) = parse_tombstone(value)?;
    let skill_position = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized);

    let Some(skill_position) = skill_position else {
        // 本机没有同名 Skill：只记录。
        upsert_sync_record(loc, &normalized, value, Vec::new(), BTreeMap::new())?;
        return Ok(false);
    };
    let local_entries = collect_skill_entries(index, skill_position);
    let shares_revision = local_entries
        .iter()
        .any(|entry| tombstone_revisions.contains(&entry.revision));
    if !shares_revision {
        // 无关的同名 Skill：只记录。
        upsert_sync_record(loc, &normalized, value, Vec::new(), BTreeMap::new())?;
        return Ok(false);
    }
    let all_covered = local_entries
        .iter()
        .all(|entry| tombstone_revisions.contains(&entry.revision));
    if !all_covered {
        return Err("modified".to_string());
    }

    // 每个 scoped 键：本机没有未发布改动，且 base clock 被 clocks[key] 支配或相等。
    let scoped_keys: Vec<String> = meta_base
        .keys()
        .filter(|key| key_scoped_to(key, &normalized))
        .cloned()
        .collect();
    let (local_items, implicit_presets) =
        crate::library_sync_meta::collect_local_items_public(loc, index, meta_base)
            .map_err(|_| "readFailed".to_string())?;
    for scoped_key in &scoped_keys {
        let Some(base) = meta_base.get(scoped_key) else {
            continue;
        };
        if let Some(local_value) = local_items.get(scoped_key) {
            let user_changed = local_value != &base.value
                && !implicit_presets.contains(scoped_key)
                && !crate::library_sync_meta::non_user_local_value(scoped_key, local_value, true);
            if user_changed {
                return Err("modified".to_string());
            }
        }
        let base_clock = normalized_clock(base);
        match clocks.get(scoped_key) {
            Some(recorded) => {
                let dominated_or_equal = base_clock.iter().all(|(device, component)| {
                    recorded.get(device).copied().unwrap_or(0) >= *component
                });
                if !dominated_or_equal {
                    return Err("modified".to_string());
                }
            }
            None => {
                if !base_clock.is_empty() {
                    return Err("modified".to_string());
                }
            }
        }
    }

    // 删除：本机条目与 scoped base 移入删除记录，从索引移除。
    let mut parked_meta = BTreeMap::new();
    for scoped_key in &scoped_keys {
        if let Some(item) = next_base.remove(scoped_key) {
            parked_meta.insert(scoped_key.clone(), item);
        }
    }
    upsert_sync_record(loc, &normalized, value, local_entries, parked_meta)?;
    index.skills.remove(skill_position);
    Ok(true)
}

/// 拉取过滤：normalized → 墓碑条目内的修订集合（静默跳过，不回灌）。
pub(crate) fn tombstone_revision_filter(
    loc: &LegacyLocations,
) -> BTreeMap<String, BTreeSet<String>> {
    let Ok(records) = read_records(loc) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for record in records {
        if record.value.is_null() {
            continue;
        }
        let mut revisions: BTreeSet<String> = record
            .entries
            .iter()
            .map(|entry| entry.revision.clone())
            .collect();
        if let Ok((_, value_revisions, _)) = parse_tombstone(&record.value) {
            revisions.extend(value_revisions);
        }
        out.insert(record.normalized, revisions);
    }
    out
}

/// 活跃的墓碑：供拉取与元数据过滤判断旧数据。
pub(crate) struct ActiveTombstone {
    pub(crate) normalized: String,
    pub(crate) clocks: BTreeMap<String, BTreeMap<String, u64>>,
    pub(crate) base_clock: BTreeMap<String, u64>,
    pub(crate) skill_exists: bool,
}

pub(crate) fn active_tombstones(
    loc: &LegacyLocations,
    meta_base: &BTreeMap<String, MetaItem>,
    index: &LibraryIndex,
) -> Vec<ActiveTombstone> {
    let Ok(records) = read_records(loc) else {
        return Vec::new();
    };
    records
        .iter()
        .filter(|record| !record.value.is_null())
        .map(|record| {
            let clocks = parse_tombstone(&record.value)
                .map(|(_, _, clocks)| clocks)
                .unwrap_or_default();
            let base_clock = meta_base
                .get(&tombstone_key(&record.normalized))
                .map(normalized_clock)
                .unwrap_or_default();
            let skill_exists = index
                .skills
                .iter()
                .any(|skill| crate::util::normalize_title(&skill.name) == record.normalized);
            ActiveTombstone {
                normalized: record.normalized.clone(),
                clocks,
                base_clock,
                skill_exists,
            }
        })
        .collect()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDeletionView {
    pub kind: String,
    pub skill: String,
    pub revisions: Vec<String>,
    pub deleted_at: Option<String>,
    pub source: String,
}

/// 「这些修订已在资源库删除」标记；不碰任何 Harness。
pub(crate) fn library_deletions_view(loc: &LegacyLocations) -> Vec<LibraryDeletionView> {
    let Ok(records) = read_records(loc) else {
        return Vec::new();
    };
    records
        .iter()
        .map(|record| {
            let mut revisions: Vec<String> = record
                .entries
                .iter()
                .map(|entry| entry.revision.clone())
                .collect();
            if revisions.is_empty() {
                if let Ok((_, value_revisions, _)) = parse_tombstone(&record.value) {
                    revisions.extend(value_revisions);
                }
            }
            revisions.sort();
            revisions.dedup();
            LibraryDeletionView {
                kind: "skill".to_string(),
                skill: record
                    .value
                    .get("skill")
                    .and_then(Value::as_str)
                    .unwrap_or(&record.normalized)
                    .to_string(),
                revisions,
                deleted_at: record
                    .value
                    .get("deletedAt")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                source: record.source.clone(),
            }
        })
        .collect()
}
