//! 新版同步的元数据条目：变体目标、分类锁定、验证结果与可分享 MCP。

use crate::{
    error::AppResult,
    legacy_migration::LegacyLocations,
    library::{LibraryCategory, LibraryIndex, LibraryRecommendation},
    library_sync::{
        sync_finding, LibrarySyncState, SameNameConflict, SyncMcpBlockedItem, SyncReport,
    },
    sync::{Crypto, S3Transport, SyncTransport},
    variant_verification::VerificationRecord,
};
use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const META_PREFIX: &str = "skills-manager-v2/meta/";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetaStamp {
    pub(crate) at: String,
    pub(crate) device: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetaItem {
    pub(crate) value: Value,
    pub(crate) stamp: MetaStamp,
    #[serde(default)]
    pub(crate) clock: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetaDocument {
    pub(crate) format_version: u32,
    pub(crate) device_id: String,
    pub(crate) updated_at: String,
    #[serde(default)]
    pub(crate) items: BTreeMap<String, MetaItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataConflict {
    pub kind: String,
    pub key: String,
    pub local_value: Value,
    pub remote_value: Value,
    pub remote_device: String,
    pub remote_stamp_at: String,
    pub detected_at: String,
    #[serde(default)]
    pub candidates: Vec<ConflictCandidate>,
    #[serde(default)]
    pub local_clock: BTreeMap<String, u64>,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub resolutions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictCandidate {
    pub device: String,
    pub value: Value,
    pub stamp_at: String,
    #[serde(default)]
    pub clock: BTreeMap<String, u64>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataReportItem {
    pub kind: String,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareableMcpServer {
    name: String,
    transport: String,
    command: Option<String>,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    url: Option<String>,
    headers: BTreeMap<String, String>,
    secrets: Vec<String>,
    local_paths: Vec<String>,
}

impl ShareableMcpServer {
    fn from_stored(server: &crate::mcp_library::StoredServer) -> Self {
        Self {
            name: server.name.clone(),
            transport: server.transport.clone(),
            command: server.command.clone(),
            args: server.args.clone(),
            env: server.env.clone(),
            url: server.url.clone(),
            headers: server.headers.clone(),
            secrets: server.secrets.clone(),
            local_paths: server.local_paths.clone(),
        }
    }

    fn value(&self) -> Value {
        serde_json::to_value(self).expect("可分享 MCP 表示可序列化")
    }
}

pub(crate) fn metadata_kind(key: &str) -> Option<&'static str> {
    if key.starts_with("tombstone/skill/") {
        Some("skillTombstone")
    } else if key.starts_with("tombstone/variant/") {
        Some("variantTombstone")
    } else if key.starts_with("tombstone/version/") {
        Some("versionTombstone")
    } else if key.starts_with("samename/") {
        Some("sameNameDecision")
    } else if key.starts_with("variant/") && key.ends_with("/targets") {
        Some("variantTargets")
    } else if key.starts_with("variant/") && key.ends_with("/recommended") {
        Some("recommended")
    } else if key.starts_with("skill/") && key.ends_with("/categories") {
        Some("skillCategories")
    } else if key.starts_with("categoryRename/") {
        Some("categoryRename")
    } else if key.starts_with("category/") {
        Some("category")
    } else if key.starts_with("verification/") {
        Some("verification")
    } else if key.starts_with("mcp/") {
        Some("mcpServer")
    } else {
        None
    }
}

pub(crate) fn encode_key_part(part: &str) -> String {
    part.replace('%', "%25").replace('/', "%2F")
}

pub(crate) fn decode_key_part(part: &str) -> Option<String> {
    let bytes = part.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return None;
        }
        let decoded = match &bytes[index + 1..index + 3] {
            b"25" => "%",
            b"2F" => "/",
            _ => return None,
        };
        out.push_str(&part[copied..index]);
        out.push_str(decoded);
        index += 3;
        copied = index;
    }
    out.push_str(&part[copied..]);
    Some(out)
}

fn normalized_key_part(key: &str) -> Option<String> {
    let rest = key
        .strip_prefix("variant/")
        .or_else(|| key.strip_prefix("skill/"))?;
    let part = rest.split('/').next().filter(|part| !part.is_empty())?;
    decode_key_part(part)
}

fn conflicted_remote_item(key: &str, device: &str, conflicts: &[SameNameConflict]) -> bool {
    let Some(normalized) = normalized_key_part(key) else {
        return false;
    };
    conflicts.iter().any(|conflict| {
        conflict.device_id == device && crate::util::normalize_title(&conflict.skill) == normalized
    })
}

/// 缺少 clock 的旧条目按 `{stamp.device: 1}` 读取。
pub(crate) fn normalized_clock(item: &MetaItem) -> BTreeMap<String, u64> {
    if item.clock.is_empty() {
        BTreeMap::from([(item.stamp.device.clone(), 1)])
    } else {
        item.clock.clone()
    }
}

/// a 支配 b：对所有设备 a[d] >= b[d] 且 a != b。
fn clock_dominates(a: &BTreeMap<String, u64>, b: &BTreeMap<String, u64>) -> bool {
    a != b
        && b.iter()
            .all(|(device, component)| a.get(device).copied().unwrap_or(0) >= *component)
}

pub(crate) fn clock_join<'a>(
    items: impl Iterator<Item = &'a BTreeMap<String, u64>>,
) -> BTreeMap<String, u64> {
    let mut joined = BTreeMap::new();
    for clock in items {
        for (device, component) in clock {
            let entry = joined.entry(device.clone()).or_insert(0u64);
            *entry = (*entry).max(*component);
        }
    }
    joined
}

pub(crate) fn read_remote_documents(
    transport: &S3Transport,
    device_id: &str,
    crypto: Option<&Crypto>,
) -> AppResult<Vec<MetaDocument>> {
    let encrypted = crypto.is_some();
    let mut documents = Vec::new();
    for key in transport.list(META_PREFIX)? {
        if encrypted != key.ends_with(".bin") {
            continue;
        }
        if !encrypted && !key.ends_with(".json") {
            continue;
        }
        let suffix = if encrypted { ".bin" } else { ".json" };
        let Some(remote_device) = key
            .strip_prefix(META_PREFIX)
            .and_then(|name| name.strip_suffix(suffix))
        else {
            continue;
        };
        if remote_device == device_id {
            continue;
        }
        let Some(bytes) = transport.get(&key)? else {
            continue;
        };
        let bytes = match crypto {
            Some(crypto) => match crypto.decrypt(&bytes, &format!("meta:{remote_device}")) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            },
            None => bytes,
        };
        let Ok(document) = serde_json::from_slice::<MetaDocument>(&bytes) else {
            continue;
        };
        if document.format_version == 1 {
            documents.push(document);
        }
    }
    Ok(documents)
}

/// clock a 覆盖 b（相等或支配）：对所有设备 a[d] >= b[d]。
pub(crate) fn clock_covers(a: &BTreeMap<String, u64>, b: &BTreeMap<String, u64>) -> bool {
    b.iter()
        .all(|(device, component)| a.get(device).copied().unwrap_or(0) >= *component)
}

/// 墓碑生效期间静默忽略旧元数据：未确认墓碑且 clock 被记录支配，或本机已无该 Skill。
enum TombstoneVerdict {
    Keep,
    IgnoreSilent,
    IgnoreModified,
}

fn tombstone_verdict(
    key: &str,
    item: &MetaItem,
    document: &MetaDocument,
    active: &[crate::library_deletions::ActiveTombstone],
    scratch: Option<&crate::library_deletions::TombstoneScratch>,
) -> TombstoneVerdict {
    for tombstone in active {
        if !crate::library_deletions::key_scoped_to(key, &tombstone.normalized) {
            continue;
        }
        let tkey = crate::library_deletions::tombstone_key(&tombstone.normalized);
        let acknowledged = document.items.get(&tkey).is_some_and(|doc_item| {
            clock_covers(&normalized_clock(doc_item), &tombstone.base_clock)
        });
        let dominated = tombstone
            .clocks
            .get(key)
            .is_some_and(|recorded| clock_covers(recorded, &normalized_clock(item)));
        let lineage = scratch
            .is_some_and(|scratch| scratch.lineage(&tombstone.normalized, &document.device_id));
        // 未确认 + 同源 + 未被支配：删改冲突的修改侧，记入 modifiedKeys 并忽略。
        if !acknowledged && lineage && !dominated {
            return TombstoneVerdict::IgnoreModified;
        }
        if !acknowledged && dominated {
            return TombstoneVerdict::IgnoreSilent;
        }
        if !tombstone.skill_exists {
            return TombstoneVerdict::IgnoreSilent;
        }
    }
    TombstoneVerdict::Keep
}

fn merge_remote_items(
    documents: &[MetaDocument],
    conflicts: &[SameNameConflict],
    active: &[crate::library_deletions::ActiveTombstone],
    mut scratch: Option<&mut crate::library_deletions::TombstoneScratch>,
    decisions: &[crate::library_samename::Decision],
    decision_base: &BTreeMap<String, MetaItem>,
    decision_scratch: Option<&crate::library_samename::DecisionScratch>,
) -> BTreeMap<String, Vec<MetaItem>> {
    let mut merged = BTreeMap::<String, Vec<MetaItem>>::new();
    for document in documents {
        for (key, item) in &document.items {
            if metadata_kind(key).is_none()
                || conflicted_remote_item(key, &document.device_id, conflicts)
            {
                continue;
            }
            // 确认前忽略（DESIGN §4）：设备还没确认决定且其同名条目与决定有交集时，
            // 忽略该 Skill 的 skill/variant 条目，防止拥有方改名前的旧键造成假冲突。
            if let Some(scratch) = decision_scratch {
                let ignored = decisions.iter().any(|decision| {
                    if !crate::library_deletions::key_scoped_to(key, &decision.normalized) {
                        return false;
                    }
                    let base_clock = decision_base
                        .get(&decision.key)
                        .map(normalized_clock)
                        .unwrap_or_default();
                    // 未确认：没有该决定 key，或其 clock 被本机 base 支配（相等算已确认）。
                    let acknowledged = document.items.get(&decision.key).is_some_and(|doc_item| {
                        let doc_clock = normalized_clock(doc_item);
                        !(clock_covers(&base_clock, &doc_clock) && base_clock != doc_clock)
                    });
                    if acknowledged {
                        return false;
                    }
                    scratch
                        .intersecting_decisions(&decision.normalized, &document.device_id)
                        .is_some_and(|keys| keys.contains(&decision.key))
                });
                if ignored {
                    continue;
                }
            }
            match tombstone_verdict(key, item, document, active, scratch.as_deref()) {
                TombstoneVerdict::Keep => {}
                TombstoneVerdict::IgnoreSilent => continue,
                TombstoneVerdict::IgnoreModified => {
                    if let Some(scratch) = scratch.as_deref_mut() {
                        for tombstone in active {
                            if crate::library_deletions::key_scoped_to(key, &tombstone.normalized) {
                                scratch.note_modified(
                                    &tombstone.normalized,
                                    &document.device_id,
                                    key,
                                    &normalized_clock(item),
                                    &document.updated_at,
                                );
                            }
                        }
                    }
                    continue;
                }
            }
            merged.entry(key.clone()).or_default().push(item.clone());
        }
    }
    merged
}

fn sorted_unique_strings(value: &Value) -> Option<Vec<String>> {
    let array = value.as_array()?;
    let mut out = Vec::new();
    for item in array {
        out.push(item.as_str()?.to_string());
    }
    out.sort();
    out.dedup();
    Some(out)
}

fn skill_categories_value(skill: &crate::library::LibrarySkill) -> Value {
    if skill.categories.is_empty() {
        return Value::Null;
    }
    let locked = crate::library_categories::categories_locked(&skill.categories);
    let mut names: Vec<String> = skill
        .categories
        .iter()
        .map(|category| category.name.clone())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
    json!({"categories": names, "locked": locked})
}

fn path_like_text(value: &str) -> bool {
    value.contains("/Users/")
        || value.contains("/home/")
        || value.contains(":\\")
        || value.split_whitespace().any(|part| {
            crate::mcp_library::looks_like_local_path(part)
                || part.contains("/Users/")
                || part.contains("/home/")
                || part.contains(":\\")
        })
}

fn sanitize_verification(mut record: VerificationRecord) -> VerificationRecord {
    if record.note.as_deref().is_some_and(path_like_text) {
        record.note = None;
    }
    if record.load.reason.as_deref().is_some_and(path_like_text) {
        record.load.reason = None;
    }
    record
}

fn preset_target(target: &str) -> bool {
    crate::harness::PRESET_TYPES
        .iter()
        .any(|preset| preset.as_str() == target)
}

fn category_key(name: &str) -> String {
    format!("category/{}", name.trim().to_lowercase())
}

fn category_referenced(index: &LibraryIndex, normalized: &str) -> bool {
    index
        .categories
        .iter()
        .any(|name| crate::util::normalize_title(name) == normalized)
        || index.skills.iter().any(|skill| {
            skill
                .categories
                .iter()
                .any(|category| crate::util::normalize_title(&category.name) == normalized)
        })
}

fn collect_category_items(
    index: &LibraryIndex,
    baseline: &BTreeMap<String, MetaItem>,
    items: &mut BTreeMap<String, Value>,
) -> BTreeSet<String> {
    let effective = crate::library_categories::effective_categories(index);
    let mut effective_keys = BTreeSet::new();
    for name in &effective {
        let key = category_key(name);
        effective_keys.insert(key.clone());
        items.insert(key, Value::String(name.clone()));
    }

    let mut implicit_presets = BTreeSet::new();
    for preset in crate::library_categories::PRESET_CATEGORIES {
        let normalized = crate::util::normalize_title(preset);
        let key = category_key(preset);
        if index.category_presets_applied {
            if !effective_keys.contains(&key) {
                items.insert(key, Value::Null);
            }
        } else if !category_referenced(index, &normalized) {
            implicit_presets.insert(key);
        }
    }
    for key in baseline.keys().filter(|key| key.starts_with("category/")) {
        if !effective_keys.contains(key) {
            items.insert(key.clone(), Value::Null);
        }
    }
    implicit_presets
}

pub(crate) fn collect_local_items_public(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    baseline: &BTreeMap<String, MetaItem>,
) -> AppResult<(BTreeMap<String, Value>, BTreeSet<String>)> {
    collect_local_items(loc, index, baseline)
}

fn collect_local_items(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    baseline: &BTreeMap<String, MetaItem>,
) -> AppResult<(BTreeMap<String, Value>, BTreeSet<String>)> {
    let mut items = BTreeMap::new();
    for skill in &index.skills {
        let normalized_skill = crate::util::normalize_title(&skill.name);
        items.insert(
            format!("skill/{}/categories", encode_key_part(&normalized_skill)),
            skill_categories_value(skill),
        );
        for variant in &skill.variants {
            let mut targets = variant.targets.clone();
            targets.sort();
            targets.dedup();
            items.insert(
                format!(
                    "variant/{}/{}/targets",
                    encode_key_part(&normalized_skill),
                    encode_key_part(&variant.name)
                ),
                Value::Array(targets.into_iter().map(Value::String).collect()),
            );
            if let Some(recommended) = &variant.recommended {
                items.insert(
                    format!(
                        "variant/{}/{}/recommended",
                        encode_key_part(&normalized_skill),
                        encode_key_part(&variant.name)
                    ),
                    serde_json::to_value(recommended)?,
                );
            }
        }
    }

    for record in crate::variant_verification::all_verification_records(loc)? {
        if !preset_target(&record.target) || !matches!(record.status.as_str(), "passed" | "failed")
        {
            continue;
        }
        let record = sanitize_verification(record);
        let key = format!("verification/{}/{}", record.revision, record.target);
        items.insert(key, serde_json::to_value(record)?);
    }

    for server in crate::mcp_library::list_stored_servers(&loc.data_dir)? {
        let shareable = ShareableMcpServer::from_stored(&server);
        items.insert(
            format!("mcp/{}", server.name.to_lowercase()),
            shareable.value(),
        );
    }
    for (normalized, final_name) in &index.category_renames {
        items.insert(
            format!("categoryRename/{}", encode_key_part(normalized)),
            Value::String(final_name.clone()),
        );
    }
    let implicit_presets = collect_category_items(index, baseline, &mut items);
    Ok((items, implicit_presets))
}

fn split_variant_key(key: &str, suffix: &str) -> Option<(String, String)> {
    let body = key.strip_prefix("variant/")?.strip_suffix(suffix)?;
    let (skill, variant) = body.split_once('/')?;
    if skill.is_empty() || variant.is_empty() || variant.contains('/') {
        return None;
    }
    Some((decode_key_part(skill)?, decode_key_part(variant)?))
}

fn split_skill_key(key: &str) -> Option<String> {
    let body = key.strip_prefix("skill/")?.strip_suffix("/categories")?;
    if body.is_empty() || body.contains('/') {
        return None;
    }
    decode_key_part(body)
}

fn split_verification_key(key: &str) -> Option<(&str, &str)> {
    let body = key.strip_prefix("verification/")?;
    let (revision, target) = body.split_once('/')?;
    (!revision.is_empty() && !target.is_empty() && !target.contains('/'))
        .then_some((revision, target))
}

fn skill_position(index: &LibraryIndex, normalized: &str) -> Option<usize> {
    index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
}

fn apply_variant_targets(
    index: &mut LibraryIndex,
    key: &str,
    value: &Value,
) -> Result<bool, String> {
    let Some((normalized_skill, variant_name)) = split_variant_key(key, "/targets") else {
        return Err("malformed".to_string());
    };
    let Some(targets) = sorted_unique_strings(value) else {
        return Err("malformed".to_string());
    };
    let Some(skill_position) = skill_position(index, &normalized_skill) else {
        return Err("missingSkill".to_string());
    };
    let skill = &mut index.skills[skill_position];
    let Some(variant) = skill
        .variants
        .iter_mut()
        .find(|variant| variant.name == variant_name)
    else {
        return Err("missingVariant".to_string());
    };
    if variant.targets == targets {
        return Ok(false);
    }
    variant.targets = targets;
    Ok(true)
}

fn apply_recommended(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    key: &str,
    value: &Value,
) -> Result<bool, String> {
    let Some((normalized_skill, variant_name)) = split_variant_key(key, "/recommended") else {
        return Err("malformed".to_string());
    };
    let recommended: LibraryRecommendation =
        serde_json::from_value(value.clone()).map_err(|_| "malformed".to_string())?;
    let Some(skill_position) = skill_position(index, &normalized_skill) else {
        return Err("missingSkill".to_string());
    };
    let skill = &mut index.skills[skill_position];
    let Some(variant) = skill
        .variants
        .iter_mut()
        .find(|variant| variant.name == variant_name)
    else {
        return Err("missingVariant".to_string());
    };
    let Some(containing_version) = variant
        .versions
        .iter()
        .find(|version| {
            version
                .revisions
                .iter()
                .any(|revision| revision.revision == recommended.revision)
        })
        .map(|version| version.version.clone())
    else {
        return Err("missingRevision".to_string());
    };
    if containing_version != recommended.version {
        return Err("malformed".to_string());
    }
    if crate::library_revisions::revision_integrity(loc, &recommended.revision)
        != crate::library_revisions::RevisionIntegrity::Ok
    {
        return Err("missingRevision".to_string());
    }
    if variant.recommended.as_ref().is_some_and(|current| {
        current.version == recommended.version
            && current.revision == recommended.revision
            && current.mode == recommended.mode
            && current.set_at == recommended.set_at
    }) {
        return Ok(false);
    }
    variant.recommended = Some(recommended);
    Ok(true)
}

fn apply_skill_categories(
    index: &mut LibraryIndex,
    key: &str,
    value: &Value,
) -> Result<bool, String> {
    let Some(normalized_skill) = split_skill_key(key) else {
        return Err("malformed".to_string());
    };
    let Some(skill_position) = skill_position(index, &normalized_skill) else {
        return Err("missingSkill".to_string());
    };
    let next = if value.is_null() {
        Vec::new()
    } else {
        let mut categories = value
            .get("categories")
            .and_then(sorted_unique_strings)
            .ok_or_else(|| "malformed".to_string())?;
        categories.sort_by_key(|name| name.to_lowercase());
        categories.dedup_by(|a, b| a.to_lowercase() == b.to_lowercase());
        let locked = value
            .get("locked")
            .and_then(Value::as_bool)
            .ok_or_else(|| "malformed".to_string())?;
        categories
            .into_iter()
            .map(|name| LibraryCategory { name, locked })
            .collect()
    };
    let skill = &mut index.skills[skill_position];
    if skill.categories == next {
        return Ok(false);
    }
    skill.categories = next;
    Ok(true)
}

fn apply_category_rename(loc: &LegacyLocations, key: &str, value: &Value) -> Result<bool, String> {
    let Some(encoded) = key.strip_prefix("categoryRename/") else {
        return Err("malformed".to_string());
    };
    if encoded.is_empty() {
        return Err("malformed".to_string());
    }
    let Some(normalized) = decode_key_part(encoded) else {
        return Err("malformed".to_string());
    };
    let Some(display) = value.as_str() else {
        return Err("malformed".to_string());
    };
    if display.trim() != display
        || display.is_empty()
        || display.chars().count() > 64
        || display.chars().any(|ch| ch.is_control())
    {
        return Err("malformed".to_string());
    }
    crate::harness_category_links::rename_linked_category(loc, &normalized, display)
        .map_err(|_| "writeFailed".to_string())?;
    Ok(false)
}

fn apply_category(index: &mut LibraryIndex, key: &str, value: &Value) -> Result<bool, String> {
    let Some(normalized) = key.strip_prefix("category/") else {
        return Err("malformed".to_string());
    };
    if normalized.is_empty() {
        return Err("malformed".to_string());
    }
    let display = if value.is_null() {
        None
    } else {
        let Some(display) = value.as_str() else {
            return Err("malformed".to_string());
        };
        if display.trim() != display
            || display.is_empty()
            || display.chars().count() > 64
            || display.chars().any(|ch| ch.is_control())
            || category_key(display) != key
        {
            return Err("malformed".to_string());
        }
        Some(display.to_string())
    };

    let mut changed = false;
    if !index.category_presets_applied {
        index.categories = crate::library_categories::effective_categories(index);
        index.category_presets_applied = true;
        changed = true;
    }
    if let Some(display) = display {
        if !index
            .categories
            .iter()
            .any(|name| crate::util::normalize_title(name) == normalized)
        {
            index.categories.push(display);
            index.categories.sort();
            changed = true;
        }
    } else {
        let before = index.categories.len();
        index
            .categories
            .retain(|name| crate::util::normalize_title(name) != normalized);
        changed |= index.categories.len() != before;
    }
    Ok(changed)
}

fn apply_verification(loc: &LegacyLocations, key: &str, value: &Value) -> Result<bool, String> {
    let Some((revision, target)) = split_verification_key(key) else {
        return Err("malformed".to_string());
    };
    let record: VerificationRecord =
        serde_json::from_value(value.clone()).map_err(|_| "malformed".to_string())?;
    if record.revision != revision
        || record.target != target
        || !preset_target(&record.target)
        || !matches!(record.status.as_str(), "passed" | "failed")
    {
        return Err("malformed".to_string());
    }
    let record = sanitize_verification(record);
    crate::variant_verification::record_verification(loc, &record)
        .map_err(|_| "writeFailed".to_string())?;
    Ok(false)
}

fn apply_mcp_server(loc: &LegacyLocations, key: &str, value: &Value) -> Result<bool, String> {
    if value.is_null() {
        // 删除记录：删除本机服务文件；不碰 Harness 配置与本机填写值。
        let Some(name) = key.strip_prefix("mcp/") else {
            return Err("malformed".to_string());
        };
        let stored = crate::mcp_library::list_stored_servers(&loc.data_dir)
            .map_err(|_| "readFailed".to_string())?;
        if let Some(existing) = stored
            .iter()
            .find(|server| server.name.to_lowercase() == name)
        {
            crate::library_trash::record_mcp_trash_in(&loc.data_dir, existing, "sync")
                .map_err(|_| "writeFailed".to_string())?;
            let file = loc.data_dir.join("library/mcp/servers").join(format!(
                "{}.json",
                crate::mcp_library::encode_filename(&existing.name)
            ));
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err("writeFailed".to_string()),
            }
            crate::library_history::capture(&loc.data_dir);
        }
        return Ok(false);
    }
    let shareable: ShareableMcpServer =
        serde_json::from_value(value.clone()).map_err(|_| "malformed".to_string())?;
    if shareable.name.trim().is_empty() || key != format!("mcp/{}", shareable.name.to_lowercase()) {
        return Err("malformed".to_string());
    }
    let stored = crate::mcp_library::list_stored_servers(&loc.data_dir)
        .map_err(|_| "readFailed".to_string())?;
    if let Some(existing) = stored
        .iter()
        .find(|server| server.name.eq_ignore_ascii_case(&shareable.name))
    {
        if ShareableMcpServer::from_stored(existing) == shareable {
            return Ok(false);
        }
    }
    let record = crate::mcp_library::StoredServer {
        format_version: 1,
        name: shareable.name.clone(),
        transport: shareable.transport,
        command: shareable.command,
        args: shareable.args,
        env: shareable.env,
        url: shareable.url,
        headers: shareable.headers,
        secrets: shareable.secrets,
        local_paths: shareable.local_paths,
        origin: "sync".to_string(),
        added_at: chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    let path = loc.data_dir.join("library/mcp/servers").join(format!(
        "{}.json",
        crate::mcp_library::encode_filename(&shareable.name)
    ));
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&record).map_err(|_| "malformed".to_string())?
    );
    crate::mcp_library::atomic_write_str(&path, &text).map_err(|_| "writeFailed".to_string())?;
    crate::library_trash::clear_mcp_trash_in(&loc.data_dir, &shareable.name);
    crate::library_history::capture(&loc.data_dir);
    Ok(false)
}

pub(crate) fn apply_remote_item(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    key: &str,
    value: &Value,
) -> Result<bool, String> {
    match metadata_kind(key) {
        Some("variantTargets") => apply_variant_targets(index, key, value),
        Some("recommended") => apply_recommended(loc, index, key, value),
        Some("skillCategories") => apply_skill_categories(index, key, value),
        Some("category") => apply_category(index, key, value),
        Some("categoryRename") => apply_category_rename(loc, key, value),
        Some("verification") => apply_verification(loc, key, value),
        Some("mcpServer") => apply_mcp_server(loc, key, value),
        _ => Err("unsupported".to_string()),
    }
}

pub(crate) fn non_user_local_value(key: &str, value: &Value, has_baseline: bool) -> bool {
    if metadata_kind(key) == Some("variantTargets") && value.as_array().is_some_and(Vec::is_empty) {
        return true;
    }
    if metadata_kind(key) == Some("recommended")
        && value.get("mode").and_then(Value::as_str) == Some("auto")
    {
        return true;
    }
    value.is_null() && !has_baseline && metadata_kind(key) != Some("category")
}

/// 本机存储服务的可分享值（与 collect_local_items 一致），供 --mcp 决定计算内容哈希。
pub(crate) fn shareable_mcp_value(server: &crate::mcp_library::StoredServer) -> Value {
    ShareableMcpServer::from_stored(server).value()
}

/// 纯判定（不写 report）：value 为 mcpServer 形式时按上传规则是否会被拦下。供历史发布复用。
pub(crate) fn mcp_value_blocked(
    name: &str,
    value: &Value,
    mcp_decisions: &BTreeMap<String, crate::library_sync::McpDecision>,
) -> bool {
    let (hard, soft) = crate::library_sync_scan::scan_mcp_server_split(value);
    if hard.is_empty() && soft.is_empty() {
        return false;
    }
    if hard.is_empty() && !soft.is_empty() {
        let hash =
            crate::sync::sha256_hex(serde_json::to_string(value).unwrap_or_default().as_bytes());
        if mcp_decisions
            .get(name)
            .is_some_and(|decision| decision.value_hash == hash)
        {
            return false;
        }
    }
    true
}

fn scan_outgoing_mcp(
    key: &str,
    value: &Value,
    report: &mut SyncReport,
    mcp_decisions: &BTreeMap<String, crate::library_sync::McpDecision>,
) -> bool {
    if metadata_kind(key) != Some("mcpServer") {
        return false;
    }
    let (hard, soft) = crate::library_sync_scan::scan_mcp_server_split(value);
    if hard.is_empty() && soft.is_empty() {
        return false;
    }
    // 已确认非敏感（绑定配置内容哈希）且没有硬规则命中 → 放行。
    if hard.is_empty() && !soft.is_empty() {
        let name = key.strip_prefix("mcp/").unwrap_or(key).to_string();
        let hash =
            crate::sync::sha256_hex(serde_json::to_string(value).unwrap_or_default().as_bytes());
        if mcp_decisions
            .get(&name)
            .is_some_and(|decision| decision.value_hash == hash)
        {
            return false;
        }
    }
    let server = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_else(|| key.strip_prefix("mcp/").unwrap_or(key))
        .to_string();
    let findings: Vec<_> = hard.iter().chain(soft.iter()).map(sync_finding).collect();
    report
        .mcp_blocked
        .push(SyncMcpBlockedItem { server, findings });
    true
}

fn report_item(kind: &str, key: &str, reason: Option<String>) -> MetadataReportItem {
    MetadataReportItem {
        kind: kind.to_string(),
        key: key.to_string(),
        reason,
    }
}

/// 三方合并并写入本设备的 meta 文档。调用方必须把设备清单放在这之后写入。
/// 一组键的三方合并（DESIGN §1）：publish 与 next_base 由调用方贯穿结构类与其余两个阶段。
fn merge_keys(
    loc: &LegacyLocations,
    index: &mut LibraryIndex,
    keys: BTreeSet<String>,
    local: &BTreeMap<String, Value>,
    implicit_presets: &BTreeSet<String>,
    remote: &BTreeMap<String, Vec<MetaItem>>,
    meta_base: &BTreeMap<String, MetaItem>,
    next_base: &mut BTreeMap<String, MetaItem>,
    device_id: &str,
    now: &str,
    publish: &mut BTreeMap<String, MetaItem>,
    report: &mut SyncReport,
    mcp_decisions: &BTreeMap<String, crate::library_sync::McpDecision>,
) -> AppResult<bool> {
    let mut index_changed = false;
    for key in keys {
        let Some(kind) = metadata_kind(&key) else {
            continue;
        };
        let baseline = meta_base.get(&key);
        let remote_items = remote.get(&key);
        // mcpServer：本机文件不存在且有 base → 本机值视为 null（删除记录）。
        let deleted = Value::Null;
        let local_value = match local.get(&key) {
            Some(value) => Some(value),
            None if matches!(
                kind,
                "mcpServer" | "skillTombstone" | "variantTombstone" | "versionTombstone"
            ) && baseline.is_some() =>
            {
                Some(&deleted)
            }
            None => None,
        };
        let implicit_nonuser = implicit_presets.contains(&key);
        let local_changed = match (baseline, local_value) {
            (Some(base), Some(value)) => {
                value != &base.value
                    && !implicit_nonuser
                    && !non_user_local_value(&key, value, true)
            }
            (Some(_), None) => false,
            (None, Some(value)) => !implicit_nonuser && !non_user_local_value(&key, value, false),
            (None, None) => false,
        };

        // 第 1 步：本机条目 Li。本机值相对 base 是用户改动 → clock = base.clock 本机分量 +1；
        // 否则 Li = base（可能没有）。
        let li = if local_changed {
            let mut clock = baseline.map(normalized_clock).unwrap_or_default();
            *clock.entry(device_id.to_string()).or_insert(0) += 1;
            Some(MetaItem {
                value: local_value.cloned().unwrap_or(Value::Null),
                stamp: MetaStamp {
                    at: now.to_string(),
                    device: device_id.to_string(),
                },
                clock,
            })
        } else {
            baseline.cloned().map(|mut item| {
                item.clock = normalized_clock(&item);
                item
            })
        };

        // 第 5 步：MCP 上传前扫描命中 → Li 不发布，发布 base（同 #27）。
        let scan_blocked = li.as_ref().is_some_and(|item| {
            local_changed && scan_outgoing_mcp(&key, &item.value, report, mcp_decisions)
        });

        // 第 2 步：候选 = Li ∪ 其他设备同 key 条目；去掉被支配的，clock 与值都相同的去重。
        let mut candidates: Vec<(MetaItem, bool)> = Vec::new();
        if let Some(item) = &li {
            candidates.push((item.clone(), true));
        }
        if let Some(items) = remote_items {
            for item in items {
                let mut item = item.clone();
                item.clock = normalized_clock(&item);
                candidates.push((item, false));
            }
        }
        let mut remaining: Vec<(MetaItem, bool)> = Vec::new();
        'outer: for (position, (item, is_local)) in candidates.iter().enumerate() {
            let dominated = candidates
                .iter()
                .enumerate()
                .any(|(other_position, (other, _))| {
                    other_position != position && clock_dominates(&other.clock, &item.clock)
                });
            if dominated {
                continue;
            }
            for (kept, _) in &remaining {
                if kept.clock == item.clock && kept.value == item.value {
                    continue 'outer;
                }
            }
            remaining.push((item.clone(), *is_local));
        }

        let li_in_remaining = remaining.iter().any(|(_, is_local)| *is_local);
        let remote_remaining: Vec<&MetaItem> = remaining
            .iter()
            .filter(|(_, is_local)| !*is_local)
            .map(|(item, _)| item)
            .collect();

        if remote_remaining.is_empty() {
            // 没有并发远端条目：只剩 Li（或什么都没有），照常发布。
            if scan_blocked {
                if let Some(base) = baseline {
                    let mut base = base.clone();
                    base.clock = normalized_clock(&base);
                    publish.insert(key.clone(), base);
                }
                continue;
            }
            if local_changed {
                if let Some(item) = &li {
                    publish.insert(key.clone(), item.clone());
                    next_base.insert(key.clone(), item.clone());
                }
            } else if let Some(base) = baseline {
                let value = local_value.cloned().unwrap_or_else(|| base.value.clone());
                scan_outgoing_mcp(&key, &value, report, mcp_decisions);
                publish.insert(
                    key.clone(),
                    MetaItem {
                        value,
                        stamp: base.stamp.clone(),
                        clock: normalized_clock(base),
                    },
                );
            }
            continue;
        }

        let mut distinct_values = Vec::<&Value>::new();
        for (item, _) in &remaining {
            if !distinct_values.contains(&&item.value) {
                distinct_values.push(&item.value);
            }
        }

        if distinct_values.len() == 1 {
            // 第 3 步：收敛。base = 最大 stamp + 逐分量最大 clock。
            let max_stamp = remaining
                .iter()
                .map(|(item, _)| item.stamp.clone())
                .max_by(|a, b| (&a.at, &a.device).cmp(&(&b.at, &b.device)))
                .expect("剩余候选非空");
            let merged_clock = clock_join(remaining.iter().map(|(item, _)| &item.clock));
            let converged = MetaItem {
                value: remaining[0].0.value.clone(),
                stamp: max_stamp,
                clock: merged_clock,
            };
            if li_in_remaining {
                // 本机已是收敛值：不应用远端，直接收敛 base 并发布。
                if scan_blocked {
                    if let Some(base) = baseline {
                        let mut base = base.clone();
                        base.clock = normalized_clock(&base);
                        publish.insert(key.clone(), base);
                    }
                    continue;
                }
                publish.insert(key.clone(), converged.clone());
                next_base.insert(key.clone(), converged);
            } else {
                // Li 不在剩余中（被支配）或没有 Li → 应用远端值（受 #27 守卫约束）。
                // 墓碑应用可能产生删改冲突：不应用、base 不变，但记录冲突而不是暂缓。
                let mut tombstone_conflict: Option<Value> = None;
                let applied = if kind == "sameNameDecision" {
                    crate::library_samename::apply_decision(index, next_base, &converged.value)
                } else if kind == "skillTombstone" {
                    match crate::library_deletions::apply_tombstone(
                        loc,
                        index,
                        meta_base,
                        next_base,
                        &key,
                        &converged.value,
                    ) {
                        Ok(crate::library_deletions::TombstoneApply::Applied(changed)) => {
                            Ok(changed)
                        }
                        Ok(crate::library_deletions::TombstoneApply::Conflict(side_value)) => {
                            tombstone_conflict = Some(side_value);
                            Err("conflict".to_string())
                        }
                        Err(reason) => Err(reason),
                    }
                } else if matches!(kind, "variantTombstone" | "versionTombstone") {
                    crate::library_trash::apply_partial_tombstone(
                        loc,
                        index,
                        next_base,
                        &key,
                        &converged.value,
                    )
                } else {
                    apply_remote_item(loc, index, &key, &converged.value)
                };
                if let Some(side_value) = tombstone_conflict {
                    report.metadata_conflicts.push(MetadataConflict {
                        kind: kind.to_string(),
                        key: key.clone(),
                        local_value: side_value,
                        remote_value: converged.value.clone(),
                        remote_device: converged.stamp.device.clone(),
                        remote_stamp_at: converged.stamp.at.clone(),
                        detected_at: now.to_string(),
                        candidates: remote_remaining
                            .iter()
                            .map(|item| ConflictCandidate {
                                device: item.stamp.device.clone(),
                                value: item.value.clone(),
                                stamp_at: item.stamp.at.clone(),
                                clock: item.clock.clone(),
                            })
                            .collect(),
                        local_clock: BTreeMap::new(),
                        id: key.clone(),
                        category: "deleteModify".to_string(),
                        resolutions: vec!["keep".to_string(), "delete".to_string()],
                    });
                }
                match applied {
                    Ok(changed) => {
                        index_changed |= changed;
                        report.metadata_applied.push(report_item(kind, &key, None));
                        publish.insert(key.clone(), converged.clone());
                        next_base.insert(key.clone(), converged);
                    }
                    Err(reason) => {
                        if reason != "conflict" {
                            report
                                .metadata_deferred
                                .push(report_item(kind, &key, Some(reason)));
                        }
                        if let Some(base) = baseline {
                            let mut base = base.clone();
                            base.clock = normalized_clock(&base);
                            publish.insert(key.clone(), base);
                        }
                    }
                }
            }
            continue;
        }

        // 第 4 步：两个以上不同的值 → 冲突。不应用远端，本机值不变；发布 Li，base = Li。
        if scan_blocked {
            if let Some(base) = baseline {
                let mut base = base.clone();
                base.clock = normalized_clock(&base);
                publish.insert(key.clone(), base);
            }
        } else if let Some(item) = &li {
            publish.insert(key.clone(), item.clone());
            next_base.insert(key.clone(), item.clone());
        }
        let remote_max = remote_remaining
            .iter()
            .max_by(|a, b| (&a.stamp.at, &a.stamp.device).cmp(&(&b.stamp.at, &b.stamp.device)))
            .expect("远端候选非空");
        let local_conflict_value = local_value
            .cloned()
            .or_else(|| baseline.map(|base| base.value.clone()))
            .unwrap_or(Value::Null);
        let local_null = local_conflict_value.is_null();
        let remote_null = remote_remaining.iter().all(|item| item.value.is_null());
        let delete_modify = local_null != remote_null;
        report.metadata_conflicts.push(MetadataConflict {
            kind: kind.to_string(),
            key: key.clone(),
            local_value: local_conflict_value,
            remote_value: remote_max.value.clone(),
            remote_device: remote_max.stamp.device.clone(),
            remote_stamp_at: remote_max.stamp.at.clone(),
            detected_at: now.to_string(),
            candidates: remote_remaining
                .iter()
                .map(|item| ConflictCandidate {
                    device: item.stamp.device.clone(),
                    value: item.value.clone(),
                    stamp_at: item.stamp.at.clone(),
                    clock: item.clock.clone(),
                })
                .collect(),
            local_clock: li
                .as_ref()
                .map(|item| item.clock.clone())
                .unwrap_or_default(),
            id: key.clone(),
            category: if delete_modify {
                "deleteModify".to_string()
            } else {
                "modify".to_string()
            },
            resolutions: if delete_modify {
                vec!["keep".to_string(), "delete".to_string()]
            } else {
                vec!["local".to_string(), "remote".to_string()]
            },
        });
    }
    Ok(index_changed)
}

/// 结构类条目（skillTombstone）先合并：删除应用在拉取设备清单之前（DESIGN §5）。
pub(crate) fn merge_structural_items(
    loc: &LegacyLocations,
    device_id: &str,
    meta_base: &BTreeMap<String, MetaItem>,
    index: &mut LibraryIndex,
    remote_documents: &[MetaDocument],
    next_base: &mut BTreeMap<String, MetaItem>,
    publish: &mut BTreeMap<String, MetaItem>,
    report: &mut SyncReport,
) -> AppResult<bool> {
    let records = crate::library_deletions::read_records(loc)?;
    let mut local = BTreeMap::<String, Value>::new();
    for record in &records {
        local.insert(
            crate::library_deletions::tombstone_key(&record.normalized),
            record.value.clone(),
        );
    }
    for (key, value) in crate::library_trash::local_tombstone_entries(loc) {
        local.insert(key, value);
    }
    let remote = merge_remote_items(
        remote_documents,
        &[],
        &[],
        None,
        &[],
        &BTreeMap::new(),
        None,
    );
    let mut keys = BTreeSet::new();
    keys.extend(local.keys().cloned());
    keys.extend(remote.keys().cloned());
    keys.extend(meta_base.keys().cloned());
    keys.retain(|key| {
        matches!(
            metadata_kind(key),
            Some("skillTombstone" | "variantTombstone" | "versionTombstone" | "sameNameDecision")
        )
    });
    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    merge_keys(
        loc,
        index,
        keys,
        &local,
        &BTreeSet::new(),
        &remote,
        meta_base,
        next_base,
        device_id,
        &now,
        publish,
        report,
        &BTreeMap::new(),
    )
}

/// 其余元数据条目的三方合并，并写出本设备 meta 文档（含结构类发布项）。
/// 调用方必须把设备清单放在这之后写入，并在返回后把 next_base 写入 state。
pub(crate) fn sync_metadata(
    loc: &LegacyLocations,
    transport: &S3Transport,
    state: &LibrarySyncState,
    same_name_conflicts: &[SameNameConflict],
    report: &mut SyncReport,
    crypto: Option<&Crypto>,
    remote_documents: &[MetaDocument],
    next_base: &mut BTreeMap<String, MetaItem>,
    publish: &mut BTreeMap<String, MetaItem>,
    scratch: Option<&mut crate::library_deletions::TombstoneScratch>,
    decision_scratch: &crate::library_samename::DecisionScratch,
) -> AppResult<()> {
    let gate = crate::change_gate::lock_for_sync(loc)?;
    let mut index = crate::library_revisions::read_index(loc)?;
    let (local, implicit_presets) = collect_local_items(loc, &index, &state.meta_base)?;
    let active = crate::library_deletions::active_tombstones(loc, &state.meta_base, &index);
    let decisions = crate::library_samename::decisions_in_base(next_base);
    let remote = merge_remote_items(
        remote_documents,
        same_name_conflicts,
        &active,
        scratch,
        &decisions,
        next_base,
        Some(decision_scratch),
    );
    let mut keys = BTreeSet::new();
    keys.extend(local.keys().cloned());
    keys.extend(remote.keys().cloned());
    keys.extend(
        state
            .meta_base
            .keys()
            .filter(|key| metadata_kind(key).is_some())
            .cloned(),
    );
    keys.retain(|key| {
        metadata_kind(key).is_some()
            && !matches!(
                metadata_kind(key),
                Some("skillTombstone" | "variantTombstone" | "versionTombstone")
            )
    });

    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let index_changed = merge_keys(
        loc,
        &mut index,
        keys,
        &local,
        &implicit_presets,
        &remote,
        &state.meta_base,
        next_base,
        &state.device_id,
        &now,
        publish,
        report,
        &state.mcp_decisions,
    )?;

    if index_changed {
        crate::library_revisions::sort_index(&mut index);
        crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;
    }
    drop(gate);

    let document = MetaDocument {
        format_version: 1,
        device_id: state.device_id.clone(),
        updated_at: now,
        items: std::mem::take(publish),
    };
    let bytes = serde_json::to_string_pretty(&document)?.into_bytes();
    let (key, bytes) = match crypto {
        Some(crypto) => (
            format!("{META_PREFIX}{}.bin", state.device_id),
            crypto.encrypt_random_nonce(&bytes, &format!("meta:{}", state.device_id))?,
        ),
        None => (format!("{META_PREFIX}{}.json", state.device_id), bytes),
    };
    transport.put(&key, &bytes)?;
    Ok(())
}
