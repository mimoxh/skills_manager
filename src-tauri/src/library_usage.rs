//! 资源库使用记录：匿名设备修订列表的发布、读取与保护判定（#30）。

use crate::{
    error::AppResult,
    legacy_migration::LegacyLocations,
    sync::{Crypto, S3Transport, SyncTransport},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const USAGE_PREFIX: &str = "skills-manager-v2/usage/";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RetiredDevice {
    pub(crate) device_id: String,
    pub(crate) retired_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageRecord {
    pub(crate) format_version: u32,
    pub(crate) device_id: String,
    pub(crate) updated_at: String,
    #[serde(default)]
    pub(crate) revisions: Vec<String>,
    #[serde(default)]
    pub(crate) retired_devices: Vec<RetiredDevice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageCache {
    pub(crate) fetched_at: String,
    #[serde(default)]
    pub(crate) devices: Vec<UsageRecord>,
    #[serde(default)]
    pub(crate) unreadable: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectedRevision {
    pub revision: String,
    pub reasons: Vec<String>,
}

fn now_text() -> String {
    crate::library_drafts::draft_now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn usage_key(device_id: &str, encrypted: bool) -> String {
    format!(
        "{USAGE_PREFIX}{deviceId}.{}",
        if encrypted { "bin" } else { "json" },
        deviceId = device_id
    )
}

fn parse_usage_key(key: &str) -> Option<(&str, bool)> {
    let rest = key.strip_prefix(USAGE_PREFIX)?;
    if let Some(device) = rest.strip_suffix(".json") {
        return Some((device, false));
    }
    rest.strip_suffix(".bin").map(|device| (device, true))
}

fn decode_usage(bytes: &[u8], key: &str, crypto: Option<&Crypto>) -> Result<UsageRecord, String> {
    let Some((device_id, encrypted)) = parse_usage_key(key) else {
        return Err("不是使用记录键".to_string());
    };
    let plain = if encrypted {
        let crypto = crypto.ok_or_else(|| "使用记录已加密但本机未配置加密".to_string())?;
        crypto
            .decrypt(bytes, &format!("usage:{device_id}"))
            .map_err(|error| error.to_string())?
    } else {
        bytes.to_vec()
    };
    let record: UsageRecord = serde_json::from_slice(&plain).map_err(|error| error.to_string())?;
    if record.format_version != 1 || record.device_id != device_id {
        return Err("使用记录格式无效".to_string());
    }
    Ok(record)
}

fn read_all_usage(
    transport: &S3Transport,
    crypto: Option<&Crypto>,
    has_format: bool,
) -> (Vec<UsageRecord>, Vec<String>) {
    if !has_format {
        return (Vec::new(), Vec::new());
    }
    let keys = match transport.list(USAGE_PREFIX) {
        Ok(keys) => keys,
        Err(_) => return (Vec::new(), vec![USAGE_PREFIX.to_string()]),
    };
    let mut devices = Vec::new();
    let mut unreadable = Vec::new();
    for key in keys {
        if parse_usage_key(&key).is_none() {
            continue;
        }
        let parsed = transport
            .get(&key)
            .map_err(|error| error.to_string())
            .and_then(|bytes| bytes.ok_or_else(|| "使用记录不存在".to_string()))
            .and_then(|bytes| decode_usage(&bytes, &key, crypto));
        match parsed {
            Ok(record) => devices.push(record),
            Err(_) => unreadable.push(key),
        }
    }
    devices.sort_by(|left, right| left.device_id.cmp(&right.device_id));
    (devices, unreadable)
}

/// 同步过程中发布本机使用记录并读取全部设备记录；记录只含修订哈希与匿名 deviceId。
pub(crate) fn publish_and_read(
    loc: &LegacyLocations,
    transport: &S3Transport,
    state: &mut crate::library_sync::LibrarySyncState,
    crypto: Option<&Crypto>,
) -> AppResult<()> {
    let now = now_text();
    if let Ok(records) = crate::library_install::install_records(loc) {
        let mut revisions: Vec<String> = records
            .iter()
            .map(|record| record.revision.clone())
            .collect();
        revisions.sort();
        revisions.dedup();
        let retired_devices: Vec<RetiredDevice> = state
            .retired_devices
            .iter()
            .map(|(device_id, retired_at)| RetiredDevice {
                device_id: device_id.clone(),
                retired_at: retired_at.clone(),
            })
            .collect();
        let usage = UsageRecord {
            format_version: 1,
            device_id: state.device_id.clone(),
            updated_at: now.clone(),
            revisions,
            retired_devices,
        };
        let bytes = serde_json::to_vec_pretty(&usage)?;
        let (key, bytes) = match crypto {
            Some(crypto) => (
                usage_key(&state.device_id, true),
                crypto.encrypt_random_nonce(&bytes, &format!("usage:{}", state.device_id))?,
            ),
            None => (usage_key(&state.device_id, false), bytes),
        };
        transport.put(&key, &bytes)?;
    }
    let (devices, unreadable) = read_all_usage(transport, crypto, true);
    state.usage_cache = Some(UsageCache {
        fetched_at: now,
        devices,
        unreadable,
    });
    Ok(())
}

pub(crate) struct FreshUsage {
    pub(crate) devices: Vec<UsageRecord>,
    pub(crate) unreadable: Vec<String>,
    pub(crate) source: &'static str,
}

/// 清理前现读桶内全部使用记录；未配置同步时退回本机安装记录。
pub(crate) fn read_fresh_usage(loc: &LegacyLocations) -> Result<FreshUsage, String> {
    let Some(state) = crate::library_sync::load_state(loc).map_err(|error| error.to_string())?
    else {
        return Ok(FreshUsage {
            devices: Vec::new(),
            unreadable: Vec::new(),
            source: "local",
        });
    };
    if state.endpoint.is_none() || state.bucket.is_none() {
        return Ok(FreshUsage {
            devices: Vec::new(),
            unreadable: Vec::new(),
            source: "local",
        });
    }
    let resolved =
        crate::library_sync::resolve_config(&state).map_err(|error| error.to_string())?;
    let remote = crate::library_sync::open_remote_access(&state, &resolved, false)
        .map_err(|error| error.to_string())?;
    let (devices, unreadable) =
        read_all_usage(&remote.transport, remote.crypto.as_ref(), remote.has_format);
    Ok(FreshUsage {
        devices,
        unreadable,
        source: "remote",
    })
}

pub(crate) fn retired_set(
    state: Option<&crate::library_sync::LibrarySyncState>,
    devices: &[UsageRecord],
) -> BTreeSet<String> {
    let mut retired = BTreeSet::new();
    if let Some(state) = state {
        retired.extend(state.retired_devices.keys().cloned());
    }
    for device in devices {
        for entry in &device.retired_devices {
            retired.insert(entry.device_id.clone());
        }
    }
    retired
}

fn add_reason(map: &mut BTreeMap<String, Vec<String>>, revision: &str, reason: String) {
    let reasons = map.entry(revision.to_string()).or_default();
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

/// 由本机安装记录与给定设备使用记录计算保护原因。
pub(crate) fn protection_map(
    loc: &LegacyLocations,
    this_device: Option<&str>,
    devices: &[UsageRecord],
    retired: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let mut map = BTreeMap::new();
    if let Ok(records) = crate::library_install::install_records(loc) {
        for record in records {
            let reason = match record.method.as_str() {
                "link" | "junction" => {
                    format!("本机 {} 链接安装指向此修订", record.target_name)
                }
                "copy" => format!("本机 {} 复制安装使用中", record.target_name),
                _ => format!("本机 {} 安装使用中", record.target_name),
            };
            add_reason(&mut map, &record.revision, reason);
        }
    }
    for device in devices {
        if Some(device.device_id.as_str()) == this_device || retired.contains(&device.device_id) {
            continue;
        }
        for revision in &device.revisions {
            add_reason(
                &mut map,
                revision,
                format!(
                    "设备 {} 使用中（记录于 {}）",
                    device.device_id.chars().take(8).collect::<String>(),
                    device.updated_at
                ),
            );
        }
    }
    map
}

pub(crate) fn cached_protection_map(loc: &LegacyLocations) -> BTreeMap<String, Vec<String>> {
    let state = crate::library_sync::load_state(loc).ok().flatten();
    let devices = state
        .as_ref()
        .and_then(|state| state.usage_cache.as_ref())
        .map(|cache| cache.devices.clone())
        .unwrap_or_default();
    let retired = retired_set(state.as_ref(), &devices);
    protection_map(
        loc,
        state.as_ref().map(|state| state.device_id.as_str()),
        &devices,
        &retired,
    )
}

pub(crate) fn protected_list(
    map: &BTreeMap<String, Vec<String>>,
    revisions: &[String],
) -> Vec<ProtectedRevision> {
    revisions
        .iter()
        .filter_map(|revision| {
            map.get(revision).map(|reasons| ProtectedRevision {
                revision: revision.clone(),
                reasons: reasons.clone(),
            })
        })
        .collect()
}

/// library-devices 只读视图（DESIGN §6）：离线读缓存。
pub fn devices_view(loc: &LegacyLocations) -> AppResult<serde_json::Value> {
    let state = crate::library_sync::load_state(loc)?
        .ok_or_else(|| crate::error::AppError::Message("尚未配置同步，没有设备记录".to_string()))?;
    let cache = state.usage_cache.clone();
    let devices = cache
        .as_ref()
        .map(|c| c.devices.clone())
        .unwrap_or_default();
    let retired = retired_set(Some(&state), &devices);
    let mut list = Vec::new();
    for device in &devices {
        let is_this = device.device_id == state.device_id;
        let is_retired = retired.contains(&device.device_id);
        let retired_at = state
            .retired_devices
            .get(&device.device_id)
            .cloned()
            .or_else(|| {
                devices
                    .iter()
                    .flat_map(|d| d.retired_devices.iter())
                    .find(|entry| entry.device_id == device.device_id)
                    .map(|entry| entry.retired_at.clone())
            });
        let mut view = serde_json::json!({
            "deviceId": device.device_id,
            "label": format!("设备 {}", device.device_id.chars().take(8).collect::<String>()),
            "thisDevice": is_this,
            "retired": is_retired,
            "updatedAt": device.updated_at,
            "revisions": device.revisions,
        });
        if let Some(retired_at) = retired_at {
            if is_retired {
                view["retiredAt"] = serde_json::json!(retired_at);
            }
        }
        list.push(view);
    }
    let protection = cached_protection_map(loc);
    let protected: Vec<serde_json::Value> = protection
        .iter()
        .map(|(revision, reasons)| serde_json::json!({"revision": revision, "reasons": reasons}))
        .collect();
    Ok(serde_json::json!({
        "thisDevice": state.device_id,
        "fetchedAt": cache.map(|c| c.fetched_at),
        "devices": list,
        "protectedRevisions": protected,
    }))
}

/// library-device-retire：退役已知、非本机设备；接受完整 id 或至少 8 位唯一前缀。
pub fn retire_device(loc: &LegacyLocations, id_or_prefix: &str) -> AppResult<serde_json::Value> {
    crate::legacy_migration::check_isolation_containment(loc)?;
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;
    let mut state = crate::library_sync::load_state(loc)?
        .ok_or_else(|| crate::error::AppError::Message("尚未配置同步".to_string()))?;
    let known: Vec<String> = state
        .usage_cache
        .as_ref()
        .map(|cache| cache.devices.iter().map(|d| d.device_id.clone()).collect())
        .unwrap_or_default();
    let matches: Vec<&String> = if id_or_prefix.len() < 8 {
        Vec::new()
    } else {
        known
            .iter()
            .filter(|id| id.as_str().starts_with(id_or_prefix))
            .collect()
    };
    let [device_id] = matches.as_slice() else {
        return Err(crate::error::AppError::Message(format!(
            "没有匹配的设备 {id_or_prefix}，未做任何改动"
        )));
    };
    let device_id = (*device_id).clone();
    if device_id == state.device_id {
        return Err(crate::error::AppError::Message(
            "不能退役本机设备，未做任何改动".to_string(),
        ));
    }
    let retired_at = now_text();
    state
        .retired_devices
        .insert(device_id.clone(), retired_at.clone());
    crate::library_sync::save_state(loc, &state)?;
    Ok(serde_json::json!({
        "deviceId": device_id,
        "retiredAt": retired_at,
    }))
}
