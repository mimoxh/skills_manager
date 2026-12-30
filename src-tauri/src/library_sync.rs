//! 新版资源库同步：同一个桶内的 `skills-manager-v2/` 独立前缀。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{
        check_isolation_containment, library_initialized, revision_fingerprint, LegacyLocations,
    },
    library::{
        copy_revision, LibraryIndex, LibraryOrigin, LibraryRevision, LibrarySkill, LibraryVariant,
        LibraryVersion,
    },
    library_revisions::{revision_integrity, RevisionIntegrity},
    library_sync_meta::{MetaItem, MetadataConflict, MetadataReportItem},
    local_copies::Check,
    sync::{create_shared_object, transport::s3::PROBE_DIR, Crypto, S3Transport, SyncTransport},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
};
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, DateTime, ZipWriter};

pub(crate) const PREFIX: &str = "skills-manager-v2/";
const FORMAT_KEY: &str = "skills-manager-v2/format.json";
const REVISIONS_PREFIX: &str = "skills-manager-v2/revisions/";
const DEVICES_PREFIX: &str = "skills-manager-v2/devices/";
const FORMAT_CHECK: &[u8] = b"skills-manager-library-v2-check";
const ACCESS_KEY_ID_KEY: &str = "library-sync:access-key-id";
const SECRET_ACCESS_KEY_KEY: &str = "library-sync:secret-access-key";
const PASSWORD_KEY: &str = "library-sync:password";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibrarySyncState {
    pub(crate) format_version: u32,
    pub(crate) endpoint: Option<String>,
    pub(crate) bucket: Option<String>,
    pub(crate) region: String,
    pub(crate) encrypt: bool,
    pub(crate) device_id: String,
    #[serde(default = "default_interval_minutes")]
    pub(crate) interval_minutes: u32,
    #[serde(default)]
    pub(crate) last_run_at: Option<String>,
    #[serde(default)]
    pub(crate) last_error: Option<String>,
    #[serde(default)]
    pub(crate) last_result: Option<serde_json::Value>,
    #[serde(default)]
    pub(crate) remote_revisions: Vec<String>,
    #[serde(default)]
    pub(crate) decisions: BTreeMap<String, SyncDecision>,
    #[serde(default)]
    pub(crate) mcp_decisions: BTreeMap<String, McpDecision>,
    #[serde(default)]
    pub(crate) same_name_conflicts: Vec<SameNameConflict>,
    #[serde(default)]
    pub(crate) meta_base: BTreeMap<String, MetaItem>,
    #[serde(default)]
    pub(crate) metadata_conflicts: Vec<MetadataConflict>,
    #[serde(default)]
    pub(crate) usage_cache: Option<crate::library_usage::UsageCache>,
    #[serde(default)]
    pub(crate) retired_devices: BTreeMap<String, String>,
}

fn default_interval_minutes() -> u32 {
    15
}

impl Default for LibrarySyncState {
    fn default() -> Self {
        Self {
            format_version: 1,
            endpoint: None,
            bucket: None,
            region: "us-east-1".to_string(),
            encrypt: false,
            device_id: uuid::Uuid::new_v4().to_string(),
            interval_minutes: 15,
            last_run_at: None,
            last_error: None,
            last_result: None,
            remote_revisions: Vec::new(),
            decisions: BTreeMap::new(),
            mcp_decisions: BTreeMap::new(),
            same_name_conflicts: Vec::new(),
            meta_base: BTreeMap::new(),
            metadata_conflicts: Vec::new(),
            usage_cache: None,
            retired_devices: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct McpDecision {
    pub(crate) decision: String,
    pub(crate) value_hash: String,
    pub(crate) decided_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncDecision {
    pub(crate) decision: String,
    pub(crate) decided_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncConfigView {
    pub(crate) endpoint: Option<String>,
    pub(crate) bucket: Option<String>,
    pub(crate) region: String,
    pub(crate) encrypt: bool,
    pub(crate) prefix: String,
    pub(crate) interval_minutes: u32,
    pub(crate) has_access_key_id: bool,
    pub(crate) has_secret_access_key: bool,
    pub(crate) has_password: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct SyncConfigOptions {
    pub(crate) endpoint: Option<String>,
    pub(crate) bucket: Option<String>,
    pub(crate) region: Option<String>,
    pub(crate) access_key_id_env: Option<String>,
    pub(crate) secret_access_key_env: Option<String>,
    pub(crate) encrypt: Option<bool>,
    pub(crate) password_env: Option<String>,
    pub(crate) clear_password: bool,
    pub(crate) interval_minutes: Option<u32>,
}

impl SyncConfigOptions {
    fn modifies_anything(&self) -> bool {
        self.endpoint.is_some()
            || self.bucket.is_some()
            || self.region.is_some()
            || self.access_key_id_env.is_some()
            || self.secret_access_key_env.is_some()
            || self.encrypt.is_some()
            || self.password_env.is_some()
            || self.clear_password
            || self.interval_minutes.is_some()
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlacement {
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub revision: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncFinding {
    pub rule: String,
    pub path: String,
    pub line: Option<u64>,
    pub reason: String,
    pub excerpt: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncBlockedItem {
    pub revision: String,
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub findings: Vec<SyncFinding>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMcpBlockedItem {
    pub server: String,
    pub findings: Vec<SyncFinding>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncExcludedItem {
    pub revision: String,
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub reason: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSkippedItem {
    pub revision: String,
    pub skill: String,
    pub reason: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SameNameConflictRevision {
    pub revision: String,
    pub variant: String,
    pub version: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SameNameConflict {
    pub skill: String,
    pub local_skill: String,
    pub device_id: String,
    pub revisions: Vec<SameNameConflictRevision>,
    pub detected_at: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub status: String,
    pub prefix: String,
    pub encrypted: bool,
    pub uploaded: Vec<SyncPlacement>,
    pub downloaded: Vec<SyncPlacement>,
    pub blocked: Vec<SyncBlockedItem>,
    pub mcp_blocked: Vec<SyncMcpBlockedItem>,
    pub excluded: Vec<SyncExcludedItem>,
    pub skipped: Vec<SyncSkippedItem>,
    pub metadata_applied: Vec<MetadataReportItem>,
    pub metadata_deferred: Vec<MetadataReportItem>,
    pub metadata_conflicts: Vec<MetadataConflict>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDecisionView {
    pub revision: String,
    pub decision: String,
    pub decided_at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusView {
    pub configured: bool,
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
    pub region: String,
    pub encrypt: bool,
    pub prefix: String,
    pub has_access_key_id: bool,
    pub has_secret_access_key: bool,
    pub has_password: bool,
    pub device_id: String,
    pub interval_minutes: u32,
    pub last_run_at: Option<String>,
    pub last_error: Option<String>,
    pub last_result: Option<serde_json::Value>,
    pub pending_review: Vec<SyncBlockedItem>,
    pub excluded_revisions: Vec<SyncExcludedItem>,
    pub decisions: Vec<SyncDecisionView>,
    #[serde(default)]
    pub mcp_decisions: Vec<McpDecisionView>,
    pub pending_upload_count: usize,
    pub pending_uploads: Vec<PendingUploadItem>,
    pub same_name_conflict_count: usize,
    pub same_name_conflicts: Vec<SameNameConflict>,
    pub metadata_conflict_count: usize,
    pub metadata_conflicts: Vec<MetadataConflict>,
    #[serde(default)]
    pub library_deletions: Vec<crate::library_deletions::LibraryDeletionView>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInput {
    pub endpoint: String,
    pub bucket: String,
    pub region: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionCheck {
    pub status: String,
    pub message: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionChecks {
    pub address: ConnectionCheck,
    pub credentials: ConnectionCheck,
    pub bucket: ConnectionCheck,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionReport {
    pub ok: bool,
    pub endpoint: String,
    pub bucket: String,
    pub checks: ConnectionChecks,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceManifest {
    format_version: u32,
    device_id: String,
    updated_at: String,
    entries: Vec<DeviceManifestEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceManifestEntry {
    skill: String,
    variant: String,
    version: String,
    version_inferred: bool,
    revision: String,
    imported_at: String,
    origins: Vec<LibraryOrigin>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingUploadItem {
    pub revision: String,
    pub skill: String,
    pub variant: String,
    pub version: String,
    pub enqueued_at: Option<String>,
    pub attempts: u32,
    pub last_attempt_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncQueue {
    format_version: u32,
    #[serde(default)]
    items: Vec<PendingUploadItem>,
}

fn queue_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library-sync-queue.json")
}

fn load_queue(loc: &LegacyLocations) -> AppResult<Option<SyncQueue>> {
    let path = queue_path(loc);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let queue: SyncQueue = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("新版同步队列无法解析：{error}")))?;
    if queue.format_version != 1 {
        return Err(AppError::Message(format!(
            "新版同步队列格式版本不受支持：{}",
            queue.format_version
        )));
    }
    Ok(Some(queue))
}

fn save_queue(loc: &LegacyLocations, queue: &SyncQueue) -> AppResult<()> {
    fs::create_dir_all(&loc.data_dir)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = loc
        .data_dir
        .join(format!(".library-sync-queue.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_string_pretty(queue)?)
        .map_err(AppError::from)
        .and_then(|()| fs::rename(&temporary, queue_path(loc)).map_err(AppError::from));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn state_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library-sync.json")
}

pub(crate) fn load_state(loc: &LegacyLocations) -> AppResult<Option<LibrarySyncState>> {
    let path = state_path(loc);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let state: LibrarySyncState = serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("新版同步配置无法解析：{error}")))?;
    if state.format_version != 1 {
        return Err(AppError::Message(format!(
            "新版同步配置格式版本不受支持：{}",
            state.format_version
        )));
    }
    Ok(Some(state))
}

/// 该变体的推荐版本是否存在未解决的同步冲突；读取失败时按没有冲突处理。
pub(crate) fn recommendation_conflict_paused(
    loc: &LegacyLocations,
    skill: &str,
    variant: &str,
) -> bool {
    let Ok(Some(state)) = load_state(loc) else {
        return false;
    };
    let key = format!(
        "variant/{}/{}/recommended",
        crate::library_sync_meta::encode_key_part(&crate::util::normalize_title(skill)),
        crate::library_sync_meta::encode_key_part(variant)
    );
    state
        .metadata_conflicts
        .iter()
        .any(|conflict| conflict.key == key)
}

pub(crate) fn save_state(loc: &LegacyLocations, state: &LibrarySyncState) -> AppResult<()> {
    fs::create_dir_all(&loc.data_dir)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = loc
        .data_dir
        .join(format!(".library-sync.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_string_pretty(state)?)
        .map_err(AppError::from)
        .and_then(|()| fs::rename(&temporary, state_path(loc)).map_err(AppError::from));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn valid_endpoint(endpoint: &str) -> bool {
    let Some(rest) = endpoint
        .strip_prefix("https://")
        .or_else(|| endpoint.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    !host.is_empty() && !host.chars().any(char::is_whitespace) && endpoint.trim() == endpoint
}

fn env_value(name: &str) -> AppResult<String> {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => Ok(value),
        _ => Err(AppError::Message(format!(
            "环境变量 {name} 未设置或为空，未做任何改动"
        ))),
    }
}

fn secret_present(store: &dyn crate::sync::SecretStore, key: &str) -> AppResult<bool> {
    Ok(store.get(key)?.is_some_and(|value| !value.is_empty()))
}

fn config_view(
    state: &LibrarySyncState,
    store: &dyn crate::sync::SecretStore,
) -> AppResult<SyncConfigView> {
    Ok(SyncConfigView {
        endpoint: state.endpoint.clone(),
        bucket: state.bucket.clone(),
        region: state.region.clone(),
        encrypt: state.encrypt,
        prefix: PREFIX.to_string(),
        interval_minutes: state.interval_minutes,
        has_access_key_id: secret_present(store, ACCESS_KEY_ID_KEY)?,
        has_secret_access_key: secret_present(store, SECRET_ACCESS_KEY_KEY)?,
        has_password: secret_present(store, PASSWORD_KEY)?,
    })
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySyncConfigInput {
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub encrypt: Option<bool>,
    pub interval_minutes: Option<u32>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub password: Option<String>,
    pub clear_password: Option<bool>,
}

#[derive(Default)]
struct DirectSyncConfigOptions {
    endpoint: Option<String>,
    bucket: Option<String>,
    region: Option<String>,
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    encrypt: Option<bool>,
    password: Option<String>,
    clear_password: bool,
    interval_minutes: Option<u32>,
}

impl DirectSyncConfigOptions {
    fn modifies_anything(&self) -> bool {
        self.endpoint.is_some()
            || self.bucket.is_some()
            || self.region.is_some()
            || self.access_key_id.is_some()
            || self.secret_access_key.is_some()
            || self.encrypt.is_some()
            || self.password.is_some()
            || self.clear_password
            || self.interval_minutes.is_some()
    }
}

fn configure_library_sync_values(
    loc: &LegacyLocations,
    options: DirectSyncConfigOptions,
) -> AppResult<SyncConfigView> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let store = crate::sync::secrets::default_secret_store();
    let mut state = load_state(loc)?.unwrap_or_default();
    if !options.modifies_anything() {
        return config_view(&state, store.as_ref());
    }

    if options.clear_password && options.password.is_some() {
        return Err(AppError::Message(
            "--clear-password 不能同时指定 --password-env，未做任何改动".to_string(),
        ));
    }
    if let Some(endpoint) = &options.endpoint {
        if !valid_endpoint(endpoint) {
            return Err(AppError::Message(
                "endpoint 只接受 http:// 或 https:// 地址，未做任何改动".to_string(),
            ));
        }
    }
    if let Some(bucket) = &options.bucket {
        if bucket.trim().is_empty() {
            return Err(AppError::Message(
                "bucket 不能为空，未做任何改动".to_string(),
            ));
        }
    }
    if let Some(region) = &options.region {
        if region.trim().is_empty() {
            return Err(AppError::Message(
                "region 不能为空，未做任何改动".to_string(),
            ));
        }
    }
    if let Some(interval) = options.interval_minutes {
        if interval > 1440 {
            return Err(AppError::Message(
                "intervalMinutes 只接受 0..=1440（0 为关闭），未做任何改动".to_string(),
            ));
        }
    }

    let access_key = options.access_key_id;
    let secret_key = options.secret_access_key;
    let password = options.password;

    let endpoint = options.endpoint.clone().or(state.endpoint.clone());
    let bucket = options.bucket.clone().or(state.bucket.clone());
    let region = options
        .region
        .clone()
        .unwrap_or_else(|| state.region.clone());
    let encrypt = options.encrypt.unwrap_or(state.encrypt);
    let has_password_after = if options.clear_password {
        false
    } else if password.is_some() {
        true
    } else {
        secret_present(store.as_ref(), PASSWORD_KEY)?
    };
    if options.clear_password && encrypt {
        return Err(AppError::Message(
            "加密仍开启时不能删除口令，未做任何改动".to_string(),
        ));
    }
    if encrypt && !has_password_after {
        return Err(AppError::Message(
            "--encrypt on 需要已有或本次提供口令，未做任何改动".to_string(),
        ));
    }

    if let Some(value) = access_key {
        store.set(ACCESS_KEY_ID_KEY, &value)?;
    }
    if let Some(value) = secret_key {
        store.set(SECRET_ACCESS_KEY_KEY, &value)?;
    }
    if let Some(value) = password {
        store.set(PASSWORD_KEY, &value)?;
    }
    if options.clear_password {
        store.delete(PASSWORD_KEY)?;
    }

    // 等进行中的同步写完再读一次：否则会互相覆盖对方写入的内容。
    let _lock_file = lock_library_sync(loc)?;
    state = load_state(loc)?.unwrap_or(state);
    state.endpoint = endpoint.map(|value| value.trim_end_matches('/').to_string());
    state.bucket = bucket.map(|value| value.trim().to_string());
    state.region = if region.trim().is_empty() {
        "us-east-1".to_string()
    } else {
        region.trim().to_string()
    };
    state.encrypt = encrypt;
    if let Some(interval) = options.interval_minutes {
        state.interval_minutes = interval;
    }
    save_state(loc, &state)?;
    config_view(&state, store.as_ref())
}

#[cfg_attr(test, allow(dead_code))]
fn nonempty_input(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

/// 桌面设置页直接以表单值保存配置；机密只进机密存储，返回值只含 has* 布尔位。
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn save_library_sync_config(
    loc: &LegacyLocations,
    input: LibrarySyncConfigInput,
) -> AppResult<SyncConfigView> {
    configure_library_sync_values(
        loc,
        DirectSyncConfigOptions {
            endpoint: nonempty_input(input.endpoint),
            bucket: nonempty_input(input.bucket),
            region: nonempty_input(input.region),
            access_key_id: nonempty_input(input.access_key_id),
            secret_access_key: nonempty_input(input.secret_access_key),
            encrypt: input.encrypt,
            password: nonempty_input(input.password),
            clear_password: input.clear_password.unwrap_or(false),
            interval_minutes: input.interval_minutes,
        },
    )
}

pub(crate) fn configure_library_sync(
    loc: &LegacyLocations,
    options: &SyncConfigOptions,
) -> AppResult<SyncConfigView> {
    if !options.modifies_anything() {
        return configure_library_sync_values(loc, DirectSyncConfigOptions::default());
    }
    if options.clear_password && options.password_env.is_some() {
        return Err(AppError::Message(
            "--clear-password 不能同时指定 --password-env，未做任何改动".to_string(),
        ));
    }
    let access_key = options
        .access_key_id_env
        .as_deref()
        .map(env_value)
        .transpose()?;
    let secret_key = options
        .secret_access_key_env
        .as_deref()
        .map(env_value)
        .transpose()?;
    let password = options.password_env.as_deref().map(env_value).transpose()?;
    configure_library_sync_values(
        loc,
        DirectSyncConfigOptions {
            endpoint: options.endpoint.clone(),
            bucket: options.bucket.clone(),
            region: options.region.clone(),
            access_key_id: access_key,
            secret_access_key: secret_key,
            encrypt: options.encrypt,
            password,
            clear_password: options.clear_password,
            interval_minutes: options.interval_minutes,
        },
    )
}

pub(crate) struct ResolvedConfig {
    pub(crate) endpoint: String,
    pub(crate) bucket: String,
    pub(crate) region: String,
    pub(crate) access_key_id: String,
    pub(crate) secret_access_key: String,
    pub(crate) password: Option<String>,
}

impl ResolvedConfig {
    /// 用于脱敏报错信息的已知机密值：由已解析的配置派生，不再重复读取钥匙串。
    fn secret_values(&self) -> Vec<String> {
        let mut values = vec![self.access_key_id.clone(), self.secret_access_key.clone()];
        if let Some(password) = &self.password {
            values.push(password.clone());
        }
        values
    }
}

fn connection_check(status: &str, message: impl Into<String>) -> ConnectionCheck {
    ConnectionCheck {
        status: status.to_string(),
        message: message.into(),
    }
}

fn skipped_check(reason: &str) -> ConnectionCheck {
    connection_check("skipped", format!("因{reason}未执行"))
}

fn parse_s3_error(text: &str) -> (bool, Option<u16>, Option<String>) {
    if text.starts_with("S3 请求失败:") {
        return (true, None, None);
    }
    let Some(rest) = text.strip_prefix("S3 返回 ") else {
        return (false, None, None);
    };
    let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    let status = digits.parse::<u16>().ok();
    let code = text.find("<Code>").and_then(|start| {
        let code_start = start + "<Code>".len();
        text[code_start..]
            .find("</Code>")
            .map(|end| text[code_start..code_start + end].to_string())
    });
    (false, status, code)
}

fn s3_code_or_unknown(code: Option<&str>) -> &str {
    code.unwrap_or("Unknown")
}

/// 用已保存配置或表单覆盖值测试地址、凭据与桶权限；不保存任何输入。
pub(crate) fn test_connection(
    loc: &LegacyLocations,
    input_override: Option<&ConnectionInput>,
) -> AppResult<ConnectionReport> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let state = load_state(loc)?.unwrap_or_default();
    let store = crate::sync::secrets::default_secret_store();
    let saved_access_key = store.get(ACCESS_KEY_ID_KEY)?;
    let saved_secret_key = store.get(SECRET_ACCESS_KEY_KEY)?;

    let endpoint = input_override
        .map(|input| input.endpoint.trim().trim_end_matches('/').to_string())
        .or_else(|| state.endpoint.clone())
        .unwrap_or_default();
    let bucket = input_override
        .map(|input| input.bucket.trim().to_string())
        .or_else(|| state.bucket.clone())
        .unwrap_or_default();
    let region = input_override
        .and_then(|input| input.region.clone())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| state.region.clone());
    let access_key_id = input_override
        .and_then(|input| input.access_key_id.clone())
        .filter(|value| !value.is_empty())
        .or(saved_access_key)
        .unwrap_or_default();
    let secret_access_key = input_override
        .and_then(|input| input.secret_access_key.clone())
        .filter(|value| !value.is_empty())
        .or(saved_secret_key)
        .unwrap_or_default();

    if endpoint.is_empty() || bucket.is_empty() {
        return Err(AppError::Message(
            "新版同步未配置：缺少 endpoint 或 bucket".to_string(),
        ));
    }

    let secrets = [access_key_id.as_str(), secret_access_key.as_str()];
    let finish =
        |address: ConnectionCheck, credentials: ConnectionCheck, bucket_check: ConnectionCheck| {
            let ok =
                address.status == "ok" && credentials.status == "ok" && bucket_check.status == "ok";
            ConnectionReport {
                ok,
                endpoint: endpoint.clone(),
                bucket: bucket.clone(),
                checks: ConnectionChecks {
                    address,
                    credentials,
                    bucket: bucket_check,
                },
            }
        };

    if access_key_id.is_empty() || secret_access_key.is_empty() {
        return Ok(finish(
            skipped_check("凭据检查"),
            connection_check("failed", "未保存访问密钥/私有访问密钥"),
            skipped_check("凭据检查"),
        ));
    }
    if !valid_endpoint(&endpoint) {
        return Ok(finish(
            connection_check("failed", "地址格式无效：只接受 http:// 或 https:// 地址"),
            skipped_check("地址检查"),
            skipped_check("地址检查"),
        ));
    }

    let transport = S3Transport::new(
        &endpoint,
        &bucket,
        &region,
        &access_key_id,
        &secret_access_key,
    )?;
    match transport.list(PREFIX) {
        Ok(_) => {
            let probe_key = format!("{PREFIX}{PROBE_DIR}{}", uuid::Uuid::new_v4().simple());
            match transport
                .put(&probe_key, b"")
                .and_then(|()| transport.delete(&probe_key))
            {
                Ok(()) => Ok(finish(
                    connection_check("ok", "地址连接正常"),
                    connection_check("ok", "凭据有效"),
                    connection_check("ok", "桶存在且具有读写权限"),
                )),
                Err(error) => {
                    let raw = error.to_string();
                    let (_, status, code) = parse_s3_error(&raw);
                    let text = redact_external(&raw, &secrets);
                    let detail = match (status, code.as_deref()) {
                        (Some(status), Some(code)) => format!("S3 返回 {status}（{code}）"),
                        (Some(status), None) => format!("S3 返回 {status}"),
                        _ => text.clone(),
                    };
                    Ok(finish(
                        connection_check("ok", "地址连接正常"),
                        connection_check("ok", "凭据有效"),
                        connection_check(
                            "failed",
                            format!("对桶 {bucket} 没有写入权限（{detail}）"),
                        ),
                    ))
                }
            }
        }
        Err(error) => {
            let raw = error.to_string();
            let (transport_error, status, code) = parse_s3_error(&raw);
            let text = redact_external(&raw, &secrets);
            if transport_error || status.is_none() {
                return Ok(finish(
                    connection_check("failed", format!("无法连接到 {endpoint}：{text}")),
                    skipped_check("地址检查"),
                    skipped_check("地址检查"),
                ));
            }
            let code_text = s3_code_or_unknown(code.as_deref()).to_string();
            let credential_codes = [
                "InvalidAccessKeyId",
                "SignatureDoesNotMatch",
                "NotSignedUp",
                "InvalidClientTokenId",
                "AuthorizationHeaderMalformed",
                "InvalidToken",
                "ExpiredToken",
            ];
            if status == Some(403) && credential_codes.contains(&code_text.as_str()) {
                return Ok(finish(
                    connection_check("ok", "地址连接正常"),
                    connection_check("failed", format!("凭据无效（{code_text}）")),
                    skipped_check("凭据检查"),
                ));
            }
            let bucket_message = if status == Some(404) && code_text == "NoSuchBucket" {
                format!("桶 {bucket} 不存在")
            } else if status == Some(403)
                && matches!(code_text.as_str(), "AccessDenied" | "AllAccessDisabled")
            {
                format!("无权访问桶 {bucket}（{code_text}）")
            } else {
                format!(
                    "桶检查失败：S3 返回 {}（{}）",
                    status.expect("status 已校验"),
                    code_text
                )
            };
            Ok(finish(
                connection_check("ok", "地址连接正常"),
                connection_check("ok", "凭据有效"),
                connection_check("failed", bucket_message),
            ))
        }
    }
}

pub(crate) fn resolve_config(state: &LibrarySyncState) -> AppResult<ResolvedConfig> {
    let store = crate::sync::secrets::default_secret_store();
    resolve_config_with(store.as_ref(), state)
}

/// 与 `resolve_config` 相同，但由调用方指定机密存储（同一把 key 在一次同步里只读一次）。
fn resolve_config_with(
    store: &dyn crate::sync::SecretStore,
    state: &LibrarySyncState,
) -> AppResult<ResolvedConfig> {
    let endpoint = state.endpoint.clone();
    let bucket = state.bucket.clone();
    let access_key_id = store.get(ACCESS_KEY_ID_KEY)?;
    let secret_access_key = store.get(SECRET_ACCESS_KEY_KEY)?;
    let password = store.get(PASSWORD_KEY)?;
    let mut missing = Vec::new();
    if endpoint.as_deref().is_none_or(str::is_empty) {
        missing.push("endpoint");
    }
    if bucket.as_deref().is_none_or(str::is_empty) {
        missing.push("bucket");
    }
    if access_key_id.as_deref().is_none_or(str::is_empty) {
        missing.push("访问密钥");
    }
    if secret_access_key.as_deref().is_none_or(str::is_empty) {
        missing.push("私有访问密钥");
    }
    if state.encrypt && password.as_deref().is_none_or(str::is_empty) {
        missing.push("加密口令");
    }
    if !missing.is_empty() {
        return Err(AppError::Message(format!(
            "新版同步未配置：缺少 {}",
            missing.join("、")
        )));
    }
    Ok(ResolvedConfig {
        endpoint: endpoint.expect("endpoint 已校验"),
        bucket: bucket.expect("bucket 已校验"),
        region: state.region.clone(),
        access_key_id: access_key_id.expect("访问密钥已校验"),
        secret_access_key: secret_access_key.expect("私有访问密钥已校验"),
        password,
    })
}

pub(crate) fn redact_external(text: &str, secrets: &[&str]) -> String {
    let mut redacted = text.to_string();
    for secret in secrets {
        if secret.len() >= 4 {
            redacted = redacted.replace(secret, "***");
        }
    }
    let Some(code_start) = redacted.find("<Code>") else {
        return redacted;
    };
    let Some(code_end) = redacted[code_start + 6..]
        .find("</Code>")
        .map(|index| code_start + 6 + index)
    else {
        return redacted;
    };
    let code = redacted[code_start + 6..code_end].to_string();
    let Some(error_start) = redacted.find("S3 返回 ") else {
        return redacted;
    };
    let status_start = error_start + "S3 返回 ".len();
    let status_end = redacted[status_start..]
        .find(|ch: char| !ch.is_ascii_digit())
        .map(|index| status_start + index);
    let Some(status_end) = status_end else {
        return redacted;
    };
    let status = redacted[status_start..status_end].to_string();
    format!("{}S3 返回 {status}（{code}）", &redacted[..error_start])
}

fn revision_hex(revision: &str) -> Option<&str> {
    let hex = revision.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit())).then_some(hex)
}

/// 清理确认：读取全部设备清单，删除没有任何清单引用的修订对象（DESIGN §7）。
/// 未配置同步、远端无 format、任一清单不可读/解密/解析失败或传输出错时保留对象（返回 0 或已删数）。
pub(crate) fn purge_remote_objects(loc: &LegacyLocations, revisions: &[String]) -> usize {
    let Ok(Some(state)) = load_state(loc) else {
        return 0;
    };
    let Ok(resolved) = resolve_config(&state) else {
        return 0;
    };
    let Ok(access) = open_remote_access(&state, &resolved, false) else {
        return 0;
    };
    if !access.has_format {
        return 0;
    }
    let transport = &access.transport;
    let crypto = access.crypto.as_ref();
    let encrypted = crypto.is_some();
    let Ok(keys) = transport.list(DEVICES_PREFIX) else {
        return 0;
    };
    let mut referenced = std::collections::BTreeSet::new();
    for key in keys {
        if encrypted != key.ends_with(".bin") {
            continue;
        }
        if !encrypted && !key.ends_with(".json") {
            continue;
        }
        let Ok(Some(bytes)) = transport.get(&key) else {
            return 0;
        };
        let manifest_bytes = match crypto {
            Some(crypto) => {
                let Some(device_id) = key
                    .strip_prefix(DEVICES_PREFIX)
                    .and_then(|name| name.strip_suffix(".bin"))
                else {
                    continue;
                };
                match crypto.decrypt(&bytes, &format!("device:{device_id}")) {
                    Ok(bytes) => bytes,
                    Err(_) => return 0,
                }
            }
            None => bytes,
        };
        let Ok(manifest) = serde_json::from_slice::<DeviceManifest>(&manifest_bytes) else {
            return 0;
        };
        if manifest.format_version != 1 {
            return 0;
        }
        for entry in manifest.entries {
            referenced.insert(entry.revision);
        }
    }
    let mut removed = 0;
    for revision in revisions {
        if referenced.contains(revision) {
            continue;
        }
        let Ok(Some(key)) = revision_object_key(revision, crypto) else {
            continue;
        };
        if transport.delete(&key).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(crate) fn revision_object_key(
    revision: &str,
    crypto: Option<&Crypto>,
) -> AppResult<Option<String>> {
    let Some(hex) = revision_hex(revision) else {
        return Ok(None);
    };
    let Some(crypto) = crypto else {
        return Ok(Some(format!("{REVISIONS_PREFIX}{hex}.zip")));
    };
    let encrypted_name = crypto.encrypt(revision.as_bytes(), &format!("name:{revision}"))?;
    Ok(Some(format!(
        "{REVISIONS_PREFIX}{}.bin",
        crate::sync::sha256_hex(&encrypted_name)
    )))
}

fn revision_from_object_key(key: &str) -> Option<String> {
    let name = key.strip_prefix(REVISIONS_PREFIX)?;
    let hex = name.strip_suffix(".zip")?;
    (hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit()))
        .then(|| format!("sha256:{hex}"))
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub(crate) fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index < bytes.len() {
        let hi = (bytes[index] as char).to_digit(16)?;
        let lo = (bytes[index + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
        index += 2;
    }
    Some(out)
}

fn revision_has_symlink(content: &Path) -> AppResult<bool> {
    for entry in WalkDir::new(content).follow_links(false) {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        if entry.file_type().is_symlink() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn pack_revision_content(content: &Path) -> AppResult<Vec<u8>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(content).follow_links(false) {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        if entry.file_type().is_file() {
            let relative = entry
                .path()
                .strip_prefix(content)
                .map_err(|error| AppError::Message(error.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            files.push((relative, entry.path().to_path_buf()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let timestamp = DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0)
        .map_err(|error| AppError::Message(format!("zip 时间戳无效：{error}")))?;
    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);
    for (relative, path) in files {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(timestamp)
            .unix_permissions(0o644);
        writer.start_file(relative, options)?;
        writer.write_all(&fs::read(path)?)?;
    }
    Ok(writer.finish()?.into_inner())
}

fn sanitize_source_url(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    let remote_scheme = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("ssh://")
        || lower.starts_with("git://");
    if remote_scheme {
        let Some(scheme_end) = url.find("://") else {
            return None;
        };
        let authority_start = scheme_end + 3;
        let authority_end = url[authority_start..]
            .find(|ch| matches!(ch, '/' | '?' | '#'))
            .map(|index| authority_start + index)
            .unwrap_or(url.len());
        let authority = &url[authority_start..authority_end];
        let path_end = url[authority_end..]
            .find(|ch| matches!(ch, '?' | '#'))
            .map(|index| authority_end + index)
            .unwrap_or(url.len());
        let without_query = &url[..path_end];
        if let Some((userinfo, host)) = authority.split_once('@') {
            let user = userinfo.split(':').next().unwrap_or_default();
            let rewritten_authority = if user.is_empty() {
                host.to_string()
            } else {
                format!("{user}@{host}")
            };
            return Some(format!(
                "{}{}{}",
                &url[..authority_start],
                rewritten_authority,
                &without_query[authority_end..]
            ));
        }
        return Some(without_query.to_string());
    }
    let scp_like = !url.starts_with('/')
        && !url.contains("://")
        && !url.contains('\\')
        && url.as_bytes().get(1) != Some(&b':')
        && url
            .find('@')
            .and_then(|at| url[at + 1..].find(':').map(|colon| at + 1 + colon))
            .is_some();
    if scp_like {
        return Some(url.to_string());
    }
    None
}

fn sanitize_origin(origin: &LibraryOrigin) -> Option<LibraryOrigin> {
    let source = origin.source.clone().and_then(|mut source| {
        sanitize_source_url(&source.source_url).map(|url| {
            source.source_url = url;
            source
        })
    });
    if origin.legacy_dir.is_none() && source.is_none() {
        return None;
    }
    Some(LibraryOrigin {
        legacy_dir: origin.legacy_dir.clone(),
        source,
        folder: None,
        archive: None,
        derived_from: None,
    })
}

fn placement_has_revision(index: &LibraryIndex, entry: &DeviceManifestEntry) -> bool {
    let normalized = crate::util::normalize_title(&entry.skill);
    index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        .and_then(|skill| {
            skill
                .variants
                .iter()
                .find(|variant| variant.name == entry.variant)
        })
        .and_then(|variant| {
            variant
                .versions
                .iter()
                .find(|version| version.version == entry.version)
        })
        .is_some_and(|version| {
            version
                .revisions
                .iter()
                .any(|revision| revision.revision == entry.revision)
        })
}

fn skill_has_any_revision(skill: &LibrarySkill, revisions: &BTreeSet<String>) -> bool {
    skill.variants.iter().any(|variant| {
        variant.versions.iter().any(|version| {
            version
                .revisions
                .iter()
                .any(|revision| revisions.contains(&revision.revision))
        })
    })
}

fn blocked_same_name_skills(
    index: &LibraryIndex,
    entries: &[DeviceManifestEntry],
) -> BTreeMap<String, String> {
    let mut remote_revisions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in entries {
        remote_revisions
            .entry(crate::util::normalize_title(&entry.skill))
            .or_default()
            .insert(entry.revision.clone());
    }
    let mut blocked = BTreeMap::new();
    for (normalized, revisions) in remote_revisions {
        if let Some(local) = index
            .skills
            .iter()
            .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        {
            if !skill_has_any_revision(local, &revisions) {
                blocked.insert(normalized, local.name.clone());
            }
        }
    }
    blocked
}

fn upsert_remote_entry(index: &mut LibraryIndex, entry: &DeviceManifestEntry) {
    let normalized = crate::util::normalize_title(&entry.skill);
    let skill_position = match index
        .skills
        .iter()
        .position(|skill| crate::util::normalize_title(&skill.name) == normalized)
    {
        Some(position) => position,
        None => {
            index.skills.push(LibrarySkill {
                name: entry.skill.clone(),
                categories: Vec::new(),
                variants: Vec::new(),
            });
            index.skills.len() - 1
        }
    };
    let skill = &mut index.skills[skill_position];
    if !skill
        .variants
        .iter()
        .any(|variant| variant.name == entry.variant)
    {
        skill.variants.push(LibraryVariant {
            name: entry.variant.clone(),
            targets: Vec::new(),
            recommended: None,
            versions: Vec::new(),
        });
    }
    let variant = skill
        .variants
        .iter_mut()
        .find(|variant| variant.name == entry.variant)
        .expect("变体刚创建");
    if !variant
        .versions
        .iter()
        .any(|version| version.version == entry.version)
    {
        variant.versions.push(LibraryVersion {
            version: entry.version.clone(),
            version_inferred: entry.version_inferred,
            revisions: Vec::new(),
        });
    }
    let version = variant
        .versions
        .iter_mut()
        .find(|version| version.version == entry.version)
        .expect("版本刚创建");
    if !version
        .revisions
        .iter()
        .any(|revision| revision.revision == entry.revision)
    {
        version.revisions.push(LibraryRevision {
            revision: entry.revision.clone(),
            imported_at: entry.imported_at.clone(),
            origins: entry.origins.clone(),
        });
    }
}

fn install_revision(
    loc: &LegacyLocations,
    transport: &S3Transport,
    revision: &str,
    crypto: Option<&Crypto>,
) -> AppResult<()> {
    if revision_integrity(loc, revision) == RevisionIntegrity::Ok {
        return Ok(());
    }
    let Some(hex) = revision_hex(revision) else {
        return Err(AppError::Message(format!("修订指纹格式无效：{revision}")));
    };
    let Some(key) = revision_object_key(revision, crypto)? else {
        return Err(AppError::Message(format!("修订指纹格式无效：{revision}")));
    };
    let bytes = transport
        .get(&key)?
        .ok_or_else(|| AppError::Message(format!("远端缺少修订对象：{revision}")))?;
    let bytes = match crypto {
        Some(crypto) => crypto.decrypt(&bytes, revision)?,
        None => bytes,
    };
    let library = loc.data_dir.join("library");
    let id = uuid::Uuid::new_v4().simple().to_string();
    let staging_root = library.join(".staging").join(format!("sync-{}", &id[..8]));
    let unpacked = staging_root.join("unpacked");
    let staging_revision = staging_root.join("rev");
    let target = library.join("revisions").join(hex);
    let result = (|| -> AppResult<()> {
        crate::sync::unpack_zip_to_dir(&bytes, &unpacked)?;
        copy_revision(&unpacked, &staging_revision, revision)?;
        let copied = revision_fingerprint(&staging_revision.join("content"))?;
        if copied != revision {
            return Err(AppError::Message("远端修订内容指纹不一致".to_string()));
        }
        if target.exists() {
            if revision_integrity(loc, revision) == RevisionIntegrity::Ok {
                return Ok(());
            }
            return Err(AppError::Message(
                "本机已有同名但不完整的修订目录，拒绝覆盖".to_string(),
            ));
        }
        fs::create_dir_all(library.join("revisions"))?;
        // 先保护再提交；保护失败不影响拉取，下次启动重试。
        let _ = crate::revision_guard::protect_revision(&staging_revision);
        fs::rename(&staging_revision, &target)?;
        Ok(())
    })();
    let _ = crate::revision_guard::remove_tree(&staging_root);
    result
}

/// 读取全部设备清单；读不懂的记入 `skipped`。
fn read_device_manifests(
    transport: &S3Transport,
    report: &mut SyncReport,
    crypto: Option<&Crypto>,
) -> AppResult<Vec<DeviceManifest>> {
    let mut manifests = Vec::new();
    for key in transport.list(DEVICES_PREFIX)? {
        let encrypted = crypto.is_some();
        if encrypted != key.ends_with(".bin") {
            continue;
        }
        if !encrypted && !key.ends_with(".json") {
            continue;
        }
        let Some(bytes) = transport.get(&key)? else {
            continue;
        };
        let manifest_bytes = match crypto {
            Some(crypto) => {
                let Some(device_id) = key
                    .strip_prefix(DEVICES_PREFIX)
                    .and_then(|name| name.strip_suffix(".bin"))
                else {
                    continue;
                };
                match crypto.decrypt(&bytes, &format!("device:{device_id}")) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        report.skipped.push(SyncSkippedItem {
                            revision: String::new(),
                            skill: String::new(),
                            reason: format!("设备清单无法解密：{key}（{error}）"),
                        });
                        continue;
                    }
                }
            }
            None => bytes,
        };
        let manifest: DeviceManifest =
            match serde_json::from_slice::<DeviceManifest>(&manifest_bytes) {
                Ok(manifest) if manifest.format_version == 1 => manifest,
                _ => {
                    report.skipped.push(SyncSkippedItem {
                        revision: String::new(),
                        skill: String::new(),
                        reason: format!("设备清单无法解析：{key}"),
                    });
                    continue;
                }
            };
        manifests.push(manifest);
    }
    Ok(manifests)
}

/// 把设备清单里的条目并入索引；缺少的修订交给 `install`，本身不联网。
fn merge_remote_entries(
    loc: &LegacyLocations,
    manifests: &[DeviceManifest],
    index: &mut LibraryIndex,
    report: &mut SyncReport,
    mut install: impl FnMut(&str) -> Result<(), String>,
    meta_base: &BTreeMap<String, crate::library_sync_meta::MetaItem>,
    remote_documents: &[crate::library_sync_meta::MetaDocument],
    scratch: &mut crate::library_deletions::TombstoneScratch,
    next_base: &BTreeMap<String, crate::library_sync_meta::MetaItem>,
    decision_scratch: &mut crate::library_samename::DecisionScratch,
) -> (bool, Vec<SameNameConflict>) {
    let mut changed = false;
    let mut same_name_conflicts: Vec<SameNameConflict> = Vec::new();
    for manifest in manifests {
        let blocked_names = blocked_same_name_skills(index, &manifest.entries);
        let actives = crate::library_deletions::active_tombstones(loc, meta_base, index);
        // 同源判断：该设备的 X 条目里有修订与墓碑条目重合。
        let doc = remote_documents
            .iter()
            .find(|doc| doc.device_id == manifest.device_id);
        for tombstone in &actives {
            let normalized = &tombstone.normalized;
            let shares = manifest.entries.iter().any(|entry| {
                crate::util::normalize_title(&entry.skill) == *normalized
                    && tombstone.revisions.contains(&entry.revision)
            });
            if shares {
                scratch.note_lineage(normalized, &manifest.device_id, &manifest.updated_at);
            }
        }
        // 决定重新映射（DESIGN §4）：与决定 revisions 有交集的组整体映射到决定的位置。
        let decisions = crate::library_samename::decisions_in_base(next_base);
        let mut decision_coverage: Vec<(bool, BTreeSet<String>)> = Vec::new();
        for decision in &decisions {
            let mut skill_wide = false;
            let mut variants_covered = BTreeSet::new();
            for entry in &manifest.entries {
                if crate::util::normalize_title(&entry.skill) != decision.normalized {
                    continue;
                }
                if decision.revisions.contains(&entry.revision) {
                    skill_wide = true;
                    variants_covered.insert(entry.variant.clone());
                    decision_scratch.note_intersect(
                        &decision.normalized,
                        &manifest.device_id,
                        &decision.key,
                    );
                }
            }
            decision_coverage.push((skill_wide, variants_covered));
        }
        for mut entry in manifest.entries.iter().cloned() {
            entry.origins = entry.origins.iter().filter_map(sanitize_origin).collect();
            let normalized = crate::util::normalize_title(&entry.skill);
            // 决定映射的条目不受同名阻挡，照常安装。
            let mut remapped = false;
            for (position, decision) in decisions.iter().enumerate() {
                if decision.normalized != normalized {
                    continue;
                }
                let (skill_wide, variants_covered) = &decision_coverage[position];
                let covered = match decision.choice.as_str() {
                    "separate" => *skill_wide,
                    _ => variants_covered.contains(&entry.variant),
                };
                if !covered {
                    continue;
                }
                match decision.choice.as_str() {
                    "separate" => {
                        entry.skill = decision.name.clone();
                    }
                    _ => {
                        entry.variant = decision.name.clone();
                    }
                }
                remapped = true;
                break;
            }
            // 墓碑生效期间：已删除的修订静默跳过，不回灌；同源未确认设备的新增修订记入 addedEntries。
            if let Some(tombstone) = actives
                .iter()
                .find(|tombstone| tombstone.normalized == normalized)
            {
                if tombstone.revisions.contains(&entry.revision) {
                    continue;
                }
                let tkey = crate::library_deletions::tombstone_key(&normalized);
                let acknowledged = doc
                    .and_then(|doc| doc.items.get(&tkey))
                    .is_some_and(|item| {
                        crate::library_sync_meta::clock_covers(
                            &crate::library_sync_meta::normalized_clock(item),
                            &tombstone.base_clock,
                        )
                    });
                if !acknowledged && scratch.lineage(&normalized, &manifest.device_id) {
                    scratch.note_added(
                        &normalized,
                        &manifest.device_id,
                        &entry.variant,
                        &entry.version,
                        &entry.revision,
                        &manifest.updated_at,
                    );
                    continue;
                }
            }
            // 变体/版本墓碑覆盖的修订同样跳过（DESIGN §3 拉取过滤）。
            if crate::library_trash::revision_blocked(loc, &normalized, &entry.revision) {
                continue;
            }
            let blocked_name = if remapped {
                None
            } else {
                blocked_names.get(&normalized)
            };
            if let Some(local_name) = blocked_name {
                report.skipped.push(SyncSkippedItem {
                    revision: entry.revision.clone(),
                    skill: entry.skill.clone(),
                    reason: format!(
                        "本机已有同名 Skill「{local_name}」，与远端设备的同名项没有共同修订，未自动归并"
                    ),
                });
                let conflict_revision = SameNameConflictRevision {
                    revision: entry.revision.clone(),
                    variant: entry.variant.clone(),
                    version: entry.version.clone(),
                };
                if let Some(conflict) = same_name_conflicts.iter_mut().find(|conflict| {
                    conflict.device_id == manifest.device_id
                        && crate::util::normalize_title(&conflict.skill) == normalized
                }) {
                    conflict.revisions.push(conflict_revision);
                } else {
                    same_name_conflicts.push(SameNameConflict {
                        skill: entry.skill.clone(),
                        local_skill: local_name.clone(),
                        device_id: manifest.device_id.clone(),
                        revisions: vec![conflict_revision],
                        detected_at: chrono::Utc::now().to_rfc3339(),
                    });
                }
                continue;
            }
            if placement_has_revision(index, &entry) {
                continue;
            }
            match install(&entry.revision) {
                Ok(()) => {
                    upsert_remote_entry(index, &entry);
                    changed = true;
                    report.downloaded.push(SyncPlacement {
                        skill: entry.skill.clone(),
                        variant: entry.variant.clone(),
                        version: entry.version.clone(),
                        revision: entry.revision.clone(),
                    });
                }
                Err(reason) => report.skipped.push(SyncSkippedItem {
                    revision: entry.revision.clone(),
                    skill: entry.skill.clone(),
                    reason,
                }),
            }
        }
    }
    for conflict in same_name_conflicts.iter_mut() {
        conflict.revisions.sort_by(|a, b| {
            (&a.revision, &a.variant, &a.version).cmp(&(&b.revision, &b.variant, &b.version))
        });
        conflict.revisions.dedup_by(|a, b| {
            a.revision == b.revision && a.variant == b.variant && a.version == b.version
        });
    }
    (changed, same_name_conflicts)
}

pub(crate) fn sync_finding(finding: &crate::library_sync_scan::ScanFinding) -> SyncFinding {
    SyncFinding {
        rule: finding.rule.clone(),
        path: finding.path.clone(),
        line: finding.line,
        reason: finding.reason.clone(),
        excerpt: finding.excerpt.clone(),
    }
}

struct LocalPlacement {
    skill: String,
    variant: String,
    version: String,
    version_inferred: bool,
    revision: String,
    imported_at: String,
    origins: Vec<LibraryOrigin>,
}

fn local_placements(index: &LibraryIndex) -> Vec<LocalPlacement> {
    let mut placements = Vec::new();
    for skill in &index.skills {
        for variant in &skill.variants {
            for version in &variant.versions {
                for revision in &version.revisions {
                    placements.push(LocalPlacement {
                        skill: skill.name.clone(),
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
    }
    placements
}

fn push_local_entries(
    loc: &LegacyLocations,
    transport: &S3Transport,
    state: &LibrarySyncState,
    index: &LibraryIndex,
    report: &mut SyncReport,
    crypto: Option<&Crypto>,
) -> AppResult<(BTreeSet<String>, Vec<DeviceManifestEntry>)> {
    let mut remote_keys = transport
        .list(REVISIONS_PREFIX)?
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut remote_revisions = if crypto.is_none() {
        remote_keys
            .iter()
            .filter_map(|key| revision_from_object_key(key))
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let mut manifest_entries = Vec::new();
    let mut packed = BTreeMap::<String, Vec<u8>>::new();
    let mut scans = BTreeMap::new();

    for placement in local_placements(index) {
        if revision_integrity(loc, &placement.revision) != RevisionIntegrity::Ok {
            report.skipped.push(SyncSkippedItem {
                revision: placement.revision.clone(),
                skill: placement.skill.clone(),
                reason: "integrity".to_string(),
            });
            continue;
        }
        let Some(hex) = revision_hex(&placement.revision) else {
            report.skipped.push(SyncSkippedItem {
                revision: placement.revision.clone(),
                skill: placement.skill.clone(),
                reason: "invalidRevision".to_string(),
            });
            continue;
        };
        let content = loc
            .data_dir
            .join("library/revisions")
            .join(hex)
            .join("content");
        let key = revision_object_key(&placement.revision, crypto)?.expect("revision_hex 已校验");
        let already_remote = remote_keys.contains(&key);
        if !already_remote {
            if revision_has_symlink(&content)? {
                report.excluded.push(SyncExcludedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    reason: "symlink".to_string(),
                });
                continue;
            }
            if !scans.contains_key(&placement.revision) {
                let scan = crate::library_sync_scan::scan_revision_content(&content)?;
                scans.insert(placement.revision.clone(), scan);
            }
            let scan = scans.get(&placement.revision).expect("扫描结果刚写入");
            if let Some(hit) = scan.hard.first() {
                report.excluded.push(SyncExcludedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    reason: hit.rule.clone(),
                });
                continue;
            }
            let decision = state
                .decisions
                .get(&placement.revision)
                .map(|decision| decision.decision.as_str());
            if decision == Some("exclude") {
                report.excluded.push(SyncExcludedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    reason: "userExcluded".to_string(),
                });
                continue;
            }
            if !scan.soft.is_empty() && decision != Some("notSensitive") {
                report.blocked.push(SyncBlockedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    findings: scan.soft.iter().map(sync_finding).collect(),
                });
                continue;
            }
        }

        if !already_remote {
            let bytes = match packed.get(&placement.revision) {
                Some(bytes) => bytes.clone(),
                None => {
                    let bytes = pack_revision_content(&content)?;
                    packed.insert(placement.revision.clone(), bytes.clone());
                    bytes
                }
            };
            let bytes = match crypto {
                Some(crypto) => crypto.encrypt(&bytes, &placement.revision)?,
                None => bytes,
            };
            transport.put(&key, &bytes)?;
            remote_keys.insert(key);
            report.uploaded.push(SyncPlacement {
                skill: placement.skill.clone(),
                variant: placement.variant.clone(),
                version: placement.version.clone(),
                revision: placement.revision.clone(),
            });
        }
        remote_revisions.insert(placement.revision.clone());

        manifest_entries.push(DeviceManifestEntry {
            skill: placement.skill,
            variant: placement.variant,
            version: placement.version,
            version_inferred: placement.version_inferred,
            revision: placement.revision,
            imported_at: placement.imported_at,
            origins: placement
                .origins
                .iter()
                .filter_map(sanitize_origin)
                .collect(),
        });
    }

    Ok((remote_revisions, manifest_entries))
}

fn write_device_manifest(
    transport: &S3Transport,
    state: &LibrarySyncState,
    entries: Vec<DeviceManifestEntry>,
    crypto: Option<&Crypto>,
) -> AppResult<()> {
    let manifest = DeviceManifest {
        format_version: 1,
        device_id: state.device_id.clone(),
        updated_at: chrono::Utc::now().to_rfc3339(),
        entries,
    };
    let manifest_bytes = serde_json::to_string_pretty(&manifest)?.into_bytes();
    let (key, bytes) = match crypto {
        Some(crypto) => (
            format!("{DEVICES_PREFIX}{}.bin", state.device_id),
            crypto.encrypt_random_nonce(&manifest_bytes, &format!("device:{}", state.device_id))?,
        ),
        None => (
            format!("{DEVICES_PREFIX}{}.json", state.device_id),
            manifest_bytes,
        ),
    };
    transport.put(&key, &bytes)?;
    Ok(())
}

pub(crate) struct RemoteAccess {
    pub(crate) transport: S3Transport,
    pub(crate) encrypted: bool,
    pub(crate) crypto: Option<Crypto>,
    pub(crate) has_format: bool,
}

/// 按本机配置准备一份新的 format.json 内容。
fn new_remote_format(state: &LibrarySyncState, resolved: &ResolvedConfig) -> AppResult<Vec<u8>> {
    if !state.encrypt {
        return Ok(br#"{"formatVersion":1,"encryption":null}"#.to_vec());
    }
    let password = resolved.password.as_deref().expect("加密口令已校验");
    let salt = Crypto::generate_salt();
    let crypto = Crypto::from_password(password, &salt)?;
    let check = crypto.encrypt_random_nonce(FORMAT_CHECK, "format-check")?;
    let format = serde_json::json!({
        "formatVersion": 1,
        "encryption": {
            "cipher": "chacha20poly1305",
            "kdf": "argon2id",
            "salt": hex_encode(&salt),
            "check": hex_encode(&check),
        }
    });
    Ok(serde_json::to_vec(&format)?)
}

/// 读取远端 format.json 并按配置建立 Crypto；同步可初始化 format.json，清理只读时不初始化。
pub(crate) fn open_remote_access(
    state: &LibrarySyncState,
    resolved: &ResolvedConfig,
    create_format: bool,
) -> AppResult<RemoteAccess> {
    let transport = S3Transport::new(
        &resolved.endpoint,
        &resolved.bucket,
        &resolved.region,
        &resolved.access_key_id,
        &resolved.secret_access_key,
    )?;
    let mut remote_format = transport.get(FORMAT_KEY)?;
    if remote_format.is_none() && create_format {
        // 其他设备正在探测存储能力时会有短暂的探测对象，不算已有内容。
        let probes = format!("{PREFIX}{PROBE_DIR}");
        let empty = transport
            .list(PREFIX)?
            .iter()
            .all(|key| key.starts_with(&probes));
        remote_format = if empty {
            let format = new_remote_format(state, resolved)?;
            // 其他设备可能同时在初始化：一律以最终生效的内容为准，走下面的常规校验。
            Some(create_shared_object(&transport, FORMAT_KEY, &format)?)
        } else {
            // 目录在刚才读取之后才有内容：可能是另一台设备刚完成初始化，再读一次。
            transport.get(FORMAT_KEY)?
        };
        if remote_format.is_none() {
            return Err(AppError::Message(
                "远端新版目录缺少 format.json，拒绝写入".to_string(),
            ));
        }
    }
    let (encrypted, crypto, has_format) = match remote_format {
        None => (false, None, false),
        Some(bytes) => {
            let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
                AppError::Message(format!("远端新版 format.json 无法解析：{error}"))
            })?;
            if value.get("formatVersion").and_then(|item| item.as_u64()) != Some(1) {
                return Err(AppError::Message(
                    "远端新版 format.json 格式版本不受支持".to_string(),
                ));
            }
            let encryption = value.get("encryption");
            let remote_encrypted = !encryption.is_none_or(|encryption| encryption.is_null());
            if remote_encrypted {
                if !state.encrypt {
                    return Err(AppError::Message(
                        "远端新版目录已加密，请开启加密并填写与其他设备相同的口令".to_string(),
                    ));
                }
                let encryption = encryption.expect("已确认 encryption 存在");
                if encryption.get("cipher").and_then(|item| item.as_str())
                    != Some("chacha20poly1305")
                    || encryption.get("kdf").and_then(|item| item.as_str()) != Some("argon2id")
                {
                    return Err(AppError::Message(
                        "远端新版 format.json 加密方式不受支持".to_string(),
                    ));
                }
                let salt_hex = encryption
                    .get("salt")
                    .and_then(|item| item.as_str())
                    .ok_or_else(|| {
                        AppError::Message("远端新版 format.json 缺少加密 salt".to_string())
                    })?;
                let check_hex = encryption
                    .get("check")
                    .and_then(|item| item.as_str())
                    .ok_or_else(|| {
                        AppError::Message("远端新版 format.json 缺少加密 check".to_string())
                    })?;
                let salt = hex_decode(salt_hex).ok_or_else(|| {
                    AppError::Message("远端新版 format.json 加密 salt 无效".to_string())
                })?;
                let check = hex_decode(check_hex).ok_or_else(|| {
                    AppError::Message("远端新版 format.json 加密 check 无效".to_string())
                })?;
                let password = resolved.password.as_deref().expect("加密口令已校验");
                let crypto = Crypto::from_password(password, &salt)?;
                let valid_check = crypto
                    .decrypt(&check, "format-check")
                    .is_ok_and(|decrypted| decrypted == FORMAT_CHECK);
                if !valid_check {
                    return Err(AppError::Message(
                        "口令不一致：本机口令与远端新版目录的加密口令不同，未读写任何远端内容"
                            .to_string(),
                    ));
                }
                (true, Some(crypto), true)
            } else {
                if state.encrypt {
                    return Err(AppError::Message(
                        "远端新版目录未加密；本机开启了加密，未做任何改动（切换加密方式暂不支持）"
                            .to_string(),
                    ));
                }
                (false, None, true)
            }
        }
    };
    Ok(RemoteAccess {
        transport,
        encrypted,
        crypto,
        has_format,
    })
}

fn sync_inner(
    loc: &LegacyLocations,
    state: &mut LibrarySyncState,
    resolved: &ResolvedConfig,
) -> AppResult<(SyncReport, BTreeSet<String>, Vec<SameNameConflict>)> {
    let _history_scope = crate::library_history::enter_sync_scope();
    let remote = open_remote_access(state, resolved, true)?;
    let transport = remote.transport;
    let encrypted = remote.encrypted;
    let crypto = remote.crypto;

    let mut report = SyncReport {
        status: "ok".to_string(),
        prefix: PREFIX.to_string(),
        encrypted,
        uploaded: Vec::new(),
        downloaded: Vec::new(),
        blocked: Vec::new(),
        mcp_blocked: Vec::new(),
        excluded: Vec::new(),
        skipped: Vec::new(),
        metadata_applied: Vec::new(),
        metadata_deferred: Vec::new(),
        metadata_conflicts: Vec::new(),
    };
    let library = loc.data_dir.join("library");
    // DESIGN §5：先读全部远端 meta 文档，合并结构类条目（墓碑），再拉设备清单。
    let remote_documents = crate::library_sync_meta::read_remote_documents(
        &transport,
        &state.device_id,
        crypto.as_ref(),
    )?;
    let mut next_base = state.meta_base.clone();
    let mut publish = std::collections::BTreeMap::new();
    // 联网时不占维护锁，本机照常保存分类、入库；每次写回都取锁后重读索引再合并，不用联网前的旧索引。
    let gate = crate::change_gate::lock_for_sync(loc)?;
    let mut index = crate::library_revisions::read_index(loc)?;
    if crate::library_sync_meta::merge_structural_items(
        loc,
        &state.device_id,
        &state.meta_base,
        &mut index,
        &remote_documents,
        &mut next_base,
        &mut publish,
        &mut report,
    )? {
        crate::library_revisions::sort_index(&mut index);
        crate::library_revisions::write_index_atomic(&library, &index)?;
    }
    drop(gate);
    let manifests = read_device_manifests(&transport, &mut report, crypto.as_ref())?;
    // 先试合并一遍，只为找出并下载缺少的修订；正式合并在取锁重读之后，只用这里的下载结果。
    let mut installed = BTreeMap::new();
    merge_remote_entries(
        loc,
        &manifests,
        &mut index,
        &mut report.clone(),
        |revision| {
            let result = install_revision(loc, &transport, revision, crypto.as_ref())
                .map_err(|error| error.to_string());
            installed.insert(revision.to_string(), result.clone());
            result
        },
        &state.meta_base,
        &remote_documents,
        &mut Default::default(),
        &next_base,
        &mut Default::default(),
    );
    let mut tombstone_scratch = crate::library_deletions::TombstoneScratch::default();
    let mut decision_scratch = crate::library_samename::DecisionScratch::default();
    let gate = crate::change_gate::lock_for_sync(loc)?;
    let mut index = crate::library_revisions::read_index(loc)?;
    let (changed, same_name_conflicts) = merge_remote_entries(
        loc,
        &manifests,
        &mut index,
        &mut report,
        |revision| {
            installed
                .get(revision)
                .cloned()
                .unwrap_or_else(|| Err("下载期间本机资源库有改动，留到下次同步".to_string()))
        },
        &state.meta_base,
        &remote_documents,
        &mut tombstone_scratch,
        &next_base,
        &mut decision_scratch,
    );
    if changed {
        crate::library_revisions::sort_index(&mut index);
        crate::library_recommend::fill_missing_recommendations(&mut index);
        crate::library_revisions::write_index_atomic(&library, &index)?;
    }
    drop(gate);
    let (remote_revisions, manifest_entries) =
        push_local_entries(loc, &transport, state, &index, &mut report, crypto.as_ref())?;
    crate::library_sync_meta::sync_metadata(
        loc,
        &transport,
        state,
        &same_name_conflicts,
        &mut report,
        crypto.as_ref(),
        &remote_documents,
        &mut next_base,
        &mut publish,
        Some(&mut tombstone_scratch),
        &decision_scratch,
    )?;
    crate::library_deletions::synthesize_deleter_conflicts(
        loc,
        &next_base,
        &tombstone_scratch,
        &mut report,
    )?;
    crate::library_usage::publish_and_read(loc, &transport, state, crypto.as_ref())?;
    crate::library_history::publish_and_read_history(loc, &transport, state, crypto.as_ref())?;
    write_device_manifest(&transport, state, manifest_entries, crypto.as_ref())?;
    state.meta_base = next_base
        .into_iter()
        .filter(|(key, _)| crate::library_sync_meta::metadata_kind(key).is_some())
        .collect();
    if !report.blocked.is_empty() || !report.mcp_blocked.is_empty() {
        report.status = "needsReview".to_string();
    }
    Ok((report, remote_revisions, same_name_conflicts))
}

fn revision_content_path(loc: &LegacyLocations, revision: &str) -> Option<PathBuf> {
    revision_hex(revision).map(|hex| {
        loc.data_dir
            .join("library/revisions")
            .join(hex)
            .join("content")
    })
}

fn offline_review_items(
    loc: &LegacyLocations,
    state: &LibrarySyncState,
    index: &LibraryIndex,
    check: &Check,
) -> AppResult<(Vec<SyncBlockedItem>, Vec<SyncExcludedItem>)> {
    let remote = state.remote_revisions.iter().collect::<BTreeSet<_>>();
    let mut scans = BTreeMap::new();
    let mut pending = BTreeMap::<String, SyncBlockedItem>::new();
    let mut excluded = BTreeMap::<String, SyncExcludedItem>::new();
    for placement in local_placements(index) {
        if check.integrity(loc, &placement.revision) != RevisionIntegrity::Ok {
            continue;
        }
        let Some(content) = revision_content_path(loc, &placement.revision) else {
            continue;
        };
        if !scans.contains_key(&placement.revision) {
            scans.insert(placement.revision.clone(), check.scan(&content)?);
        }
        let scan = scans.get(&placement.revision).expect("扫描结果刚写入");
        let decision = state
            .decisions
            .get(&placement.revision)
            .map(|decision| decision.decision.as_str());
        if let Some(hit) = scan.hard.first() {
            excluded
                .entry(placement.revision.clone())
                .or_insert_with(|| SyncExcludedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    reason: hit.rule.clone(),
                });
            continue;
        }
        if decision == Some("exclude") {
            excluded
                .entry(placement.revision.clone())
                .or_insert_with(|| SyncExcludedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    reason: "userExcluded".to_string(),
                });
            continue;
        }
        if remote.contains(&placement.revision) {
            continue;
        }
        if !scan.soft.is_empty() && decision != Some("notSensitive") {
            pending
                .entry(placement.revision.clone())
                .or_insert_with(|| SyncBlockedItem {
                    revision: placement.revision.clone(),
                    skill: placement.skill.clone(),
                    variant: placement.variant.clone(),
                    version: placement.version.clone(),
                    findings: scan.soft.iter().map(sync_finding).collect(),
                });
        }
    }
    Ok((
        pending.into_values().collect(),
        excluded.into_values().collect(),
    ))
}

pub(crate) fn library_sync_status(loc: &LegacyLocations) -> AppResult<SyncStatusView> {
    let store = crate::sync::secrets::default_secret_store();
    library_sync_status_with_store(loc, store.as_ref())
}

/// 与 `library_sync_status` 相同，但由调用方指定机密存储。
/// 机密读取被拒/失败会按错误返回（不会谎报成「未配置」）；命中进程缓存时不再访问系统钥匙串。
fn library_sync_status_with_store(
    loc: &LegacyLocations,
    store: &dyn crate::sync::SecretStore,
) -> AppResult<SyncStatusView> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let state = load_state(loc)?.unwrap_or_default();
    let has_access_key_id = secret_present(store, ACCESS_KEY_ID_KEY)?;
    let has_secret_access_key = secret_present(store, SECRET_ACCESS_KEY_KEY)?;
    let has_password = secret_present(store, PASSWORD_KEY)?;
    let configured = state
        .endpoint
        .as_deref()
        .is_some_and(|value| !value.is_empty())
        && state
            .bucket
            .as_deref()
            .is_some_and(|value| !value.is_empty())
        && has_access_key_id
        && has_secret_access_key
        && (!state.encrypt || has_password);
    let index = crate::library_revisions::read_index(loc)?;
    let check = Check::shown();
    let (pending_review, excluded_revisions) = offline_review_items(loc, &state, &index, &check)?;
    // 只读合并持久队列与当前待上传集合：不写文件；未持久化的新项 enqueuedAt 为 null、attempts 0。
    // 未配置 endpoint/bucket 时不报告待补传（这些机器从未开启同步）。
    let endpoints_configured = state
        .endpoint
        .as_deref()
        .is_some_and(|value| !value.is_empty())
        && state
            .bucket
            .as_deref()
            .is_some_and(|value| !value.is_empty());
    let pending_uploads = if endpoints_configured {
        let pending = pending_upload_placements(loc, &state, &index, &check)?;
        let persisted = load_queue(loc)?
            .map(|queue| queue.items)
            .unwrap_or_default();
        merge_queue_items(persisted, &pending, |placement| {
            pending_upload_item(placement, None)
        })
    } else {
        Vec::new()
    };
    let pending_upload_count = pending_uploads.len();
    Ok(SyncStatusView {
        configured,
        endpoint: state.endpoint.clone(),
        bucket: state.bucket.clone(),
        region: state.region.clone(),
        encrypt: state.encrypt,
        prefix: PREFIX.to_string(),
        has_access_key_id,
        has_secret_access_key,
        has_password,
        device_id: state.device_id.clone(),
        interval_minutes: state.interval_minutes,
        last_run_at: state.last_run_at.clone(),
        last_error: state.last_error.clone(),
        last_result: state.last_result.clone(),
        pending_review,
        excluded_revisions,
        decisions: state
            .decisions
            .iter()
            .map(|(revision, decision)| SyncDecisionView {
                revision: revision.clone(),
                decision: decision.decision.clone(),
                decided_at: decision.decided_at.clone(),
            })
            .collect(),
        pending_upload_count,
        pending_uploads,
        same_name_conflict_count: state.same_name_conflicts.len(),
        same_name_conflicts: state.same_name_conflicts.clone(),
        metadata_conflict_count: state.metadata_conflicts.len(),
        metadata_conflicts: state.metadata_conflicts.clone(),
        library_deletions: crate::library_deletions::library_deletions_view(loc),
        mcp_decisions: state
            .mcp_decisions
            .iter()
            .map(|(server, decision)| McpDecisionView {
                server: server.clone(),
                decision: decision.decision.clone(),
                decided_at: decision.decided_at.clone(),
            })
            .collect(),
    })
}

fn resolve_decision_revision(index: &LibraryIndex, input: &str) -> AppResult<String> {
    let mut revisions = BTreeSet::new();
    for skill in &index.skills {
        for variant in &skill.variants {
            for version in &variant.versions {
                for revision in &version.revisions {
                    revisions.insert(revision.revision.clone());
                }
            }
        }
    }
    let matches = revisions
        .iter()
        .filter(|revision| {
            if input.starts_with("sha256:") {
                *revision == input
            } else if input.len() == 64 && input.chars().all(|ch| ch.is_ascii_hexdigit()) {
                revision.strip_prefix("sha256:") == Some(input)
            } else {
                input.len() >= 8
                    && input.chars().all(|ch| ch.is_ascii_hexdigit())
                    && revision
                        .strip_prefix("sha256:")
                        .is_some_and(|hex| hex.starts_with(input))
            }
        })
        .cloned()
        .collect::<Vec<_>>();
    match matches.len() {
        1 => Ok(matches[0].clone()),
        0 => Err(AppError::Message(format!("本机资源库中找不到修订 {input}"))),
        _ => Err(AppError::Message(format!(
            "修订前缀 {input} 不唯一，请输入更长前缀"
        ))),
    }
}

pub(crate) fn decide_library_sync(
    loc: &LegacyLocations,
    input: &str,
    exclude: bool,
    not_sensitive: bool,
) -> AppResult<SyncDecisionView> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    if exclude == not_sensitive {
        return Err(AppError::Message(
            "必须且只能指定 --exclude 或 --not-sensitive".to_string(),
        ));
    }
    let index = crate::library_revisions::read_index(loc)?;
    let revision = resolve_decision_revision(&index, input)?;
    let decision = if exclude { "exclude" } else { "notSensitive" };
    if not_sensitive {
        let content = revision_content_path(loc, &revision)
            .ok_or_else(|| AppError::Message(format!("修订指纹格式无效：{revision}")))?;
        let scan = crate::library_sync_scan::scan_revision_content(&content)?;
        if !scan.hard.is_empty() {
            return Err(AppError::Message(
                "该修订含环境变量文件/私钥，不能确认为非敏感；请从技能中移除后重新入库".to_string(),
            ));
        }
    }
    let _lock_file = lock_library_sync(loc)?;
    let mut state = load_state(loc)?.unwrap_or_default();
    let decided_at = chrono::Utc::now().to_rfc3339();
    state.decisions.insert(
        revision.clone(),
        SyncDecision {
            decision: decision.to_string(),
            decided_at: decided_at.clone(),
        },
    );
    save_state(loc, &state)?;
    Ok(SyncDecisionView {
        revision,
        decision: decision.to_string(),
        decided_at,
    })
}

/// library-sync-decide --mcp：仅支持 --not-sensitive；私钥硬规则不可确认；确认绑定配置内容哈希。
pub(crate) fn decide_mcp_not_sensitive(
    loc: &LegacyLocations,
    server: &str,
) -> AppResult<McpDecisionView> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let stored = crate::mcp_library::list_stored_servers(&loc.data_dir)?
        .into_iter()
        .find(|item| item.name.eq_ignore_ascii_case(server))
        .ok_or_else(|| AppError::Message(format!("资源库中没有 MCP 服务 {server}")))?;
    let value = crate::library_sync_meta::shareable_mcp_value(&stored);
    let (hard, _soft) = crate::library_sync_scan::scan_mcp_server_split(&value);
    if !hard.is_empty() {
        return Err(AppError::Message(
            "该服务配置含私钥块，不能确认为非敏感；请移除私钥后重新添加入库".to_string(),
        ));
    }
    let hash =
        crate::sync::sha256_hex(serde_json::to_string(&value).unwrap_or_default().as_bytes());
    let _lock_file = lock_library_sync(loc)?;
    let mut state = load_state(loc)?.unwrap_or_default();
    let decided_at = chrono::Utc::now().to_rfc3339();
    state.mcp_decisions.insert(
        stored.name.to_lowercase(),
        McpDecision {
            decision: "notSensitive".to_string(),
            value_hash: hash,
            decided_at: decided_at.clone(),
        },
    );
    save_state(loc, &state)?;
    Ok(McpDecisionView {
        server: stored.name,
        decision: "notSensitive".to_string(),
        decided_at,
    })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDecisionView {
    pub server: String,
    pub decision: String,
    pub decided_at: String,
}

pub(crate) struct PendingPlacement {
    pub(crate) revision: String,
    pub(crate) skill: String,
    pub(crate) variant: String,
    pub(crate) version: String,
}

/// 「待上传」判定与 push_local_entries 的上传条件一致：本机修订、完整性 Ok、指纹合法、
/// 不在 state.remote_revisions、无符号链接、无硬规则命中、用户未排除、（无软规则命中或已确认非敏感）。
/// 同一修订多处放置时取第一处。这里可沿显示缓存；push_local_entries 上传前仍会现场重验。
pub(crate) fn pending_upload_placements(
    loc: &LegacyLocations,
    state: &LibrarySyncState,
    index: &LibraryIndex,
    check: &Check,
) -> AppResult<Vec<PendingPlacement>> {
    let remote = state.remote_revisions.iter().collect::<BTreeSet<_>>();
    let mut scans = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for placement in local_placements(index) {
        if seen.contains(&placement.revision) || remote.contains(&placement.revision) {
            continue;
        }
        if check.integrity(loc, &placement.revision) != RevisionIntegrity::Ok {
            continue;
        }
        let Some(content) = revision_content_path(loc, &placement.revision) else {
            continue;
        };
        if revision_has_symlink(&content)? {
            continue;
        }
        if !scans.contains_key(&placement.revision) {
            scans.insert(placement.revision.clone(), check.scan(&content)?);
        }
        let scan = scans.get(&placement.revision).expect("扫描结果刚写入");
        if !scan.hard.is_empty() {
            continue;
        }
        let decision = state
            .decisions
            .get(&placement.revision)
            .map(|decision| decision.decision.as_str());
        if decision == Some("exclude") {
            continue;
        }
        if !scan.soft.is_empty() && decision != Some("notSensitive") {
            continue;
        }
        seen.insert(placement.revision.clone());
        out.push(PendingPlacement {
            revision: placement.revision.clone(),
            skill: placement.skill.clone(),
            variant: placement.variant.clone(),
            version: placement.version.clone(),
        });
    }
    Ok(out)
}

/// 合并持久项与当前待上传集合：保留仍在集合中的已有项，再按顺序追加新项。
fn merge_queue_items(
    persisted: Vec<PendingUploadItem>,
    pending: &[PendingPlacement],
    mut new_item: impl FnMut(&PendingPlacement) -> PendingUploadItem,
) -> Vec<PendingUploadItem> {
    let mut items: Vec<PendingUploadItem> = persisted
        .into_iter()
        .filter(|item| pending.iter().any(|p| p.revision == item.revision))
        .collect();
    for placement in pending {
        if items.iter().any(|item| item.revision == placement.revision) {
            continue;
        }
        items.push(new_item(placement));
    }
    items
}

fn pending_upload_item(
    placement: &PendingPlacement,
    enqueued_at: Option<String>,
) -> PendingUploadItem {
    PendingUploadItem {
        revision: placement.revision.clone(),
        skill: placement.skill.clone(),
        variant: placement.variant.clone(),
        version: placement.version.clone(),
        enqueued_at,
        attempts: 0,
        last_attempt_at: None,
        last_error: None,
    }
}

/// 刷新队列：保留仍在待上传集合中的已有项（保留 attempts/enqueuedAt/lastError），
/// 再按顺序追加新项。
fn refresh_queue_items(
    existing: Vec<PendingUploadItem>,
    pending: &[PendingPlacement],
) -> Vec<PendingUploadItem> {
    merge_queue_items(existing, pending, |placement| {
        pending_upload_item(placement, Some(chrono::Utc::now().to_rfc3339()))
    })
}

/// 读取当前资源库与 state，刷新并保存持久队列。
fn refresh_and_save_queue(loc: &LegacyLocations, state: &LibrarySyncState) -> AppResult<()> {
    let index = crate::library_revisions::read_index(loc)?;
    let pending = pending_upload_placements(loc, state, &index, &Check::shown())?;
    let existing = load_queue(loc)?
        .map(|queue| queue.items)
        .unwrap_or_default();
    let queue = SyncQueue {
        format_version: 1,
        items: refresh_queue_items(existing, &pending),
    };
    save_queue(loc, &queue)
}

/// watcher 事件使用的待补传数量：持久队列当前的项数。
pub(crate) fn persisted_pending_upload_count(loc: &LegacyLocations) -> usize {
    load_queue(loc)
        .ok()
        .flatten()
        .map(|queue| queue.items.len())
        .unwrap_or(0)
}

fn merge_same_name_conflicts(
    previous: &[SameNameConflict],
    current: Vec<SameNameConflict>,
) -> Vec<SameNameConflict> {
    current
        .into_iter()
        .map(|mut conflict| {
            if let Some(existing) = previous.iter().find(|existing| {
                crate::library_samename::same_name_id_of(existing)
                    == crate::library_samename::same_name_id_of(&conflict)
            }) {
                conflict.detected_at = existing.detected_at.clone();
            }
            conflict
        })
        .collect()
}

fn merge_metadata_conflicts(
    previous: &[MetadataConflict],
    current: Vec<MetadataConflict>,
) -> Vec<MetadataConflict> {
    current
        .into_iter()
        .map(|mut conflict| {
            if let Some(existing) = previous
                .iter()
                .find(|existing| existing.key == conflict.key)
            {
                conflict.detected_at = existing.detected_at.clone();
            }
            conflict
        })
        .collect()
}

/// 跨进程互斥锁：手动同步与冲突解决等待进行中的同步结束后串行执行；进程退出由系统释放锁。
pub(crate) fn lock_library_sync(loc: &LegacyLocations) -> AppResult<fs::File> {
    if let Some(lock_file) = try_lock_library_sync(loc)? {
        return Ok(lock_file);
    }
    let _waiting = crate::change_gate::mark_waiting_for_sync(loc)?;
    let lock_file = open_library_sync_lock(loc)?;
    lock_file.lock()?;
    Ok(lock_file)
}

/// 同一把锁的不等待版本；已被占用时返回 None。
pub(crate) fn try_lock_library_sync(loc: &LegacyLocations) -> AppResult<Option<fs::File>> {
    let lock_file = open_library_sync_lock(loc)?;
    match lock_file.try_lock() {
        Ok(()) => Ok(Some(lock_file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn open_library_sync_lock(loc: &LegacyLocations) -> AppResult<fs::File> {
    fs::create_dir_all(&loc.data_dir)?;
    Ok(fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .open(loc.data_dir.join("library-sync.lock"))?)
}

pub(crate) fn run_library_sync(loc: &LegacyLocations) -> AppResult<SyncReport> {
    let store = crate::sync::secrets::default_secret_store();
    run_library_sync_with_store(loc, store.as_ref())
}

/// 与 `run_library_sync` 相同，但由调用方指定机密存储。
/// 单次同步最多读 3 把钥匙（access-key-id、secret-access-key、password）各一次：
/// 脱敏用的机密值直接从解析结果派生，不再二次读取；读取失败时也不补读。
fn run_library_sync_with_store(
    loc: &LegacyLocations,
    store: &dyn crate::sync::SecretStore,
) -> AppResult<SyncReport> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    // 跨进程互斥：手动同步等待进行中的自动同步结束后串行执行；进程退出由系统释放锁。
    let _lock_file = lock_library_sync(loc)?;
    let mut state = load_state(loc)?.ok_or_else(|| {
        AppError::Message(
            "新版同步未配置：缺少 endpoint、bucket、访问密钥、私有访问密钥".to_string(),
        )
    })?;
    // 同步前刷新并保存队列：离线变更在此入队。
    refresh_and_save_queue(loc, &state)?;
    let resolved = resolve_config_with(store, &state);
    let secret_values = resolved
        .as_ref()
        .map(ResolvedConfig::secret_values)
        .unwrap_or_default();
    let result = resolved.and_then(|resolved| sync_inner(loc, &mut state, &resolved));
    let secret_refs = secret_values.iter().map(String::as_str).collect::<Vec<_>>();

    match result {
        Ok((mut report, remote_revisions, same_name_conflicts)) => {
            for skipped in &mut report.skipped {
                skipped.reason = redact_external(&skipped.reason, &secret_refs);
            }
            state.last_run_at = Some(chrono::Utc::now().to_rfc3339());
            state.last_error = None;
            state.remote_revisions = remote_revisions.into_iter().collect();
            let previous_metadata_conflicts = std::mem::take(&mut state.metadata_conflicts);
            state.metadata_conflicts =
                merge_metadata_conflicts(&previous_metadata_conflicts, report.metadata_conflicts);
            report.metadata_conflicts = state.metadata_conflicts.clone();
            state.last_result = serde_json::to_value(&report).ok();
            let previous_conflicts = std::mem::take(&mut state.same_name_conflicts);
            state.same_name_conflicts =
                merge_same_name_conflicts(&previous_conflicts, same_name_conflicts);
            save_state(loc, &state)?;
            // 成功后用新的 remote_revisions 刷新队列：已上传项移除，全部上传后队列为空。
            refresh_and_save_queue(loc, &state)?;
            Ok(report)
        }
        Err(error) => {
            let message = redact_external(&error.to_string(), &secret_refs);
            state.last_run_at = Some(chrono::Utc::now().to_rfc3339());
            state.last_error = Some(message.clone());
            let _ = save_state(loc, &state);
            // 失败：刷新后所有项 attempts+1、lastAttemptAt=now、lastError=已脱敏错误；不删除任何项。
            if let Ok(index) = crate::library_revisions::read_index(loc) {
                if let Ok(pending) = pending_upload_placements(loc, &state, &index, &Check::shown())
                {
                    let existing = load_queue(loc)
                        .ok()
                        .flatten()
                        .map(|queue| queue.items)
                        .unwrap_or_default();
                    let now = chrono::Utc::now().to_rfc3339();
                    let mut items = refresh_queue_items(existing, &pending);
                    for item in &mut items {
                        item.attempts += 1;
                        item.last_attempt_at = Some(now.clone());
                        item.last_error = Some(message.clone());
                    }
                    let _ = save_queue(
                        loc,
                        &SyncQueue {
                            format_version: 1,
                            items,
                        },
                    );
                }
            }
            Err(AppError::Message(message))
        }
    }
}

/// 当前配置的定时间隔（分钟）；未配置或缺失时按默认 15。
pub(crate) fn sync_interval_minutes(loc: &LegacyLocations) -> u32 {
    load_state(loc)
        .ok()
        .flatten()
        .map(|state| state.interval_minutes)
        .unwrap_or(15)
}

/// 新版同步是否已配置 endpoint 与 bucket（不校验凭据；凭据问题在同步时报错）。
pub(crate) fn sync_configured(loc: &LegacyLocations) -> bool {
    let Ok(Some(state)) = load_state(loc) else {
        return false;
    };
    state
        .endpoint
        .as_deref()
        .is_some_and(|value| !value.is_empty())
        && state
            .bucket
            .as_deref()
            .is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::sanitize_source_url;
    use super::*;
    use crate::sync::secrets::test_support::{store as cached_store, FakeBackend};
    use std::sync::{Arc, Mutex};

    #[test]
    fn sanitize_source_url_strips_password_and_query() {
        assert_eq!(
            sanitize_source_url("https://user:pass@example.com/repo.git?token=abc#frag"),
            Some("https://user@example.com/repo.git".to_string())
        );
        assert_eq!(
            sanitize_source_url("https://example.com/repo.git?token=abc"),
            Some("https://example.com/repo.git".to_string())
        );
    }

    #[test]
    fn sanitize_source_url_drops_local_paths() {
        assert_eq!(sanitize_source_url("file:///x"), None);
        assert_eq!(sanitize_source_url("/abs/path"), None);
        assert_eq!(sanitize_source_url("C:\\Users\\a@b:c"), None);
        assert_eq!(sanitize_source_url("C:/Users/a@b:c"), None);
    }

    #[test]
    fn sanitize_source_url_keeps_scp_like_git_url() {
        assert_eq!(
            sanitize_source_url("git@github.com:o/r.git"),
            Some("git@github.com:o/r.git".to_string())
        );
    }

    /// 记录每次 `get` 的 key、不做缓存的假存储：用来断言同步/状态只读必要的钥匙。
    struct CountingStore {
        values: BTreeMap<String, String>,
        fail: Option<String>,
        gets: Mutex<Vec<String>>,
    }

    impl CountingStore {
        fn new() -> Self {
            Self {
                values: BTreeMap::new(),
                fail: None,
                gets: Mutex::new(Vec::new()),
            }
        }

        fn failing(message: &str) -> Self {
            Self {
                values: BTreeMap::new(),
                fail: Some(message.to_string()),
                gets: Mutex::new(Vec::new()),
            }
        }

        fn with_value(mut self, key: &str, value: &str) -> Self {
            self.values.insert(key.to_string(), value.to_string());
            self
        }

        fn keys_read(&self) -> Vec<String> {
            self.gets.lock().unwrap().clone()
        }
    }

    impl crate::sync::SecretStore for CountingStore {
        fn get(&self, key: &str) -> AppResult<Option<String>> {
            self.gets.lock().unwrap().push(key.to_string());
            if let Some(message) = &self.fail {
                return Err(AppError::Message(message.clone()));
            }
            Ok(self.values.get(key).cloned())
        }

        fn set(&self, _key: &str, _value: &str) -> AppResult<()> {
            Ok(())
        }

        fn delete(&self, _key: &str) -> AppResult<()> {
            Ok(())
        }
    }

    fn sync_state_json() -> &'static str {
        r#"{"formatVersion":1,"endpoint":"http://127.0.0.1:1","bucket":"bucket","region":"us-east-1","encrypt":false,"deviceId":"device-1","intervalMinutes":15}"#
    }

    /// 最小可用的已初始化资源库目录与同步配置（只写临时目录，不碰真实用户数据与钥匙串）。
    fn library_loc(state: Option<&str>) -> (tempfile::TempDir, LegacyLocations) {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        fs::create_dir_all(data_dir.join("library")).unwrap();
        fs::write(
            data_dir.join("library/library.json"),
            r#"{"formatVersion":1,"createdAt":"2026-01-01T00:00:00Z","categories":[],"skills":[]}"#,
        )
        .unwrap();
        if let Some(state) = state {
            fs::write(data_dir.join("library-sync.json"), state).unwrap();
        }
        let loc = LegacyLocations {
            data_dir,
            hub_dir: temp.path().join("hub"),
        };
        (temp, loc)
    }

    fn expect_error<T>(result: AppResult<T>, message: &str) -> AppError {
        match result {
            Err(error) => error,
            Ok(_) => panic!("{message}"),
        }
    }

    fn three_secret_keys() -> Vec<String> {
        vec![
            ACCESS_KEY_ID_KEY.to_string(),
            SECRET_ACCESS_KEY_KEY.to_string(),
            PASSWORD_KEY.to_string(),
        ]
    }

    #[test]
    fn run_library_sync_reads_each_secret_key_once_when_config_incomplete() {
        let (_temp, loc) = library_loc(Some(sync_state_json()));
        let store = CountingStore::new();
        let error = expect_error(
            run_library_sync_with_store(&loc, &store),
            "配置不完整时同步应失败",
        );
        assert!(error.to_string().contains("未配置"), "{error}");
        assert_eq!(
            store.keys_read(),
            three_secret_keys(),
            "一次同步只按顺序读这 3 把钥匙各一次，失败后不再补读 3 次"
        );
    }

    #[test]
    fn run_library_sync_stops_after_secret_read_error() {
        let (_temp, loc) = library_loc(Some(sync_state_json()));
        let store = CountingStore::failing("读取钥匙串失败: 用户拒绝");
        let error = expect_error(
            run_library_sync_with_store(&loc, &store),
            "钥匙串读取被拒时同步应报错",
        );
        assert!(error.to_string().contains("读取钥匙串失败"), "{error}");
        assert_eq!(
            store.keys_read(),
            vec![ACCESS_KEY_ID_KEY.to_string()],
            "第一把钥匙读取被拒就停止，不再补读"
        );
    }

    #[test]
    fn run_library_sync_reads_each_secret_key_once_when_resolution_succeeds() {
        let (_temp, loc) = library_loc(Some(sync_state_json()));
        let store = CountingStore::new()
            .with_value(ACCESS_KEY_ID_KEY, "fake-access-key")
            .with_value(SECRET_ACCESS_KEY_KEY, "fake-secret-key");
        // endpoint 是未监听的本地端口，网络必然失败；这里只断言读取次数。
        let _ = run_library_sync_with_store(&loc, &store);
        assert_eq!(
            store.keys_read(),
            three_secret_keys(),
            "解析成功后不再调用 saved_secret_values 重复读取同样 3 把钥匙"
        );
    }

    #[test]
    fn library_sync_status_surfaces_secret_read_error_instead_of_unconfigured() {
        let (_temp, loc) = library_loc(Some(sync_state_json()));
        let store = CountingStore::failing("读取钥匙串失败: 用户拒绝");
        let error = expect_error(
            library_sync_status_with_store(&loc, &store),
            "钥匙串读取被拒时状态查询应报错",
        );
        assert!(error.to_string().contains("读取钥匙串失败"), "{error}");
        assert_eq!(
            store.keys_read(),
            vec![ACCESS_KEY_ID_KEY.to_string()],
            "状态查询读取被拒时报错，不谎报成未配置"
        );
    }

    #[test]
    fn repeated_sync_status_checks_after_warm_cache_never_hit_backend() {
        let (_temp, loc) = library_loc(Some(sync_state_json()));
        let backend = FakeBackend::new();
        backend.with_value(ACCESS_KEY_ID_KEY, "fake-access-key");
        backend.with_value(SECRET_ACCESS_KEY_KEY, "fake-secret-key");
        let cached = cached_store(Arc::clone(&backend));
        for _ in 0..50 {
            let view = library_sync_status_with_store(&loc, &cached).unwrap();
            assert!(view.configured);
        }
        assert_eq!(
            backend.read_keys(),
            three_secret_keys(),
            "5 秒轮询多次调用状态查询，底层只读 3 把钥匙各一次"
        );
    }

    #[test]
    fn repeated_denied_status_checks_stay_within_cooldown_without_rehitting_backend() {
        let (_temp, loc) = library_loc(Some(sync_state_json()));
        let backend = FakeBackend::new();
        backend.fail_reads("读取钥匙串失败: 用户拒绝");
        let cached = cached_store(Arc::clone(&backend));
        for _ in 0..50 {
            let error = expect_error(
                library_sync_status_with_store(&loc, &cached),
                "钥匙串读取被拒时状态查询应报错",
            );
            assert!(error.to_string().contains("读取钥匙串失败"), "{error}");
        }
        assert_eq!(
            backend.read_count(),
            1,
            "读取被拒后在冷却期内不再反复敲系统钥匙串"
        );
    }
}

/// 只读获取远端修订对象并还原到调用方提供的临时修订目录；不会创建或改写远端 format.json。
pub(crate) fn fetch_remote_revision(
    loc: &LegacyLocations,
    revision: &str,
    dest_revision_dir: &Path,
) -> AppResult<()> {
    let state = load_state(loc)?.ok_or_else(|| {
        AppError::Message(
            "新版同步未配置：缺少 endpoint、bucket、访问密钥、私有访问密钥".to_string(),
        )
    })?;
    let resolved = resolve_config(&state)?;
    let transport = S3Transport::new(
        &resolved.endpoint,
        &resolved.bucket,
        &resolved.region,
        &resolved.access_key_id,
        &resolved.secret_access_key,
    )?;
    let format_bytes = transport
        .get(FORMAT_KEY)?
        .ok_or_else(|| AppError::Message("远端新版目录缺少 format.json，拒绝读取".to_string()))?;
    let value: serde_json::Value = serde_json::from_slice(&format_bytes)
        .map_err(|error| AppError::Message(format!("远端新版 format.json 无法解析：{error}")))?;
    if value.get("formatVersion").and_then(|item| item.as_u64()) != Some(1) {
        return Err(AppError::Message(
            "远端新版 format.json 格式版本不受支持".to_string(),
        ));
    }
    let encryption = value.get("encryption");
    let remote_encrypted = !encryption.is_none_or(|encryption| encryption.is_null());
    let crypto = if remote_encrypted {
        if !state.encrypt {
            return Err(AppError::Message(
                "远端新版目录已加密，请开启加密并填写与其他设备相同的口令".to_string(),
            ));
        }
        let encryption = encryption.expect("已确认 encryption 存在");
        if encryption.get("cipher").and_then(|item| item.as_str()) != Some("chacha20poly1305")
            || encryption.get("kdf").and_then(|item| item.as_str()) != Some("argon2id")
        {
            return Err(AppError::Message(
                "远端新版 format.json 加密方式不受支持".to_string(),
            ));
        }
        let salt_hex = encryption
            .get("salt")
            .and_then(|item| item.as_str())
            .ok_or_else(|| AppError::Message("远端新版 format.json 缺少加密 salt".to_string()))?;
        let check_hex = encryption
            .get("check")
            .and_then(|item| item.as_str())
            .ok_or_else(|| AppError::Message("远端新版 format.json 缺少加密 check".to_string()))?;
        let salt = hex_decode(salt_hex)
            .ok_or_else(|| AppError::Message("远端新版 format.json 加密 salt 无效".to_string()))?;
        let check = hex_decode(check_hex)
            .ok_or_else(|| AppError::Message("远端新版 format.json 加密 check 无效".to_string()))?;
        let password = resolved.password.as_deref().expect("加密口令已校验");
        let crypto = Crypto::from_password(password, &salt)?;
        let valid_check = crypto
            .decrypt(&check, "format-check")
            .is_ok_and(|decrypted| decrypted == FORMAT_CHECK);
        if !valid_check {
            return Err(AppError::Message(
                "口令不一致：本机口令与远端新版目录的加密口令不同，未读写任何远端内容".to_string(),
            ));
        }
        Some(crypto)
    } else {
        if state.encrypt {
            return Err(AppError::Message(
                "远端新版目录未加密；本机开启了加密，未做任何改动（切换加密方式暂不支持）"
                    .to_string(),
            ));
        }
        None
    };
    let Some(key) = revision_object_key(revision, crypto.as_ref())? else {
        return Err(AppError::Message(format!("修订指纹格式无效：{revision}")));
    };
    let bytes = transport
        .get(&key)?
        .ok_or_else(|| AppError::Message(format!("远端缺少修订对象：{revision}")))?;
    let bytes = match crypto.as_ref() {
        Some(crypto) => crypto.decrypt(&bytes, revision)?,
        None => bytes,
    };
    let unpack_root = dest_revision_dir
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("unpacked");
    let result = (|| -> AppResult<()> {
        crate::sync::unpack_zip_to_dir(&bytes, &unpack_root)?;
        copy_revision(&unpack_root, dest_revision_dir, revision)?;
        if revision_fingerprint(&dest_revision_dir.join("content"))? != revision {
            return Err(AppError::Message("远端修订内容指纹不一致".to_string()));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&unpack_root);
    result
}
