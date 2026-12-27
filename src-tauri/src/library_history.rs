//! 状态历史：library.json 与 MCP 服务的每次改动记录快照，可恢复到任一早期状态（#30 S3，DESIGN §5）。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
    library::{LibraryIndex, LibraryRecommendation, RecommendationMode},
};
use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

fn default_origin() -> String {
    "local".to_string()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryEntry {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) name: String,
    pub(crate) display: String,
    pub(crate) at: String,
    pub(crate) value: Value,
    #[serde(default = "default_origin")]
    pub(crate) origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) device: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryFile {
    format_version: u32,
    #[serde(default)]
    entries: Vec<HistoryEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    purged_before: Option<String>,
}

fn history_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("library/history.json")
}

fn read_file(data_dir: &Path) -> AppResult<HistoryFile> {
    let text = match std::fs::read_to_string(history_path(data_dir)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HistoryFile {
                format_version: 1,
                entries: Vec::new(),
                purged_before: None,
            })
        }
        Err(error) => return Err(error.into()),
    };
    let file: HistoryFile = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("历史数据无法解析：{error}")))?;
    if file.format_version != 1 {
        return Err(AppError::Message(format!(
            "历史数据格式版本不受支持：{}",
            file.format_version
        )));
    }
    Ok(file)
}

fn read_entries(data_dir: &Path) -> AppResult<Vec<HistoryEntry>> {
    Ok(read_file(data_dir)?.entries)
}

fn write_entries(data_dir: &Path, entries: &[HistoryEntry]) -> AppResult<()> {
    let purged_before = read_file(data_dir)
        .map(|file| file.purged_before)
        .unwrap_or(None);
    write_file(data_dir, entries, purged_before)
}

fn write_file(
    data_dir: &Path,
    entries: &[HistoryEntry],
    purged_before: Option<String>,
) -> AppResult<()> {
    let file = HistoryFile {
        format_version: 1,
        entries: entries.to_vec(),
        purged_before,
    };
    crate::mcp_library::atomic_write_str(
        &history_path(data_dir),
        &format!("{}\n", serde_json::to_string_pretty(&file)?),
    )
}

fn now_text() -> String {
    crate::library_drafts::draft_now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn skill_snapshot(skill: &crate::library::LibrarySkill) -> Value {
    let categories: Vec<Value> = skill
        .categories
        .iter()
        .map(|category| json!({"name": category.name, "locked": category.locked}))
        .collect();
    let mut variants = serde_json::Map::new();
    for variant in &skill.variants {
        let mut targets = variant.targets.clone();
        targets.sort();
        targets.dedup();
        let recommended = match &variant.recommended {
            Some(recommended) => json!({
                "version": recommended.version,
                "revision": recommended.revision,
                "mode": match recommended.mode {
                    RecommendationMode::Auto => "auto",
                    RecommendationMode::Manual => "manual",
                },
            }),
            None => Value::Null,
        };
        variants.insert(
            variant.name.clone(),
            json!({
                "targets": targets,
                "recommended": recommended,
            }),
        );
    }
    json!({
        "categories": categories,
        "variants": Value::Object(variants),
    })
}

fn empty_index() -> LibraryIndex {
    LibraryIndex {
        format_version: 1,
        created_at: String::new(),
        migration: None,
        categories: Vec::new(),
        category_presets_applied: false,
        category_renames: Default::default(),
        skills: Vec::new(),
    }
}

fn read_index_lenient(data_dir: &Path) -> LibraryIndex {
    let path = data_dir.join("library/library.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return empty_index();
    };
    serde_json::from_str(&text).unwrap_or_else(|_| empty_index())
}

/// 当前全部项的值：key = (kind, name)。
fn current_values(data_dir: &Path) -> BTreeMap<(String, String), (String, Value)> {
    let mut out = BTreeMap::new();
    let index = read_index_lenient(data_dir);
    for skill in &index.skills {
        let normalized = crate::util::normalize_title(&skill.name);
        out.insert(
            ("skill".to_string(), normalized),
            (skill.name.clone(), skill_snapshot(skill)),
        );
    }
    if let Ok(servers) = crate::mcp_library::list_stored_servers(data_dir) {
        for server in &servers {
            out.insert(
                ("mcpServer".to_string(), server.name.to_lowercase()),
                (
                    server.name.clone(),
                    crate::library_sync_meta::shareable_mcp_value(server),
                ),
            );
        }
    }
    out
}

thread_local! {
    static SYNC_CAPTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 同步作用域守卫：作用域内采集的历史记为 origin=sync（DESIGN §10）。
pub(crate) struct HistorySyncScope;

impl Drop for HistorySyncScope {
    fn drop(&mut self) {
        SYNC_CAPTURE.with(|flag| flag.set(false));
    }
}

pub(crate) fn enter_sync_scope() -> HistorySyncScope {
    SYNC_CAPTURE.with(|flag| flag.set(true));
    HistorySyncScope
}

fn capture_origin() -> &'static str {
    SYNC_CAPTURE.with(|flag| if flag.get() { "sync" } else { "local" })
}

fn capture_inner(data_dir: &Path) -> AppResult<()> {
    let current = current_values(data_dir);
    let mut entries = read_entries(data_dir)?;
    // 项全集：当前项 ∪ 历史出现过的项。
    let mut universe: BTreeMap<(String, String), String> = current
        .iter()
        .map(|(key, (display, _))| (key.clone(), display.clone()))
        .collect();
    for entry in &entries {
        universe
            .entry((entry.kind.clone(), entry.name.clone()))
            .or_insert_with(|| entry.display.clone());
    }
    let at = now_text();
    let mut changed = false;
    for ((kind, name), display) in universe {
        let value = current
            .get(&(kind.clone(), name.clone()))
            .map(|(_, value)| value.clone())
            .unwrap_or(Value::Null);
        let last = entries
            .iter()
            .rev()
            .find(|entry| entry.kind == kind && entry.name == name && entry.origin != "remote")
            .map(|entry| entry.value.clone());
        if last.as_ref() == Some(&value) {
            continue;
        }
        if last.is_none() && entries.is_empty() && value.is_null() {
            continue;
        }
        let id = format!("h-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        entries.push(HistoryEntry {
            id,
            kind,
            name,
            display,
            at: at.clone(),
            value,
            origin: capture_origin().to_string(),
            device: None,
        });
        changed = true;
    }
    if changed {
        write_entries(data_dir, &entries)?;
    }
    Ok(())
}

/// 采集当前状态。幂等；出错忽略，不影响主操作。
pub(crate) fn capture(data_dir: &Path) {
    let _ = capture_inner(data_dir);
}

fn live_index(loc: &LegacyLocations) -> AppResult<LibraryIndex> {
    crate::library_revisions::read_index(loc)
}

/// library-state-history：某 Skill 或 MCP 的状态历史，新到旧；只读。
pub fn state_history(
    loc: &LegacyLocations,
    skill: Option<&str>,
    mcp: Option<&str>,
) -> AppResult<Value> {
    let (kind, name) = match (skill, mcp) {
        (Some(skill), None) => ("skill", crate::util::normalize_title(skill)),
        (None, Some(mcp)) => ("mcpServer", mcp.to_lowercase()),
        _ => {
            return Err(AppError::Message(
                "请用 --skill 或 --mcp 指定一个对象".to_string(),
            ))
        }
    };
    let entries = read_entries(&loc.data_dir)?;
    let this_device = crate::library_sync::load_state(loc)
        .ok()
        .flatten()
        .map(|state| state.device_id);
    let mut mine: Vec<&HistoryEntry> = entries
        .iter()
        .filter(|entry| entry.kind == kind && entry.name == name && entry.origin != "sync")
        .collect();
    mine.reverse();
    let current_value = current_values(&loc.data_dir)
        .get(&(kind.to_string(), name.clone()))
        .map(|(_, value)| value.clone())
        .unwrap_or(Value::Null);
    let mut current_marked = false;
    let views: Vec<Value> = mine
        .iter()
        .map(|entry| {
            let is_current = !current_marked && entry.value == current_value;
            if is_current {
                current_marked = true;
            }
            json!({
                "id": entry.id,
                "at": entry.at,
                "value": entry.value,
                "current": is_current,
                "origin": entry.origin,
                "device": if entry.origin == "remote" {
                    entry.device.clone()
                } else {
                    this_device.clone()
                },
                "thisDevice": entry.origin != "remote",
            })
        })
        .collect();
    let display = mine
        .first()
        .map(|entry| entry.display.clone())
        .or_else(|| {
            current_values(&loc.data_dir)
                .get(&(kind.to_string(), name.clone()))
                .map(|(display, _)| display.clone())
        })
        .unwrap_or_else(|| name.clone());
    Ok(json!({
        "kind": kind,
        "name": name,
        "display": display,
        "current": current_value,
        "entries": views,
    }))
}

fn restore_skill(loc: &LegacyLocations, entry: &HistoryEntry) -> AppResult<(bool, Vec<Value>)> {
    let mut index = live_index(loc)?;
    let normalized = entry.name.clone();
    let Some(skill_position) = index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return Err(AppError::Message(format!(
            "Skill {} 已不在资源库中，请改用回收站恢复",
            entry.display
        )));
    };
    let snapshot_variants = entry
        .value
        .get("variants")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    // 校验：快照中每个变体必须仍存在，推荐修订必须在该变体中（在回收站则拒绝）。
    for (variant_name, variant_value) in &snapshot_variants {
        let variant = index.skills[skill_position]
            .variants
            .iter()
            .find(|variant| &variant.name == variant_name);
        let Some(variant) = variant else {
            return Err(AppError::Message(format!(
                "变体 {variant_name} 已不存在，无法恢复到该状态，未做任何改动"
            )));
        };
        if let Some(recommended) = variant_value.get("recommended") {
            if !recommended.is_null() {
                let revision = recommended
                    .get("revision")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let in_variant = variant.versions.iter().any(|version| {
                    version
                        .revisions
                        .iter()
                        .any(|entry| entry.revision == revision)
                });
                if !in_variant {
                    let version = recommended
                        .get("version")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if crate::library_recommend::version_in_trash(
                        loc,
                        &entry.display,
                        variant_name,
                        version,
                        revision,
                    ) {
                        return Err(AppError::Message(format!(
                            "推荐修订已进入回收站，请先恢复回收站中的版本，未做任何改动"
                        )));
                    }
                    return Err(AppError::Message(format!(
                        "推荐修订已不在变体 {variant_name} 中，无法恢复到该状态，未做任何改动"
                    )));
                }
            }
        }
    }

    let mut changed = false;
    let mut harness_impact = Vec::new();
    let now = now_text();

    // 分类（含 locked）。
    let snapshot_categories: Vec<crate::library::LibraryCategory> = entry
        .value
        .get("categories")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|category| {
                    Some(crate::library::LibraryCategory {
                        name: category.get("name").and_then(Value::as_str)?.to_string(),
                        locked: category
                            .get("locked")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if index.skills[skill_position].categories != snapshot_categories {
        index.skills[skill_position].categories = snapshot_categories;
        changed = true;
    }

    let install_records = crate::library_install::install_records(loc).unwrap_or_default();
    for (variant_name, variant_value) in &snapshot_variants {
        let position = index.skills[skill_position]
            .variants
            .iter()
            .position(|variant| &variant.name == variant_name)
            .expect("已校验变体存在");
        let mut targets: Vec<String> = variant_value
            .get("targets")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        targets.sort();
        targets.dedup();
        let variant = &mut index.skills[skill_position].variants[position];
        let mut current_targets = variant.targets.clone();
        current_targets.sort();
        current_targets.dedup();
        if current_targets != targets {
            variant.targets = targets;
            changed = true;
        }
        if let Some(recommended) = variant_value.get("recommended") {
            if !recommended.is_null() {
                let revision = recommended
                    .get("revision")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let version = recommended
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let previous = variant.recommended.clone();
                if previous
                    .as_ref()
                    .map_or(true, |current| current.revision != revision)
                {
                    // 跟随安装中推荐会改变的项。
                    for record in &install_records {
                        if record.skill == entry.display
                            && record.variant == *variant_name
                            && record.mode != "pinned"
                            && record.revision != revision
                        {
                            let mut impact = json!({
                                "skill": record.skill,
                                "variant": record.variant,
                                "target": record.target,
                                "targetName": record.target_name,
                                "fromRevision": record.revision,
                                "toRevision": revision,
                                "next": format!("library-update --skill {}", record.skill),
                            });
                            crate::local_edits::annotate_guarded_impact(loc, record, &mut impact);
                            harness_impact.push(impact);
                        }
                    }
                    variant.recommended = Some(LibraryRecommendation {
                        version,
                        revision,
                        mode: RecommendationMode::Manual,
                        set_at: Some(now.clone()),
                    });
                    changed = true;
                }
            }
        }
    }

    if changed {
        crate::library_revisions::sort_index(&mut index);
        crate::library_revisions::write_index_atomic(&loc.data_dir.join("library"), &index)?;
    }
    Ok((changed, harness_impact))
}

fn restore_mcp(loc: &LegacyLocations, entry: &HistoryEntry) -> AppResult<(bool, String)> {
    let value = &entry.value;
    let transport = value
        .get("transport")
        .and_then(Value::as_str)
        .unwrap_or("stdio")
        .to_string();
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&entry.display)
        .to_string();
    let string_map = |key: &str| -> BTreeMap<String, String> {
        value
            .get(key)
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    };
    let string_list = |key: &str| -> Vec<String> {
        value
            .get(key)
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let existing = crate::mcp_library::list_stored_servers(&loc.data_dir)?
        .into_iter()
        .find(|server| server.name.eq_ignore_ascii_case(&name));
    let record = crate::mcp_library::StoredServer {
        format_version: 1,
        name: name.clone(),
        transport,
        command: value
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string),
        args: string_list("args"),
        env: string_map("env"),
        url: value.get("url").and_then(Value::as_str).map(str::to_string),
        headers: string_map("headers"),
        secrets: string_list("secrets"),
        local_paths: string_list("localPaths"),
        origin: "restore".to_string(),
        added_at: existing
            .as_ref()
            .map(|server| server.added_at.clone())
            .unwrap_or_else(now_text),
    };
    let changed = existing
        .as_ref()
        .map(|server| crate::library_sync_meta::shareable_mcp_value(server) != *value)
        .unwrap_or(true);
    let file = loc.data_dir.join("library/mcp/servers").join(format!(
        "{}.json",
        crate::mcp_library::encode_filename(&name)
    ));
    crate::mcp_library::atomic_write_str(
        &file,
        &format!("{}\n", serde_json::to_string_pretty(&record)?),
    )?;
    capture(&loc.data_dir);
    // 服务恢复后清掉对应回收站项（内容已回到资源库）。
    crate::library_trash::clear_mcp_trash_in(&loc.data_dir, &name);
    Ok((changed, name))
}

/// library-state-restore：恢复到任一早期状态。value 为 null 拒绝（引导用回收站）。
pub fn state_restore(loc: &LegacyLocations, entry_id: &str) -> AppResult<Value> {
    crate::legacy_migration::check_isolation_containment(loc)?;
    let entries = read_entries(&loc.data_dir)?;
    let Some(entry) = entries.iter().find(|entry| entry.id == entry_id) else {
        return Err(AppError::Message(format!("没有历史条目 {entry_id}")));
    };
    if entry.value.is_null() {
        return Err(AppError::Message(
            "该条目的状态为不存在，请改用回收站恢复，未做任何改动".to_string(),
        ));
    }
    let entry = entry.clone();
    let (changed, harness_impact) = if entry.kind == "skill" {
        let (changed, impact) = restore_skill(loc, &entry)?;
        (changed, impact)
    } else {
        let (changed, server) = restore_mcp(loc, &entry)?;
        let impact =
            crate::mcp_distribution::server_harness_impact(&loc.data_dir, &server, "--target");
        (changed, impact)
    };
    Ok(json!({
        "entryId": entry_id,
        "kind": entry.kind,
        "name": entry.name,
        "changed": changed,
        "harnessImpact": harness_impact,
    }))
}

/// 删除早于 cutoff 的历史条目，返回删除条数（S4 清理用）。
pub(crate) fn purge_expired(
    data_dir: &Path,
    cutoff: chrono::DateTime<chrono::Utc>,
) -> AppResult<usize> {
    let mut entries = read_entries(data_dir)?;
    let before = entries.len();
    entries.retain(|entry| {
        chrono::DateTime::parse_from_rfc3339(&entry.at)
            .map(|at| at.with_timezone(&chrono::Utc) >= cutoff)
            .unwrap_or(true)
    });
    let removed = before - entries.len();
    if removed > 0 {
        write_file(
            data_dir,
            &entries,
            Some(cutoff.to_rfc3339_opts(SecondsFormat::Millis, true)),
        )?;
    }
    Ok(removed)
}

/// 计划中早于 cutoff 的历史条目数（零写入）。
pub(crate) fn expired_count(data_dir: &Path, cutoff: chrono::DateTime<chrono::Utc>) -> usize {
    read_entries(data_dir)
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| {
                    chrono::DateTime::parse_from_rfc3339(&entry.at)
                        .map(|at| at.with_timezone(&chrono::Utc) < cutoff)
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

// —— 历史随新版同步（DESIGN §10）——

pub(crate) const HISTORY_PREFIX: &str = "skills-manager-v2/history/";

fn history_key(device_id: &str, encrypted: bool) -> String {
    format!(
        "{HISTORY_PREFIX}{deviceId}.{}",
        if encrypted { "bin" } else { "json" },
        deviceId = device_id
    )
}

fn parse_history_key(key: &str) -> Option<(&str, bool)> {
    let rest = key.strip_prefix(HISTORY_PREFIX)?;
    if let Some(device) = rest.strip_suffix(".json") {
        return Some((device, false));
    }
    rest.strip_suffix(".bin").map(|device| (device, true))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryObject {
    format_version: u32,
    device_id: String,
    updated_at: String,
    #[serde(default)]
    entries: Vec<Value>,
}

fn decode_history_object(
    bytes: &[u8],
    key: &str,
    crypto: Option<&crate::sync::Crypto>,
) -> Result<HistoryObject, String> {
    let Some((device_id, encrypted)) = parse_history_key(key) else {
        return Err("不是历史对象键".to_string());
    };
    let plain = if encrypted {
        let crypto = crypto.ok_or_else(|| "历史对象已加密但本机未配置加密".to_string())?;
        crypto
            .decrypt(bytes, &format!("history:{device_id}"))
            .map_err(|error| error.to_string())?
    } else {
        bytes.to_vec()
    };
    let object: HistoryObject =
        serde_json::from_slice(&plain).map_err(|error| error.to_string())?;
    if object.format_version != 1 || object.device_id != device_id {
        return Err("历史对象格式无效".to_string());
    }
    Ok(object)
}

/// 同步过程中发布本机历史对象并读取其他设备对象（DESIGN §10）。
/// 本机只发布 origin=local 条目；MCP 条目按 meta 上传同款判定过滤被拦下的值。
/// 远端条目按设备整体替换缓存，丢弃早于 purgedBefore 的条目；某设备不可读时保留旧缓存。
pub(crate) fn publish_and_read_history(
    loc: &LegacyLocations,
    transport: &crate::sync::S3Transport,
    state: &mut crate::library_sync::LibrarySyncState,
    crypto: Option<&crate::sync::Crypto>,
) -> AppResult<()> {
    use crate::sync::SyncTransport;
    let now = now_text();
    let file = read_file(&loc.data_dir)?;

    // 发布：origin=local 条目；被拦下的 MCP 值不发布。
    let mut publish_entries = Vec::new();
    for entry in &file.entries {
        if entry.origin != "local" {
            continue;
        }
        if entry.kind == "mcpServer"
            && !entry.value.is_null()
            && crate::library_sync_meta::mcp_value_blocked(
                &entry.name,
                &entry.value,
                &state.mcp_decisions,
            )
        {
            continue;
        }
        publish_entries.push(json!({
            "id": entry.id,
            "kind": entry.kind,
            "name": entry.name,
            "display": entry.display,
            "at": entry.at,
            "value": entry.value,
        }));
    }
    let object = HistoryObject {
        format_version: 1,
        device_id: state.device_id.clone(),
        updated_at: now,
        entries: publish_entries,
    };
    let bytes = serde_json::to_vec_pretty(&object)?;
    let (key, bytes) = match crypto {
        Some(crypto) => (
            history_key(&state.device_id, true),
            crypto.encrypt_random_nonce(&bytes, &format!("history:{}", state.device_id))?,
        ),
        None => (history_key(&state.device_id, false), bytes),
    };
    transport.put(&key, &bytes)?;

    // 读取：按设备整体替换 remote 缓存；不可读设备保留旧缓存。
    let keys = transport.list(HISTORY_PREFIX).unwrap_or_default();
    let mut objects = Vec::new();
    for key in keys {
        let Some((device, _)) = parse_history_key(&key) else {
            continue;
        };
        if device == state.device_id {
            continue;
        }
        let parsed = transport
            .get(&key)
            .map_err(|error| error.to_string())
            .and_then(|bytes| bytes.ok_or_else(|| "历史对象不存在".to_string()))
            .and_then(|bytes| decode_history_object(&bytes, &key, crypto));
        objects.extend(parsed);
    }

    // 联网期间本机可能又记下新的历史：取锁重读后再合并。
    let _gate = crate::change_gate::lock_for_sync(loc)?;
    let HistoryFile {
        mut entries,
        purged_before,
        ..
    } = read_file(&loc.data_dir)?;
    for object in objects {
        let device = object.device_id.as_str();
        entries
            .retain(|entry| !(entry.origin == "remote" && entry.device.as_deref() == Some(device)));
        for value in object.entries {
            let at = value
                .get("at")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if let Some(before) = &purged_before {
                let expired = chrono::DateTime::parse_from_rfc3339(&at)
                    .map(|at| {
                        let cutoff = chrono::DateTime::parse_from_rfc3339(before);
                        cutoff.map(|cutoff| at < cutoff).unwrap_or(false)
                    })
                    .unwrap_or(false);
                if expired {
                    continue;
                }
            }
            let id = value
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if id.is_empty() || entries.iter().any(|entry| entry.id == id) {
                continue;
            }
            entries.push(HistoryEntry {
                id,
                kind: value
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                name: value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                display: value
                    .get("display")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                at,
                value: value.get("value").cloned().unwrap_or(Value::Null),
                origin: "remote".to_string(),
                device: Some(device.to_string()),
            });
        }
    }
    write_file(&loc.data_dir, &entries, purged_before)
}
