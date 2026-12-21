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
    #[serde(default)]
    pub(crate) purged_at: Option<String>,
    /// 本机删除时索引中的 Skill 原样（分类含锁定、变体目标与推荐）；只供本机回收站恢复，不进墓碑、不同步。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) local_skill: Option<crate::library::LibrarySkill>,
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

pub(crate) fn write_records(loc: &LegacyLocations, records: &[DeletionRecord]) -> AppResult<()> {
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

fn deletion_display(record: &DeletionRecord) -> String {
    record
        .value
        .get("skill")
        .and_then(Value::as_str)
        .unwrap_or(&record.normalized)
        .to_string()
}

fn indexed(index: &LibraryIndex, normalized: &str) -> bool {
    index
        .skills
        .iter()
        .any(|skill| crate::util::normalize_title(&skill.name) == normalized)
}

/// 已删除的 Skill 显示名列表：删除记录 value 非 null 且索引里没有同名 Skill。
pub(crate) fn deleted_skill_names(loc: &LegacyLocations, index: &LibraryIndex) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(records) = read_records(loc) {
        for record in records.iter().filter(|record| !record.value.is_null()) {
            if !indexed(index, &record.normalized) {
                names.push(deletion_display(record));
            }
        }
    }
    names.sort();
    names
}

/// 按名字查询已删除 Skill 的显示名；同名 Skill 已重新入库或无记录时返回 None。
pub(crate) fn deleted_skill_display(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    name: &str,
) -> Option<String> {
    let normalized = crate::util::normalize_title(name);
    let records = read_records(loc).ok()?;
    let record = records
        .iter()
        .find(|record| record.normalized == normalized && !record.value.is_null())?;
    if indexed(index, &record.normalized) {
        return None;
    }
    Some(deletion_display(record))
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

    let removed_skill = index.skills.remove(skill_position);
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
        purged_at: None,
        local_skill: Some(removed_skill),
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
        // 本机先删除的记录来源保持 local（验收：来源不被对端收敛覆盖）。
        if existing.source != "local" {
            existing.source = "sync".to_string();
        }
        existing.recorded_at = now;
    } else {
        records.push(DeletionRecord {
            normalized: normalized.to_string(),
            value: value.clone(),
            entries,
            parked_meta,
            source: "sync".to_string(),
            recorded_at: now,
            purged_at: None,
            local_skill: None,
        });
    }
    write_records(loc, &records).map_err(|_| "writeFailed".to_string())
}

/// 远端墓碑的应用结果（DESIGN §3）。
pub(crate) enum TombstoneApply {
    /// 已应用；bool 为索引是否变化。
    Applied(bool),
    /// 删改冲突：值是修改方的本机侧表示 {skill, addedEntries, modifiedKeys}。
    Conflict(Value),
}

fn entry_json(variant: &str, version: &str, revision: &str) -> Value {
    json!({"variant": variant, "version": version, "revision": revision})
}

/// 修改方本机侧表示：本机修订中不在墓碑内的为 addedEntries；
/// scoped 键未通过「无未发布改动且 base clock 被支配」检查的进 modifiedKeys。
fn modifier_side_value(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    meta_base: &BTreeMap<String, MetaItem>,
    skill_position: usize,
    normalized: &str,
    tombstone_revisions: &BTreeSet<String>,
    clocks: &BTreeMap<String, BTreeMap<String, u64>>,
) -> Result<(Value, Vec<Value>, BTreeMap<String, BTreeMap<String, u64>>), String> {
    let display = index.skills[skill_position].name.clone();
    let local_entries = collect_skill_entries(index, skill_position);
    let mut added = Vec::new();
    for entry in &local_entries {
        if !tombstone_revisions.contains(&entry.revision) {
            added.push(entry_json(&entry.variant, &entry.version, &entry.revision));
        }
    }
    let (local_items, implicit_presets) =
        crate::library_sync_meta::collect_local_items_public(loc, index, meta_base)
            .map_err(|_| "readFailed".to_string())?;
    // scoped 键取 base 与本机两侧的并集：有本机值但没有 base 也是未发布改动。
    let mut scoped_keys: BTreeSet<String> = meta_base
        .keys()
        .filter(|key| key_scoped_to(key, normalized))
        .cloned()
        .collect();
    scoped_keys.extend(
        local_items
            .keys()
            .filter(|key| key_scoped_to(key, normalized))
            .cloned(),
    );
    let mut modified_keys = BTreeMap::new();
    for scoped_key in scoped_keys {
        let base = meta_base.get(&scoped_key);
        let local_value = local_items.get(&scoped_key);
        let user_changed = match (base, local_value) {
            (Some(base), Some(value)) => {
                value != &base.value
                    && !implicit_presets.contains(&scoped_key)
                    && !crate::library_sync_meta::non_user_local_value(&scoped_key, value, true)
            }
            (None, Some(value)) => {
                !value.is_null()
                    && !implicit_presets.contains(&scoped_key)
                    && !crate::library_sync_meta::non_user_local_value(&scoped_key, value, false)
            }
            _ => false,
        };
        let clock_blocked = match base {
            Some(base) => {
                let base_clock = normalized_clock(base);
                match clocks.get(&scoped_key) {
                    Some(recorded) => !base_clock.iter().all(|(device, component)| {
                        recorded.get(device).copied().unwrap_or(0) >= *component
                    }),
                    None => !base_clock.is_empty(),
                }
            }
            None => false,
        };
        if user_changed || clock_blocked {
            let clock = base.map(normalized_clock).unwrap_or_default();
            modified_keys.insert(scoped_key, clock);
        }
    }
    let value = json!({
        "skill": display,
        "addedEntries": added,
        "modifiedKeys": modified_keys,
    });
    Ok((value, added, modified_keys))
}

/// 应用远端墓碑（DESIGN §3）。
pub(crate) fn apply_tombstone(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    meta_base: &BTreeMap<String, MetaItem>,
    next_base: &mut BTreeMap<String, MetaItem>,
    key: &str,
    value: &Value,
) -> Result<TombstoneApply, String> {
    let normalized = key
        .strip_prefix("tombstone/skill/")
        .and_then(crate::library_sync_meta::decode_key_part)
        .ok_or_else(|| "malformed".to_string())?;
    if value.is_null() {
        // 删除被撤销：按删除方 --keep 相同的方式恢复；本机没有记录时是无操作。
        return restore_from_record(loc, index, next_base, &normalized)
            .map(TombstoneApply::Applied);
    }
    let (_display, tombstone_revisions, clocks) = parse_tombstone(value)?;
    let skill_position = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized);

    let Some(skill_position) = skill_position else {
        // 本机没有同名 Skill：只记录。
        upsert_sync_record(loc, &normalized, value, Vec::new(), BTreeMap::new())?;
        return Ok(TombstoneApply::Applied(false));
    };
    let local_entries = collect_skill_entries(index, skill_position);
    let shares_revision = local_entries
        .iter()
        .any(|entry| tombstone_revisions.contains(&entry.revision));
    if !shares_revision {
        // 无关的同名 Skill：只记录。
        upsert_sync_record(loc, &normalized, value, Vec::new(), BTreeMap::new())?;
        return Ok(TombstoneApply::Applied(false));
    }
    let (side_value, added, modified_keys) = modifier_side_value(
        loc,
        index,
        meta_base,
        skill_position,
        &normalized,
        &tombstone_revisions,
        &clocks,
    )?;
    let all_covered = local_entries
        .iter()
        .all(|entry| tombstone_revisions.contains(&entry.revision));
    if !all_covered || !modified_keys.is_empty() || !added.is_empty() {
        return Ok(TombstoneApply::Conflict(side_value));
    }

    // 删除：本机条目与 scoped base 移入删除记录，从索引移除。
    let scoped_keys: Vec<String> = meta_base
        .keys()
        .filter(|key| key_scoped_to(key, &normalized))
        .cloned()
        .collect();
    let mut parked_meta = BTreeMap::new();
    for scoped_key in &scoped_keys {
        if let Some(item) = next_base.remove(scoped_key) {
            parked_meta.insert(scoped_key.clone(), item);
        }
    }
    upsert_sync_record(loc, &normalized, value, local_entries, parked_meta)?;
    index.skills.remove(skill_position);
    Ok(TombstoneApply::Applied(true))
}

/// 从删除记录恢复：条目回索引、parkedMeta 回 meta_base 并应用到索引、删除记录移除。
/// 调用方负责写索引；返回是否确有记录被恢复。
pub(crate) fn restore_from_record(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    meta_base: &mut BTreeMap<String, MetaItem>,
    normalized: &str,
) -> Result<bool, String> {
    let mut records = read_records(loc).map_err(|_| "readFailed".to_string())?;
    let Some(position) = records
        .iter()
        .position(|record| record.normalized == normalized)
    else {
        return Ok(false);
    };
    let record = records.remove(position);
    let display = record
        .value
        .get("skill")
        .and_then(Value::as_str)
        .unwrap_or(&record.normalized)
        .to_string();

    if !index
        .skills
        .iter()
        .any(|skill| crate::util::normalize_title(&skill.name) == normalized)
    {
        // 按 variant/version 分组重建索引条目；修订内容目录一直在磁盘上。
        let mut variants: Vec<crate::library::LibraryVariant> = Vec::new();
        for entry in &record.entries {
            let variant_position = variants
                .iter()
                .position(|variant| variant.name == entry.variant)
                .unwrap_or_else(|| {
                    variants.push(crate::library::LibraryVariant {
                        name: entry.variant.clone(),
                        targets: Vec::new(),
                        recommended: None,
                        versions: Vec::new(),
                    });
                    variants.len() - 1
                });
            let variant = &mut variants[variant_position];
            let version_position = variant
                .versions
                .iter()
                .position(|version| version.version == entry.version)
                .unwrap_or_else(|| {
                    variant.versions.push(crate::library::LibraryVersion {
                        version: entry.version.clone(),
                        version_inferred: entry.version_inferred,
                        revisions: Vec::new(),
                    });
                    variant.versions.len() - 1
                });
            variant.versions[version_position]
                .revisions
                .push(crate::library::LibraryRevision {
                    revision: entry.revision.clone(),
                    imported_at: entry.imported_at.clone(),
                    origins: entry.origins.clone(),
                });
        }
        if !variants.is_empty() {
            index.skills.push(crate::library::LibrarySkill {
                name: display,
                categories: Vec::new(),
                variants,
            });
        }
    }

    for (scoped_key, item) in &record.parked_meta {
        crate::library_sync_meta::apply_remote_item(loc, index, scoped_key, &item.value)
            .map_err(|reason| format!("restoreFailed:{reason}"))?;
        meta_base.insert(scoped_key.clone(), item.clone());
    }
    crate::library_recommend::fill_missing_recommendations(index);
    write_records(loc, &records).map_err(|_| "writeFailed".to_string())?;
    Ok(true)
}

/// 删除方删改检测的暂存：按（normalized, 设备）聚合 addedEntries/modifiedKeys。
#[derive(Default)]
pub(crate) struct TombstoneScratch {
    devices: BTreeMap<(String, String), ScratchEntry>,
}

#[derive(Default)]
pub(crate) struct ScratchEntry {
    pub(crate) added_entries: Vec<Value>,
    pub(crate) modified_keys: BTreeMap<String, BTreeMap<String, u64>>,
    pub(crate) lineage: bool,
    pub(crate) stamp: String,
}

impl TombstoneScratch {
    fn entry_mut(&mut self, normalized: &str, device: &str) -> &mut ScratchEntry {
        self.devices
            .entry((normalized.to_string(), device.to_string()))
            .or_default()
    }

    pub(crate) fn note_lineage(&mut self, normalized: &str, device: &str, stamp: &str) {
        let entry = self.entry_mut(normalized, device);
        entry.lineage = true;
        if entry.stamp.is_empty() || entry.stamp.as_str() < stamp {
            entry.stamp = stamp.to_string();
        }
    }

    pub(crate) fn note_added(
        &mut self,
        normalized: &str,
        device: &str,
        variant: &str,
        version: &str,
        revision: &str,
        stamp: &str,
    ) {
        let entry = self.entry_mut(normalized, device);
        let item = entry_json(variant, version, revision);
        if !entry.added_entries.contains(&item) {
            entry.added_entries.push(item);
        }
        if entry.stamp.is_empty() || entry.stamp.as_str() < stamp {
            entry.stamp = stamp.to_string();
        }
    }

    pub(crate) fn note_modified(
        &mut self,
        normalized: &str,
        device: &str,
        key: &str,
        clock: &BTreeMap<String, u64>,
        stamp: &str,
    ) {
        let entry = self.entry_mut(normalized, device);
        entry.modified_keys.insert(key.to_string(), clock.clone());
        if entry.stamp.is_empty() || entry.stamp.as_str() < stamp {
            entry.stamp = stamp.to_string();
        }
    }

    pub(crate) fn lineage(&self, normalized: &str, device: &str) -> bool {
        self.devices
            .get(&(normalized.to_string(), device.to_string()))
            .is_some_and(|entry| entry.lineage)
    }
}

/// 删除方：把 scratch 里各设备的 addedEntries/modifiedKeys 汇总成每墓碑一个冲突（DESIGN §3）。
pub(crate) fn synthesize_deleter_conflicts(
    loc: &LegacyLocations,
    next_base: &BTreeMap<String, MetaItem>,
    scratch: &TombstoneScratch,
    report: &mut crate::library_sync::SyncReport,
) -> AppResult<()> {
    let records = read_records(loc)?;
    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    for record in records.iter().filter(|record| !record.value.is_null()) {
        let normalized = record.normalized.clone();
        let tkey = tombstone_key(&normalized);
        let display = record
            .value
            .get("skill")
            .and_then(Value::as_str)
            .unwrap_or(&normalized)
            .to_string();
        let mut candidates = Vec::new();
        for ((entry_normalized, device), entry) in &scratch.devices {
            if *entry_normalized != normalized {
                continue;
            }
            if entry.added_entries.is_empty() && entry.modified_keys.is_empty() {
                continue;
            }
            let mut added = entry.added_entries.clone();
            added.sort_by(|a, b| a.to_string().cmp(&b.to_string()));
            candidates.push(crate::library_sync_meta::ConflictCandidate {
                device: device.clone(),
                value: json!({
                    "skill": display,
                    "addedEntries": added,
                    "modifiedKeys": entry.modified_keys,
                }),
                stamp_at: entry.stamp.clone(),
                clock: BTreeMap::new(),
            });
        }
        if candidates.is_empty() {
            continue;
        }
        let remote_max = candidates
            .iter()
            .max_by(|a, b| (&a.stamp_at, &a.device).cmp(&(&b.stamp_at, &b.device)))
            .expect("候选非空")
            .clone();
        let local_clock = next_base
            .get(&tkey)
            .map(normalized_clock)
            .unwrap_or_default();
        report
            .metadata_conflicts
            .push(crate::library_sync_meta::MetadataConflict {
                kind: "skillTombstone".to_string(),
                key: tkey.clone(),
                local_value: record.value.clone(),
                remote_value: remote_max.value.clone(),
                remote_device: remote_max.device.clone(),
                remote_stamp_at: remote_max.stamp_at.clone(),
                detected_at: now.clone(),
                candidates,
                local_clock,
                id: tkey,
                category: "deleteModify".to_string(),
                resolutions: vec!["keep".to_string(), "delete".to_string()],
            });
    }
    Ok(())
}

fn union_entries_json(base: &Value, extra: &[Value]) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let push =
        |entry: &Value, seen: &mut BTreeSet<(String, String, String)>, out: &mut Vec<Value>| {
            let triple = (
                entry
                    .get("variant")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                entry
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                entry
                    .get("revision")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
            if seen.insert(triple) {
                out.push(entry.clone());
            }
        };
    for entry in base
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
    {
        push(entry, &mut seen, &mut out);
    }
    for entry in extra {
        push(entry, &mut seen, &mut out);
    }
    out.sort_by(|a, b| a.to_string().cmp(&b.to_string()));
    out
}

fn join_clock_json(
    clocks: &mut BTreeMap<String, BTreeMap<String, u64>>,
    key: &str,
    clock: &BTreeMap<String, u64>,
) {
    let merged = clocks.entry(key.to_string()).or_default();
    for (device, component) in clock {
        let current = merged.entry(device.clone()).or_insert(0);
        if *component > *current {
            *current = *component;
        }
    }
}

/// 解决 Skill 删改冲突（DESIGN §3「解决删改冲突（Skill）」）。
/// 写索引与删除记录、更新 meta_base；调用方负责移出冲突并保存 state。
pub(crate) fn resolve_tombstone_conflict(
    loc: &LegacyLocations,
    state: &mut crate::library_sync::LibrarySyncState,
    conflict: &crate::library_sync_meta::MetadataConflict,
    keep: bool,
) -> AppResult<Value> {
    let tkey = conflict.key.clone();
    let normalized = tkey
        .strip_prefix("tombstone/skill/")
        .and_then(crate::library_sync_meta::decode_key_part)
        .ok_or_else(|| AppError::Message(format!("冲突键无效：{tkey}")))?;
    let mut clock = conflict.local_clock.clone();
    for candidate in &conflict.candidates {
        for (device, component) in &candidate.clock {
            let current = clock.entry(device.clone()).or_insert(0);
            if *component > *current {
                *current = *component;
            }
        }
    }
    *clock.entry(state.device_id.clone()).or_insert(0) += 1;

    let mut index = crate::library_revisions::read_index(loc)?;
    let mut index_changed = false;
    let records = read_records(loc)?;
    let has_record = record_for(&records, &normalized).is_some();
    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);

    let value = if has_record {
        if keep {
            // 删除方保留：恢复条目与元数据，墓碑作废（null）。
            restore_from_record(loc, &mut index, &mut state.meta_base, &normalized)
                .map_err(|reason| AppError::Message(format!("无法恢复删除记录：{reason}")))?;
            index_changed = true;
            Value::Null
        } else {
            // 删除方删除：条目并入墓碑、modifiedKeys 逐键并入 clocks。
            let record = record_for(&records, &normalized).expect("记录存在");
            let mut new_value = record.value.clone();
            let extra: Vec<Value> = conflict
                .candidates
                .iter()
                .flat_map(|candidate| {
                    candidate
                        .value
                        .get("addedEntries")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                })
                .collect();
            let entries = union_entries_json(&new_value, &extra);
            let mut clocks: BTreeMap<String, BTreeMap<String, u64>> = new_value
                .get("clocks")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(key, clock)| {
                            serde_json::from_value::<BTreeMap<String, u64>>(clock.clone())
                                .ok()
                                .map(|clock| (key.clone(), clock))
                        })
                        .collect()
                })
                .unwrap_or_default();
            for candidate in &conflict.candidates {
                if let Some(modified) = candidate
                    .value
                    .get("modifiedKeys")
                    .and_then(Value::as_object)
                {
                    for (key, clock_value) in modified {
                        if let Ok(key_clock) =
                            serde_json::from_value::<BTreeMap<String, u64>>(clock_value.clone())
                        {
                            join_clock_json(&mut clocks, key, &key_clock);
                        }
                    }
                }
            }
            new_value["entries"] = Value::Array(entries);
            new_value["clocks"] = serde_json::to_value(clocks)?;
            let mut updated = records.clone();
            if let Some(existing) = updated
                .iter_mut()
                .find(|existing| existing.normalized == normalized)
            {
                existing.value = new_value.clone();
            }
            write_records(loc, &updated)?;
            new_value
        }
    } else if keep {
        // 修改方保留：删除被撤销（null 墓碑），本机内容不动。
        Value::Null
    } else {
        // 修改方删除：本机条目与 scoped base 生成删除记录，Skill 从索引移除。
        let Some(skill_position) = index
            .skills
            .iter()
            .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
        else {
            return Err(AppError::Message(format!(
                "资源库中没有 Skill {normalized}"
            )));
        };
        let display = index.skills[skill_position].name.clone();
        let local_entries = collect_skill_entries(&index, skill_position);
        let scoped_keys: Vec<String> = state
            .meta_base
            .keys()
            .filter(|key| key_scoped_to(key, &normalized))
            .cloned()
            .collect();
        let mut parked_meta = BTreeMap::new();
        for scoped_key in &scoped_keys {
            if let Some(item) = state.meta_base.remove(scoped_key) {
                parked_meta.insert(scoped_key.clone(), item);
            }
        }
        let tombstone = conflict
            .candidates
            .first()
            .map(|candidate| candidate.value.clone())
            .unwrap_or(Value::Null);
        let tombstone_entries: Vec<Value> = tombstone
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let local_json: Vec<Value> = local_entries
            .iter()
            .map(|entry| entry_json(&entry.variant, &entry.version, &entry.revision))
            .collect();
        let mut union = tombstone_entries.clone();
        for entry in &local_json {
            if !union.contains(entry) {
                union.push(entry.clone());
            }
        }
        union.sort_by(|a, b| a.to_string().cmp(&b.to_string()));
        let mut clocks: BTreeMap<String, BTreeMap<String, u64>> = tombstone
            .get("clocks")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(key, clock)| {
                        serde_json::from_value::<BTreeMap<String, u64>>(clock.clone())
                            .ok()
                            .map(|clock| (key.clone(), clock))
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (scoped_key, item) in &parked_meta {
            join_clock_json(&mut clocks, scoped_key, &normalized_clock(item));
        }
        let deleted_at = tombstone
            .get("deletedAt")
            .and_then(Value::as_str)
            .unwrap_or(&now)
            .to_string();
        let new_value = json!({
            "skill": display,
            "entries": union,
            "deletedAt": deleted_at,
            "clocks": clocks,
        });
        index.skills.remove(skill_position);
        index_changed = true;
        let mut updated = records.clone();
        updated.push(DeletionRecord {
            normalized: normalized.clone(),
            value: new_value.clone(),
            entries: local_entries,
            parked_meta,
            source: "local".to_string(),
            recorded_at: now.clone(),
            purged_at: None,
            local_skill: None,
        });
        write_records(loc, &updated)?;
        new_value
    };

    if index_changed {
        crate::library_revisions::sort_index(&mut index);
        crate::library_recommend::fill_missing_recommendations(&mut index);
        crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;
    }
    state.meta_base.insert(
        tkey,
        MetaItem {
            value: value.clone(),
            stamp: crate::library_sync_meta::MetaStamp {
                at: now,
                device: state.device_id.clone(),
            },
            clock,
        },
    );
    Ok(value)
}

/// 活跃的墓碑：供拉取与元数据过滤判断旧数据。
pub(crate) struct ActiveTombstone {
    pub(crate) normalized: String,
    pub(crate) revisions: BTreeSet<String>,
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
            let mut revisions: BTreeSet<String> = record
                .entries
                .iter()
                .map(|entry| entry.revision.clone())
                .collect();
            let clocks = parse_tombstone(&record.value)
                .map(|(_, value_revisions, clocks)| {
                    revisions.extend(value_revisions);
                    clocks
                })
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
                revisions,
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
