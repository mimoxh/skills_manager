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
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaDocument {
    format_version: u32,
    device_id: String,
    updated_at: String,
    #[serde(default)]
    items: BTreeMap<String, MetaItem>,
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

fn metadata_kind(key: &str) -> Option<&'static str> {
    if key.starts_with("variant/") && key.ends_with("/targets") {
        Some("variantTargets")
    } else if key.starts_with("variant/") && key.ends_with("/recommended") {
        Some("recommended")
    } else if key.starts_with("skill/") && key.ends_with("/categories") {
        Some("skillCategories")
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

fn encode_key_part(part: &str) -> String {
    part.replace('%', "%25").replace('/', "%2F")
}

fn decode_key_part(part: &str) -> Option<String> {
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

fn stamp_greater(left: &MetaStamp, right: &MetaStamp) -> bool {
    (&left.at, &left.device) > (&right.at, &right.device)
}

fn read_remote_documents(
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

fn merge_remote_items(
    documents: &[MetaDocument],
    conflicts: &[SameNameConflict],
) -> BTreeMap<String, MetaItem> {
    let mut merged = BTreeMap::<String, MetaItem>::new();
    for document in documents {
        for (key, item) in &document.items {
            if metadata_kind(key).is_none()
                || conflicted_remote_item(key, &document.device_id, conflicts)
            {
                continue;
            }
            let replace = merged
                .get(key)
                .is_none_or(|current| stamp_greater(&item.stamp, &current.stamp));
            if replace {
                merged.insert(key.clone(), item.clone());
            }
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
    Ok(false)
}

fn apply_remote_item(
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
        Some("verification") => apply_verification(loc, key, value),
        Some("mcpServer") => apply_mcp_server(loc, key, value),
        _ => Err("unsupported".to_string()),
    }
}

fn non_user_local_value(key: &str, value: &Value, has_baseline: bool) -> bool {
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

fn scan_outgoing_mcp(key: &str, value: &Value, report: &mut SyncReport) -> bool {
    if metadata_kind(key) != Some("mcpServer") {
        return false;
    }
    let findings = crate::library_sync_scan::scan_mcp_server(value);
    if findings.is_empty() {
        return false;
    }
    let server = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_else(|| key.strip_prefix("mcp/").unwrap_or(key))
        .to_string();
    report.mcp_blocked.push(SyncMcpBlockedItem {
        server,
        findings: findings.iter().map(sync_finding).collect(),
    });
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
pub(crate) fn sync_metadata(
    loc: &LegacyLocations,
    transport: &S3Transport,
    state: &LibrarySyncState,
    index: &mut LibraryIndex,
    same_name_conflicts: &[SameNameConflict],
    report: &mut SyncReport,
    crypto: Option<&Crypto>,
) -> AppResult<BTreeMap<String, MetaItem>> {
    let (local, implicit_presets) = collect_local_items(loc, index, &state.meta_base)?;
    let remote_documents = read_remote_documents(transport, &state.device_id, crypto)?;
    let remote = merge_remote_items(&remote_documents, same_name_conflicts);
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

    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut publish = BTreeMap::<String, MetaItem>::new();
    let mut next_base = state.meta_base.clone();
    let mut index_changed = false;

    for key in keys {
        let Some(kind) = metadata_kind(&key) else {
            continue;
        };
        let baseline = state.meta_base.get(&key);
        let remote_item = remote.get(&key);
        let local_value = local.get(&key);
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
        let remote_changed = remote_item.is_some_and(|item| match baseline {
            Some(base) => item.stamp != base.stamp && item.value != base.value,
            None => true,
        });

        match (local_changed, remote_changed) {
            (false, false) => {
                if let Some(base) = baseline {
                    let value = local_value.cloned().unwrap_or_else(|| base.value.clone());
                    scan_outgoing_mcp(&key, &value, report);
                    publish.insert(
                        key.clone(),
                        MetaItem {
                            value,
                            stamp: base.stamp.clone(),
                        },
                    );
                }
            }
            (true, false) => {
                let Some(value) = local_value.cloned() else {
                    continue;
                };
                if scan_outgoing_mcp(&key, &value, report) {
                    if let Some(base) = baseline {
                        publish.insert(key.clone(), base.clone());
                    }
                    continue;
                }
                let item = MetaItem {
                    value,
                    stamp: MetaStamp {
                        at: now.clone(),
                        device: state.device_id.clone(),
                    },
                };
                publish.insert(key.clone(), item.clone());
                next_base.insert(key.clone(), item);
            }
            (false, true) => {
                let Some(remote_item) = remote_item else {
                    continue;
                };
                match apply_remote_item(loc, index, &key, &remote_item.value) {
                    Ok(changed) => {
                        index_changed |= changed;
                        report.metadata_applied.push(report_item(kind, &key, None));
                        publish.insert(key.clone(), remote_item.clone());
                        next_base.insert(key.clone(), remote_item.clone());
                    }
                    Err(reason) => {
                        report
                            .metadata_deferred
                            .push(report_item(kind, &key, Some(reason)));
                        if let Some(base) = baseline {
                            publish.insert(key.clone(), base.clone());
                        }
                    }
                }
            }
            (true, true) => {
                let Some(remote_item) = remote_item else {
                    continue;
                };
                if local_value == Some(&remote_item.value) {
                    publish.insert(key.clone(), remote_item.clone());
                    next_base.insert(key.clone(), remote_item.clone());
                } else {
                    if let Some(local_value) = local_value {
                        report.metadata_conflicts.push(MetadataConflict {
                            kind: kind.to_string(),
                            key: key.clone(),
                            local_value: local_value.clone(),
                            remote_value: remote_item.value.clone(),
                            remote_device: remote_item.stamp.device.clone(),
                            remote_stamp_at: remote_item.stamp.at.clone(),
                            detected_at: now.clone(),
                        });
                    }
                    if let Some(base) = baseline {
                        publish.insert(key.clone(), base.clone());
                    }
                }
            }
        }
    }

    if index_changed {
        crate::library_revisions::sort_index(index);
        crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), index)?;
    }

    let document = MetaDocument {
        format_version: 1,
        device_id: state.device_id.clone(),
        updated_at: now,
        items: publish,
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
    Ok(next_base
        .into_iter()
        .filter(|(key, _)| metadata_kind(key).is_some())
        .collect())
}
