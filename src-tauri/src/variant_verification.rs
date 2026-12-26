//! 资源库修订按目标进行结构、内容与隔离加载验证。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, LegacyLocations},
    library::{LibraryIndex, LibraryRevision, RevisionIndex},
    library_revisions::{revision_integrity, RevisionIntegrity},
    models::AgentType,
};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use walkdir::WalkDir;

/// 加载检查的占位状态：预览时还没有启动 Harness 程序。
pub(crate) const PLANNED: &str = "planned";

pub struct VerifyRequest {
    pub revision: String,
    pub target: String,
    pub manual: Option<ManualVerdict>,
}

pub struct ManualVerdict {
    pub result: String,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructureCheck {
    pub ok: bool,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentFlag {
    pub path: String,
    pub kinds: Vec<String>,
    pub change: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentCheck {
    pub previous_revision: Option<String>,
    pub flags: Vec<ContentFlag>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadResult {
    pub status: String,
    pub harness: Option<String>,
    pub harness_version: Option<String>,
    pub skills: Vec<String>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationRecord {
    pub revision: String,
    pub target: String,
    pub target_name: String,
    pub status: String,
    pub method: String,
    pub structure: StructureCheck,
    pub content: ContentCheck,
    pub load: LoadResult,
    pub note: Option<String>,
    pub recorded_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationOutcome {
    #[serde(flatten)]
    pub record: VerificationRecord,
    pub recorded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionVerificationEntry {
    #[serde(flatten)]
    pub record: VerificationRecord,
    pub target_configured: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingTarget {
    pub target: String,
    pub target_name: String,
    pub target_configured: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerificationStore {
    format_version: u32,
    #[serde(default)]
    records: Vec<VerificationRecord>,
}

struct TargetInfo {
    key: String,
    name: String,
    preset: Option<AgentType>,
    custom_id: Option<String>,
    skills_path: Option<String>,
}

fn library_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library")
}

fn store_path(loc: &LegacyLocations) -> PathBuf {
    library_path(loc).join("verifications.json")
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

pub(crate) fn normalize_revision(revision: &str) -> AppResult<String> {
    let hex = revision.strip_prefix("sha256:").unwrap_or(revision);
    if hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Ok(format!("sha256:{}", hex.to_ascii_lowercase()))
    } else {
        Err(AppError::Message(format!("修订不存在：{revision}")))
    }
}

fn read_library_index(loc: &LegacyLocations) -> AppResult<LibraryIndex> {
    let path = library_path(loc).join("library.json");
    let text = fs::read_to_string(&path)
        .map_err(|error| AppError::Message(format!("资源库索引不可读：{error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("资源库索引无法解析：{error}")))
}

fn find_revision<'a>(
    index: &'a LibraryIndex,
    revision: &str,
) -> Option<(&'a str, &'a str, &'a LibraryRevision)> {
    index.skills.iter().find_map(|skill| {
        skill.variants.iter().find_map(|variant| {
            variant
                .versions
                .iter()
                .flat_map(|version| version.revisions.iter())
                .find(|entry| entry.revision == revision)
                .map(|entry| (skill.name.as_str(), variant.name.as_str(), entry))
        })
    })
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").unwrap_or(revision)
}

fn revision_dir(loc: &LegacyLocations, revision: &str) -> PathBuf {
    library_path(loc)
        .join("revisions")
        .join(revision_hex(revision))
}

pub(crate) fn read_revision_index(
    loc: &LegacyLocations,
    revision: &str,
) -> AppResult<RevisionIndex> {
    let text = fs::read_to_string(revision_dir(loc, revision).join("revision.json"))
        .map_err(|error| AppError::Message(format!("修订索引不可读：{error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("修订索引无法解析：{error}")))
}

fn parse_frontmatter(text: &str) -> Result<serde_yaml::Mapping, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Err("SKILL.md 缺少元数据（YAML frontmatter）".to_string());
    }
    let mut yaml_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        yaml_lines.push(line);
    }
    if !closed {
        return Err("SKILL.md 缺少元数据（YAML frontmatter）".to_string());
    }
    match serde_yaml::from_str::<serde_yaml::Value>(&yaml_lines.join("\n")) {
        Ok(serde_yaml::Value::Mapping(mapping)) => Ok(mapping),
        Ok(_) => Err("元数据格式错误：元数据应为映射".to_string()),
        Err(error) => Err(format!("元数据格式错误：{error}")),
    }
}

fn check_structure(content_dir: &Path) -> StructureCheck {
    let path = content_dir.join("SKILL.md");
    if !path.is_file() {
        return StructureCheck {
            ok: false,
            reasons: vec!["缺少技能说明 SKILL.md".to_string()],
        };
    }
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return StructureCheck {
                ok: false,
                reasons: vec![format!("SKILL.md 不可读：{error}")],
            }
        }
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return StructureCheck {
            ok: false,
            reasons: vec!["SKILL.md 不是 UTF-8 文本".to_string()],
        };
    };
    let mut reasons = Vec::new();
    match parse_frontmatter(&text) {
        Ok(mapping) => {
            let nonempty = |key: &str| {
                mapping
                    .get(serde_yaml::Value::String(key.to_string()))
                    .and_then(|value| value.as_str())
                    .is_some_and(|value| !value.trim().is_empty())
            };
            if !nonempty("name") {
                reasons.push("元数据缺少 name".to_string());
            }
            if !nonempty("description") {
                reasons.push("元数据缺少 description".to_string());
            }
        }
        Err(reason) => reasons.push(reason),
    }
    StructureCheck {
        ok: reasons.is_empty(),
        reasons,
    }
}

pub(crate) fn frontmatter_name(content_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(content_dir.join("SKILL.md")).ok()?;
    parse_frontmatter(&text)
        .ok()?
        .get(serde_yaml::Value::String("name".to_string()))
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

fn sensitive_file(file_name: &str) -> bool {
    let name = file_name.to_ascii_lowercase();
    if name == ".env" || name.starts_with(".env.") {
        return true;
    }
    if matches!(
        name.as_str(),
        "id_rsa"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
            | ".npmrc"
            | ".pypirc"
            | ".netrc"
            | ".git-credentials"
            | ".htpasswd"
            | "credentials"
            | "credentials.json"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
    ) {
        return true;
    }
    Path::new(&name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension,
                "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "kdbx" | "ppk"
            )
        })
}

pub(crate) fn executable_extension(file_name: &str) -> bool {
    Path::new(&file_name.to_ascii_lowercase())
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension,
                "sh" | "bash"
                    | "zsh"
                    | "fish"
                    | "command"
                    | "ps1"
                    | "psm1"
                    | "bat"
                    | "cmd"
                    | "exe"
                    | "com"
                    | "dll"
                    | "so"
                    | "dylib"
                    | "msi"
                    | "scr"
                    | "vbs"
                    | "jar"
                    | "py"
                    | "js"
                    | "mjs"
                    | "cjs"
                    | "ts"
                    | "rb"
                    | "pl"
                    | "php"
            )
        })
}

fn executable_content(path: &Path) -> bool {
    let mut bytes = [0_u8; 4];
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let count = file.read(&mut bytes).unwrap_or(0);
    let bytes = &bytes[..count];
    bytes.starts_with(b"#!")
        || bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xce])
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xcf])
        || bytes.starts_with(&[0xce, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
}

/// 内容目录里的可执行文件：路径与内容摘要；跳过 .git，不跟随链接。
pub(crate) fn executable_files(
    content_dir: &Path,
) -> AppResult<std::collections::BTreeSet<(String, String)>> {
    let content_dir = crate::hash::resolve_dir_source(content_dir);
    Ok(scan_content_files(&content_dir)?
        .into_iter()
        .filter(|file| {
            let full = content_dir.join(&file.path);
            let name = file.path.rsplit('/').next().unwrap_or(&file.path);
            let link = fs::symlink_metadata(&full)
                .is_ok_and(|metadata| metadata.file_type().is_symlink());
            executable_extension(name)
                || (!link && (executable_content(&full) || executable_mode(&full)))
        })
        .map(|file| (file.path, file.sha256))
        .collect())
}

#[cfg(unix)]
fn executable_mode(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable_mode(_path: &Path) -> bool {
    false
}

/// SKILL.md 元数据里影响 Harness 权限的声明；没有时为 null。
pub(crate) fn permission_metadata(content_dir: &Path) -> serde_json::Value {
    const KEYS: [&str; 7] = [
        "allowed-tools",
        "allowed_tools",
        "disallowed-tools",
        "tools",
        "permissions",
        "permission-mode",
        "hooks",
    ];
    let found: serde_json::Map<String, serde_json::Value> =
        fs::read_to_string(content_dir.join("SKILL.md"))
            .ok()
            .and_then(|text| parse_frontmatter(&text).ok())
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                let key = key.as_str()?.to_string();
                KEYS.contains(&key.to_ascii_lowercase().as_str())
                    .then(|| Some((key, serde_json::to_value(value).ok()?)))?
            })
            .collect();
    if found.is_empty() {
        serde_json::Value::Null
    } else {
        found.into()
    }
}

fn imported_key(imported_at: &str) -> (i64, String) {
    match chrono::DateTime::parse_from_rfc3339(imported_at) {
        Ok(time) => (time.timestamp_millis(), String::new()),
        Err(_) => (i64::MIN, imported_at.to_string()),
    }
}

fn previous_revision(
    index: &LibraryIndex,
    skill_name: &str,
    variant_name: &str,
    current: &LibraryRevision,
) -> Option<String> {
    let skill = index.skills.iter().find(|skill| skill.name == skill_name)?;
    let variant = skill
        .variants
        .iter()
        .find(|variant| variant.name == variant_name)?;
    let current_key = imported_key(&current.imported_at);
    variant
        .versions
        .iter()
        .flat_map(|version| version.revisions.iter())
        .filter(|revision| revision.revision != current.revision)
        .filter(|revision| imported_key(&revision.imported_at) < current_key)
        .max_by_key(|revision| {
            (
                imported_key(&revision.imported_at),
                revision.revision.clone(),
            )
        })
        .map(|revision| revision.revision.clone())
}

pub(crate) fn content_check_from_files(
    content_dir: &Path,
    current_files: Vec<crate::library::RevisionFile>,
    previous_revision: Option<String>,
    previous_files: BTreeMap<String, String>,
) -> ContentCheck {
    let mut flags = Vec::new();
    for file in current_files {
        let change = match previous_files.get(&file.path) {
            None => "added",
            Some(previous_sha) if previous_sha != &file.sha256 => "changed",
            Some(_) => continue,
        };
        let file_name = Path::new(&file.path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let full = content_dir.join(&file.path);
        let outside_link = fs::symlink_metadata(&full)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
            && !crate::library::symlink_stays_inside(content_dir, &file.path);
        let mut kinds = Vec::new();
        if sensitive_file(file_name) {
            kinds.push("sensitive".to_string());
        }
        if executable_extension(file_name) || (!outside_link && executable_content(&full)) {
            kinds.push("executable".to_string());
        }
        if outside_link {
            kinds.push("outsideLink".to_string());
        }
        if !kinds.is_empty() {
            flags.push(ContentFlag {
                path: file.path,
                kinds,
                change: change.to_string(),
            });
        }
    }
    flags.sort_by(|a, b| a.path.cmp(&b.path));
    ContentCheck {
        previous_revision,
        flags,
    }
}

/// 计算一个内容目录当前的修订文件清单（路径、sha256、大小），跳过 .git；符号链接按链接目标哈希。
pub(crate) fn scan_content_files(
    content_dir: &Path,
) -> AppResult<Vec<crate::library::RevisionFile>> {
    let mut files = Vec::new();
    let skip_git = |entry: &walkdir::DirEntry| {
        !(entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git")
    };
    for entry in WalkDir::new(content_dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(skip_git)
    {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        let path = entry.path();
        if path == content_dir {
            continue;
        }
        let relative = path
            .strip_prefix(content_dir)
            .map_err(|error| AppError::Message(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        if entry.file_type().is_symlink() {
            let target = fs::read_link(path)?;
            let bytes = target.to_string_lossy().as_bytes().to_vec();
            files.push(crate::library::RevisionFile {
                path: relative,
                sha256: crate::legacy_migration::sha256_bytes(&bytes),
                size: bytes.len() as u64,
            });
        } else if entry.file_type().is_file() {
            let bytes = fs::read(path)?;
            files.push(crate::library::RevisionFile {
                path: relative,
                sha256: crate::legacy_migration::sha256_bytes(&bytes),
                size: bytes.len() as u64,
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn check_content(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    skill_name: &str,
    variant_name: &str,
    revision: &LibraryRevision,
) -> AppResult<ContentCheck> {
    let current = read_revision_index(loc, &revision.revision)?;
    let previous = previous_revision(index, skill_name, variant_name, revision);
    let previous_files: BTreeMap<String, String> = match previous.as_deref() {
        Some(previous) => read_revision_index(loc, previous)?
            .files
            .into_iter()
            .map(|file| (file.path, file.sha256))
            .collect(),
        None => BTreeMap::new(),
    };
    let content_dir = revision_dir(loc, &revision.revision).join("content");
    Ok(content_check_from_files(
        &content_dir,
        current.files,
        previous,
        previous_files,
    ))
}

/// 本机自定义 Harness，不含已隐藏的。
fn custom_agents(loc: &LegacyLocations) -> Vec<serde_json::Value> {
    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    fs::read_to_string(loc.data_dir.join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|state| {
            state
                .get("agents")
                .and_then(|value| value.as_array())
                .cloned()
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|agent| agent.get("type").and_then(|value| value.as_str()) == Some("custom"))
        .filter(|agent| {
            !agent
                .get("id")
                .and_then(|value| value.as_str())
                .is_some_and(|id| hidden.contains(id))
        })
        .collect()
}

fn resolve_target(loc: &LegacyLocations, target: &str) -> AppResult<TargetInfo> {
    if target == AgentType::Shared.as_str() {
        return Ok(TargetInfo {
            key: target.to_string(),
            name: AgentType::Shared.default_name().unwrap_or(target).to_string(),
            preset: Some(AgentType::Shared),
            custom_id: None,
            skills_path: crate::harness::shared_skills_path()
                .map(|path| path.to_string_lossy().to_string()),
        });
    }
    for preset in crate::harness::PRESET_TYPES {
        if preset.as_str() == target {
            let skills_path = crate::harness::location_for(&preset)
                .and_then(|location| match location.strategy {
                    crate::harness::InstallStrategy::Shared => crate::harness::shared_skills_path(),
                    crate::harness::InstallStrategy::Own => {
                        crate::harness::own_skills_path(&location)
                    }
                })
                .map(|path| path.to_string_lossy().to_string());
            return Ok(TargetInfo {
                key: target.to_string(),
                name: preset.default_name().unwrap_or(target).to_string(),
                preset: Some(preset),
                custom_id: None,
                skills_path,
            });
        }
    }
    let custom_id = target.strip_prefix("custom:").unwrap_or(target);
    if let Some(agent) = custom_agents(loc)
        .into_iter()
        .find(|agent| agent.get("id").and_then(|value| value.as_str()) == Some(custom_id))
    {
        return Ok(TargetInfo {
            key: format!("custom:{custom_id}"),
            name: agent
                .get("name")
                .and_then(|value| value.as_str())
                .unwrap_or(custom_id)
                .to_string(),
            preset: None,
            custom_id: Some(custom_id.to_string()),
            skills_path: agent
                .get("skillsPath")
                .and_then(|value| value.as_str())
                .map(str::to_string),
        });
    }
    if let Some(reason) =
        crate::library_install::hidden_reason(loc, &format!("custom:{custom_id}"))
    {
        return Err(AppError::Message(reason));
    }
    Err(AppError::Message(format!(
        "未知的验证目标：{target}（可选 codex、claudeCode…，或自定义 Harness id）"
    )))
}

pub(crate) fn canonical_target(loc: &LegacyLocations, target: &str) -> AppResult<String> {
    resolve_target(loc, target).map(|target| target.key)
}

fn target_configured(loc: &LegacyLocations, target: &str) -> bool {
    if crate::harness::PRESET_TYPES
        .iter()
        .any(|preset| preset.as_str() == target)
    {
        return true;
    }
    let Some(custom_id) = target.strip_prefix("custom:") else {
        return false;
    };
    custom_agents(loc)
        .into_iter()
        .any(|agent| agent.get("id").and_then(|value| value.as_str()) == Some(custom_id))
}

fn read_store(loc: &LegacyLocations) -> AppResult<VerificationStore> {
    match fs::read_to_string(store_path(loc)) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| AppError::Message(format!("验证记录无法解析：{error}"))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(VerificationStore {
            format_version: 1,
            records: Vec::new(),
        }),
        Err(error) => Err(AppError::Message(format!("验证记录不可读：{error}"))),
    }
}

pub(crate) fn all_verification_records(
    loc: &LegacyLocations,
) -> AppResult<Vec<VerificationRecord>> {
    Ok(read_store(loc)?.records)
}

struct StoreLock {
    path: PathBuf,
}

impl StoreLock {
    fn acquire(library: &Path) -> AppResult<Self> {
        let path = library.join(".verifications.lock");
        let started = Instant::now();
        loop {
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
            {
                Ok(_) => return Ok(Self { path: path.clone() }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|metadata| metadata.modified())
                        .ok()
                        .and_then(|modified| modified.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(60));
                    if stale {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    if started.elapsed() >= Duration::from_secs(10) {
                        return Err(AppError::Message(
                            "验证记录正在写入，请稍后重试".to_string(),
                        ));
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn write_store_atomic(library: &Path, store: &VerificationStore) -> AppResult<()> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = library.join(format!(".verifications.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_vec_pretty(store)?)
        .and_then(|()| fs::rename(&temporary, library.join("verifications.json")));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(Into::into)
}

pub(crate) fn record_verification(
    loc: &LegacyLocations,
    record: &VerificationRecord,
) -> AppResult<bool> {
    let library = library_path(loc);
    let _lock = StoreLock::acquire(&library)?;
    let mut store = read_store(loc)?;
    if store.format_version != 1 {
        return Err(AppError::Message(format!(
            "验证记录格式版本不受支持：{}",
            store.format_version
        )));
    }
    let existing = store
        .records
        .iter()
        .position(|entry| entry.revision == record.revision && entry.target == record.target);
    if let Some(position) = existing {
        let existing_definitive =
            matches!(store.records[position].status.as_str(), "passed" | "failed");
        if record.status == "unverified" && existing_definitive {
            return Ok(false);
        }
        store.records[position] = record.clone();
    } else {
        store.records.push(record.clone());
    }
    store
        .records
        .sort_by(|a, b| (&a.revision, &a.target).cmp(&(&b.revision, &b.target)));
    write_store_atomic(&library, &store)?;
    Ok(true)
}

fn sanitize_component(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "skill".to_string()
    } else {
        sanitized
    }
}

pub(crate) fn copy_skill_tree(source: &Path, destination: &Path) -> AppResult<()> {
    crate::storable_names::reject_unstorable_tree(source, destination)?;
    for entry in WalkDir::new(source).follow_links(false) {
        let entry =
            entry.map_err(|error| AppError::Message(format!("读取修订内容失败：{error}")))?;
        let relative = entry
            .path()
            .strip_prefix(source)
            .map_err(|error| AppError::Message(format!("修订内容路径无效：{error}")))?;
        if relative
            .components()
            .any(|component| component.as_os_str() == ".git")
        {
            continue;
        }
        if entry.file_type().is_file() {
            let target = destination.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(target, fs::read(entry.path())?)?;
        }
    }
    Ok(())
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        // Windows 只能启动这几种文件；npm 会在旁边放一个同名、无扩展名的 sh 脚本，不能选它。
        let candidates = if cfg!(windows) {
            [".com", ".exe", ".bat", ".cmd"]
                .map(|extension| dir.join(format!("{name}{extension}")))
                .to_vec()
        } else {
            vec![dir.join(name)]
        };
        if let Some(found) = candidates.into_iter().find(|path| path.is_file()) {
            return Some(found);
        }
    }
    None
}

struct Captured {
    status: Option<std::process::ExitStatus>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn capture(mut command: Command, timeout: Duration) -> std::io::Result<Captured> {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    Ok(Captured {
        status,
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        timed_out,
    })
}

struct RunDir {
    path: PathBuf,
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_run_dir(loc: &LegacyLocations, revision: &str, target: &str) -> AppResult<RunDir> {
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let target_part = sanitize_component(target);
    let path = loc.data_dir.join("verification").join("runs").join(format!(
        "{}-{}-{}",
        &revision_hex(revision)[..12],
        target_part,
        &suffix[..8]
    ));
    for dir in [
        path.clone(),
        path.join("home"),
        path.join("tmp"),
        path.join("work"),
        path.join("home/.config"),
        path.join("home/.local/share"),
        path.join("home/.cache"),
        path.join("home/.codex"),
        path.join("home/.claude"),
        path.join("home/AppData/Roaming"),
        path.join("home/AppData/Local"),
    ] {
        fs::create_dir_all(dir)?;
    }
    Ok(RunDir { path })
}

const SANDBOX_PROFILE: &str = r#"(version 1)
(allow default)
(deny network*)
(allow network* (local unix))
(deny mach-lookup (global-name "com.apple.SecurityServer") (global-name "com.apple.securityd") (global-name "com.apple.security.agent") (global-name "com.apple.secd"))
(deny file-write*)
(allow file-write* (subpath (param "RUN_DIR")) (subpath "/dev"))
"#;

/// 验证时运行 Harness 的隔离命令；测试用它确认 sandbox 生效。
pub fn isolated_command(binary: &Path, args: &[&str], run_dir: &Path) -> AppResult<Command> {
    let home = run_dir.join("home");
    let tmp = run_dir.join("tmp");
    let work = run_dir.join("work");
    let canonical_run = fs::canonicalize(run_dir)?;
    let mut command = if cfg!(target_os = "macos") {
        let mut wrapped = Command::new("/usr/bin/sandbox-exec");
        wrapped
            .arg("-D")
            .arg(format!("RUN_DIR={}", canonical_run.display()))
            .arg("-p")
            .arg(SANDBOX_PROFILE)
            .arg(binary)
            .args(args);
        wrapped
    } else {
        let mut direct = Command::new(binary);
        direct.args(args);
        direct
    };

    let inherited: BTreeMap<String, String> = [
        "PATH",
        "SystemRoot",
        "SYSTEMROOT",
        "windir",
        "ComSpec",
        "PATHEXT",
        "SystemDrive",
        "LANG",
        "LC_ALL",
    ]
    .into_iter()
    .filter_map(|key| {
        std::env::var(key)
            .ok()
            .map(|value| (key.to_string(), value))
    })
    .collect();
    command.env_clear();
    for (key, value) in inherited {
        command.env(key, value);
    }
    command
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("APPDATA", home.join("AppData/Roaming"))
        .env("LOCALAPPDATA", home.join("AppData/Local"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("CODEX_HOME", home.join(".codex"))
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("TMPDIR", &tmp)
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .env("DISABLE_TELEMETRY", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("DISABLE_ERROR_REPORTING", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("NO_COLOR", "1")
        .current_dir(work);
    Ok(command)
}

fn stderr_tail(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .take(5)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_codex_output(
    stdout: &str,
    expected_root: &Path,
    expected_rel: &str,
) -> Option<(Vec<String>, bool)> {
    let items: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let text = items.as_array()?.iter().find_map(|item| {
        item.get("content")?.as_array()?.iter().find_map(|content| {
            let text = content.get("text")?.as_str()?;
            text.contains("<skills_instructions>").then_some(text)
        })
    })?;
    let mut roots = BTreeMap::new();
    let mut skills = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("- `r") && line.contains("` = `") {
            let root = line.strip_prefix("- `")?.split('`').next()?;
            let path = line.rsplit('`').nth(1)?;
            roots.insert(root.to_string(), path.to_string());
            continue;
        }
        // 说明可能被 Codex 省略：“- 名称: 说明 (file: …)”或“- 名称: (file: …)”。
        let Some((name, file_part)) = line.strip_prefix("- ").and_then(|rest| {
            let (head, file_part) = rest.rsplit_once(" (file: ")?;
            Some((head.split_once(':')?.0, file_part))
        }) else {
            continue;
        };
        let file = file_part.strip_suffix(')')?;
        let Some((root, relative)) = file.split_once('/') else {
            continue;
        };
        skills.push((name.to_string(), root.to_string(), relative.to_string()));
    }
    if roots.is_empty() {
        return None;
    }
    let expected_root = fs::canonicalize(expected_root).ok();
    let mut recognized = false;
    let mut names = BTreeSet::new();
    for (name, root, relative) in skills {
        let Some(root_path) = roots.get(&root) else {
            continue;
        };
        if root_path.ends_with("/skills/.system") {
            continue;
        }
        // Codex 在 Windows 上不认改写的用户目录，会一并列出本人的其他技能；
        // 结果会留存并同步，只记本次隔离目录里的。
        let same_root = fs::canonicalize(root_path)
            .ok()
            .zip(expected_root.clone())
            .is_some_and(|(actual, expected)| actual == expected);
        if !same_root {
            continue;
        }
        names.insert(name);
        if relative == expected_rel {
            recognized = true;
        }
    }
    Some((names.into_iter().collect(), recognized))
}

fn unsupported_load(reason: &str) -> LoadResult {
    LoadResult {
        status: "unverified".to_string(),
        harness: None,
        harness_version: None,
        skills: Vec::new(),
        reason: Some(reason.to_string()),
    }
}

#[derive(Clone, Copy)]
enum HarnessKind {
    Codex,
    ClaudeCode,
}

impl HarnessKind {
    fn target(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::ClaudeCode => "claudeCode",
        }
    }

    fn binary_name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::ClaudeCode => "claude",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::ClaudeCode => "Claude Code",
        }
    }

    fn skills_subdir(self) -> &'static str {
        match self {
            Self::Codex => ".codex/skills",
            Self::ClaudeCode => ".claude/skills",
        }
    }

    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Codex => &["debug", "prompt-input"],
            Self::ClaudeCode => &[
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--tools",
                "",
                "--strict-mcp-config",
                // 只看隔离用户目录：否则会从工作目录逐级向上读到本人真实的技能
                "--setting-sources",
                "user",
                "--no-session-persistence",
                "noop",
            ],
        }
    }

    fn missing_reason(self) -> String {
        format!(
            "未找到 {} 可执行文件（{}），记为未验证",
            self.display_name(),
            self.binary_name()
        )
    }
}

fn with_harness_details(
    kind: HarnessKind,
    version: Option<String>,
    outcome: LoadResult,
) -> LoadResult {
    match outcome.status.as_str() {
        "recognized" | "notRecognized" => outcome,
        _ => LoadResult {
            harness: Some(kind.target().to_string()),
            harness_version: version,
            ..outcome
        },
    }
}

fn codex_probe(
    binary: &Path,
    run_dir: &Path,
    skills_root: &Path,
    skill_dir: &str,
    version: &Option<String>,
) -> LoadResult {
    let outcome = match isolated_command(binary, HarnessKind::Codex.args(), run_dir)
        .and_then(|command| capture(command, Duration::from_secs(90)).map_err(Into::into))
    {
        Ok(output) if output.timed_out => unsupported_load("加载超时"),
        Ok(output) if !output.status.is_some_and(|status| status.success()) => {
            let code = output
                .status
                .and_then(|status| status.code())
                .map(|code| code.to_string())
                .unwrap_or_else(|| "未知".to_string());
            unsupported_load(&format!(
                "Codex 运行失败（退出码 {code}）：{}",
                stderr_tail(&output.stderr)
            ))
        }
        Ok(output) => {
            let expected_rel = format!("{skill_dir}/SKILL.md");
            match parse_codex_output(&output.stdout, skills_root, &expected_rel) {
                Some((skills, true)) => LoadResult {
                    status: "recognized".to_string(),
                    harness: Some("codex".to_string()),
                    harness_version: version.clone(),
                    skills,
                    reason: None,
                },
                Some((skills, false)) => LoadResult {
                    status: "notRecognized".to_string(),
                    harness: Some("codex".to_string()),
                    harness_version: version.clone(),
                    skills,
                    reason: None,
                },
                None => unsupported_load("无法解析 Codex 输出"),
            }
        }
        Err(error) => unsupported_load(&format!("Codex 运行失败：{error}")),
    };
    with_harness_details(HarnessKind::Codex, version.clone(), outcome)
}

struct ClaudeCapture {
    init: Option<serde_json::Value>,
    stderr: String,
    timed_out: bool,
}

fn claude_init_line(line: &str) -> Option<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    (value.get("type").and_then(|type_| type_.as_str()) == Some("system")
        && value.get("subtype").and_then(|subtype| subtype.as_str()) == Some("init"))
    .then_some(value)
}

fn capture_claude_init(mut command: Command, timeout: Duration) -> std::io::Result<ClaudeCapture> {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let (sender, receiver) = mpsc::channel();
    let stdout_reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });

    let started = Instant::now();
    let mut init = None;
    let mut timed_out = false;
    loop {
        while let Ok(line) = receiver.try_recv() {
            if let Some(value) = claude_init_line(&line) {
                init = Some(value);
                break;
            }
        }
        if init.is_some() {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        if child.try_wait()?.is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = stdout_reader.join();
    while init.is_none() {
        match receiver.try_recv() {
            Ok(line) => init = claude_init_line(&line),
            Err(_) => break,
        }
    }
    let stderr = stderr_reader.join().unwrap_or_default();
    Ok(ClaudeCapture {
        init,
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        timed_out,
    })
}

fn claude_code_probe(
    binary: &Path,
    run_dir: &Path,
    skill_name: &str,
    version: &Option<String>,
) -> LoadResult {
    let outcome = match isolated_command(binary, HarnessKind::ClaudeCode.args(), run_dir).and_then(
        |command| capture_claude_init(command, Duration::from_secs(90)).map_err(Into::into),
    ) {
        Ok(output) if output.timed_out => unsupported_load("加载超时"),
        Ok(output) => match output.init {
            Some(init) => {
                let recognized = init
                    .get("skills")
                    .and_then(|skills| skills.as_array())
                    .is_some_and(|skills| {
                        skills
                            .iter()
                            .any(|skill| skill.as_str() == Some(skill_name))
                    });
                LoadResult {
                    status: if recognized {
                        "recognized".to_string()
                    } else {
                        "notRecognized".to_string()
                    },
                    harness: Some("claudeCode".to_string()),
                    harness_version: version.clone(),
                    skills: recognized
                        .then(|| vec![skill_name.to_string()])
                        .unwrap_or_default(),
                    reason: None,
                }
            }
            None => unsupported_load(&format!(
                "Claude Code 未输出初始化信息：{}",
                stderr_tail(&output.stderr)
            )),
        },
        Err(error) => unsupported_load(&format!("Claude Code 运行失败：{error}")),
    };
    with_harness_details(HarnessKind::ClaudeCode, version.clone(), outcome)
}

fn harness_load(
    loc: &LegacyLocations,
    revision: &str,
    content_dir: &Path,
    skill_name: &str,
    kind: HarnessKind,
) -> LoadResult {
    let run_dir = match create_run_dir(loc, revision, kind.target()) {
        Ok(run_dir) => run_dir,
        Err(error) => {
            return unsupported_load(&format!("隔离环境不可用：{error}"));
        }
    };
    if cfg!(target_os = "macos") && !Path::new("/usr/bin/sandbox-exec").is_file() {
        return unsupported_load("隔离环境不可用：缺少 /usr/bin/sandbox-exec");
    }
    let Some(binary) = find_on_path(kind.binary_name()) else {
        return unsupported_load(&kind.missing_reason());
    };
    let home = run_dir.path.join("home");
    let skills_root = home.join(kind.skills_subdir());
    let skill_dir = sanitize_component(skill_name);
    if let Err(error) = copy_skill_tree(content_dir, &skills_root.join(&skill_dir)) {
        return unsupported_load(&format!("隔离环境不可用：{error}"));
    }

    let version = isolated_command(&binary, &["--version"], &run_dir.path)
        .and_then(|command| capture(command, Duration::from_secs(15)).map_err(Into::into))
        .ok()
        .and_then(|output| {
            (output.status.is_some_and(|status| status.success()))
                .then(|| {
                    output
                        .stdout
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_string()
                })
                .filter(|version| !version.is_empty())
        });

    match kind {
        HarnessKind::Codex => {
            codex_probe(&binary, &run_dir.path, &skills_root, &skill_dir, &version)
        }
        HarnessKind::ClaudeCode => claude_code_probe(&binary, &run_dir.path, skill_name, &version),
    }
}

fn manual_steps(
    subject: &VerificationSubject,
    target: &TargetInfo,
    skill_dir: &str,
    skill_name: &str,
) -> Vec<String> {
    let destination = if let Some(skills_path) = target.skills_path.as_deref() {
        format!("{} 的技能目录 {skills_path}/{skill_dir}", target.name)
    } else if target.preset == Some(AgentType::ClaudeCowork) {
        format!(
            "{} 的技能目录（Cowork 为插件包内的 skills 目录）/{skill_dir}",
            target.name
        )
    } else {
        format!("{} 的技能目录 <skillsPath>/{skill_dir}", target.name)
    };
    let open_step = if target.preset.is_some() {
        format!(
            "在 {} 中打开技能列表（必要时重启或刷新），确认出现技能 {skill_name}，并能按说明触发。",
            target.name
        )
    } else {
        format!(
            "重启或刷新 {}，确认技能 {skill_name} 出现在可用技能里，并能按说明触发。",
            target.name
        )
    };
    vec![
        "确认上方结构检查已通过。".to_string(),
        format!(
            "把{} 的内容放到 {destination}（本程序不会自动写入该目录）。",
            subject.subject_label
        ),
        open_step,
        format!(
            "记录结果：{} --target {} --manual passed|failed [--note <说明>]",
            subject.record_command,
            target.custom_id.as_deref().unwrap_or(&target.key)
        ),
    ]
}

fn manual_verification_target(target: &TargetInfo) -> bool {
    !matches!(
        target.preset,
        Some(AgentType::Codex) | Some(AgentType::ClaudeCode)
    )
}

fn base_load(status: &str, harness: Option<&str>, reason: Option<String>) -> LoadResult {
    LoadResult {
        status: status.to_string(),
        harness: harness.map(str::to_string),
        harness_version: None,
        skills: Vec::new(),
        reason,
    }
}

pub(crate) struct VerificationSubject {
    pub(crate) fingerprint: String,
    pub(crate) content_dir: PathBuf,
    pub(crate) fallback_skill_name: String,
    pub(crate) content: ContentCheck,
    pub(crate) subject_label: String,
    pub(crate) record_command: String,
}

/// 对任意内容主题执行结构、内容与加载评估；不写验证记录。
pub(crate) fn evaluate_content(
    loc: &LegacyLocations,
    subject: &VerificationSubject,
    target: &str,
    manual: Option<&ManualVerdict>,
) -> AppResult<VerificationOutcome> {
    let target = resolve_target(loc, target)?;
    if target.preset == Some(AgentType::Shared) {
        return Err(AppError::Message(
            "共享目录由多个 Harness 读取，不能作为验证目标；请选择具体的 Harness".to_string(),
        ));
    }
    if manual.is_some()
        && matches!(
            target.preset,
            Some(AgentType::Codex) | Some(AgentType::ClaudeCode)
        )
    {
        return Err(AppError::Message(format!(
            "{} 由真实程序自动验证，不提供人工验收（人工验收只用于自定义 Harness 和不能自动验证的预设）",
            target.name
        )));
    }
    if let Some(manual) = manual {
        if !matches!(manual.result.as_str(), "passed" | "failed") {
            return Err(AppError::Message(
                "人工验收结果必须是 passed 或 failed".to_string(),
            ));
        }
    }

    let content_dir = subject.content_dir.clone();
    let structure = check_structure(&content_dir);
    let content = subject.content.clone();
    let skill_name =
        frontmatter_name(&content_dir).unwrap_or_else(|| subject.fallback_skill_name.clone());
    let skill_dir = sanitize_component(&skill_name);

    if manual_verification_target(&target) && manual.is_none() {
        let load = base_load("manual", None, None);
        let record = VerificationRecord {
            revision: subject.fingerprint.clone(),
            target: target.key.clone(),
            target_name: target.name.clone(),
            status: "pending".to_string(),
            method: "manual".to_string(),
            structure,
            content,
            load,
            note: None,
            recorded_at: String::new(),
        };
        return Ok(VerificationOutcome {
            steps: Some(manual_steps(subject, &target, &skill_dir, &skill_name)),
            record,
            recorded: false,
        });
    }

    let (status, method, load, note) = if let Some(manual) = manual {
        if manual.result == "passed" && !structure.ok {
            return Err(AppError::Message(
                "结构检查未通过，不能记录人工通过".to_string(),
            ));
        }
        (
            manual.result.clone(),
            "manual".to_string(),
            base_load("manual", None, None),
            manual.note.clone(),
        )
    } else if !structure.ok {
        (
            "failed".to_string(),
            "automatic".to_string(),
            base_load("skipped", None, None),
            None,
        )
    } else {
        let kind = match target.preset {
            Some(AgentType::Codex) => HarnessKind::Codex,
            Some(AgentType::ClaudeCode) => HarnessKind::ClaudeCode,
            _ => unreachable!("人工验收目标已在前面返回"),
        };
        // 预览只说明会启动真实程序，不真的启动。
        let load = if crate::change_gate::in_shadow() {
            base_load(PLANNED, None, None)
        } else {
            harness_load(loc, &subject.fingerprint, &content_dir, &skill_name, kind)
        };
        let status = match load.status.as_str() {
            "recognized" => "passed",
            "notRecognized" => "failed",
            _ => "unverified",
        };
        (status.to_string(), "automatic".to_string(), load, None)
    };

    let record = VerificationRecord {
        revision: subject.fingerprint.clone(),
        target: target.key,
        target_name: target.name,
        status,
        method,
        structure,
        content,
        load,
        note,
        recorded_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    Ok(VerificationOutcome {
        record,
        recorded: false,
        steps: None,
    })
}

/// 验证一个资源库修订并按目标记录当前结果。
pub fn verify_revision(
    loc: &LegacyLocations,
    request: &VerifyRequest,
) -> AppResult<VerificationOutcome> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let revision_text = normalize_revision(&request.revision)?;
    let index = read_library_index(loc)?;
    let Some((skill_title, variant_name, revision_entry)) = find_revision(&index, &revision_text)
    else {
        return Err(AppError::Message(format!(
            "修订不存在：{}",
            request.revision
        )));
    };
    if revision_integrity(loc, &revision_text) != RevisionIntegrity::Ok {
        return Err(AppError::Message(format!(
            "修订 {revision_text} 完整性不符（指纹不符或缺失），不能验证"
        )));
    }
    let content_dir = revision_dir(loc, &revision_text).join("content");
    let content = check_content(loc, &index, skill_title, variant_name, revision_entry)?;
    let subject = VerificationSubject {
        fingerprint: revision_text.clone(),
        content_dir,
        fallback_skill_name: skill_title.to_string(),
        content,
        subject_label: format!("修订 {revision_text}"),
        record_command: format!("skills-manager library-verify {revision_text}"),
    };
    let mut outcome = evaluate_content(loc, &subject, &request.target, request.manual.as_ref())?;
    if outcome.steps.is_none() {
        outcome.recorded = record_verification(loc, &outcome.record)?;
    }
    Ok(outcome)
}

pub(crate) fn passed_verification_targets(loc: &LegacyLocations) -> Vec<String> {
    read_store(loc)
        .map(|store| {
            store
                .records
                .into_iter()
                .filter(|record| record.status == "passed")
                .map(|record| record.target)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default()
}

/// 当前是否存在该目标的 passed 记录。
pub(crate) fn has_passed(loc: &LegacyLocations, revision: &str, target: &str) -> bool {
    let Ok(revision) = normalize_revision(revision) else {
        return false;
    };
    read_store(loc)
        .map(|store| {
            store.records.iter().any(|record| {
                record.revision == revision && record.target == target && record.status == "passed"
            })
        })
        .unwrap_or(false)
}

/// 修订完好且当前存在该目标的 passed 记录时才可视为已验证。
pub fn revision_verified_for(loc: &LegacyLocations, revision: &str, target: &str) -> bool {
    let Ok(revision) = normalize_revision(revision) else {
        return false;
    };
    if revision_integrity(loc, &revision) != RevisionIntegrity::Ok {
        return false;
    }
    has_passed(loc, &revision, target)
}

fn configured_targets(loc: &LegacyLocations) -> (BTreeSet<String>, BTreeMap<String, String>) {
    let mut targets = BTreeSet::new();
    let mut custom_names = BTreeMap::new();
    let Ok(text) = fs::read_to_string(loc.data_dir.join("state.json")) else {
        return (targets, custom_names);
    };
    let Ok(state) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (targets, custom_names);
    };
    let Some(agents) = state.get("agents").and_then(serde_json::Value::as_array) else {
        return (targets, custom_names);
    };
    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    for agent in agents {
        if agent
            .get("id")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|id| hidden.contains(id))
        {
            continue;
        }
        let agent_type = agent
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if agent_type == AgentType::Custom.as_str() {
            if let Some(id) = agent.get("id").and_then(serde_json::Value::as_str) {
                let target = format!("custom:{id}");
                targets.insert(target.clone());
                if let Some(name) = agent.get("name").and_then(serde_json::Value::as_str) {
                    custom_names.insert(target, name.to_string());
                }
            }
        } else if crate::harness::PRESET_TYPES
            .iter()
            .any(|preset| preset.as_str() == agent_type)
        {
            targets.insert(agent_type.to_string());
        }
    }
    (targets, custom_names)
}

/// 计算一个修订在本机仍待补充验证的目标；按规范化目标键排序。
pub fn pending_targets(
    loc: &LegacyLocations,
    revision: &str,
    variant_targets: &[String],
    general: bool,
) -> Vec<PendingTarget> {
    let Ok(revision) = normalize_revision(revision) else {
        return Vec::new();
    };
    let (configured, custom_names) = configured_targets(loc);
    let mut targets: BTreeSet<String> = if general {
        configured
    } else {
        variant_targets.iter().cloned().collect()
    };

    let mut verified = BTreeSet::new();
    let mut recorded_names = BTreeMap::new();
    if let Ok(store) = read_store(loc) {
        for record in store.records {
            if record.revision != revision {
                continue;
            }
            if matches!(record.status.as_str(), "passed" | "failed") {
                verified.insert(record.target.clone());
            }
            if !record.target_name.is_empty() {
                recorded_names
                    .entry(record.target.clone())
                    .or_insert(record.target_name);
            }
        }
    }
    targets.retain(|target| !verified.contains(target));

    targets
        .into_iter()
        .map(|target| {
            let preset_name = crate::harness::PRESET_TYPES
                .iter()
                .find(|preset| preset.as_str() == target)
                .and_then(AgentType::default_name)
                .map(str::to_string);
            let target_name = preset_name
                .or_else(|| custom_names.get(&target).cloned())
                .or_else(|| recorded_names.get(&target).cloned())
                .unwrap_or_else(|| target.clone());
            PendingTarget {
                target_configured: target_configured(loc, &target),
                target,
                target_name,
            }
        })
        .collect()
}

/// 某修订当前全部验证记录，按目标排序并标注目标是否仍在本机配置中。
pub fn revision_verifications(
    loc: &LegacyLocations,
    revision: &str,
) -> Vec<RevisionVerificationEntry> {
    let Ok(revision) = normalize_revision(revision) else {
        return Vec::new();
    };
    let mut entries: Vec<_> = read_store(loc)
        .map(|store| {
            store
                .records
                .into_iter()
                .filter(|record| record.revision == revision)
                .map(|record| RevisionVerificationEntry {
                    target_configured: target_configured(loc, &record.target),
                    record,
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| a.record.target.cmp(&b.record.target));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_migration::revision_fingerprint;

    fn intact_revision_fixture() -> (tempfile::TempDir, LegacyLocations, String, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let loc = LegacyLocations {
            data_dir: temp.path().join("data"),
            hub_dir: temp.path().join("hub"),
        };
        let holder = loc
            .data_dir
            .join("library/revisions/content-holder/content");
        fs::create_dir_all(&holder).unwrap();
        fs::write(holder.join("note.txt"), b"intact\n").unwrap();
        let revision = revision_fingerprint(&holder).unwrap();
        let revision_dir = loc
            .data_dir
            .join("library/revisions")
            .join(revision_hex(&revision));
        fs::create_dir_all(&revision_dir).unwrap();
        fs::rename(&holder, revision_dir.join("content")).unwrap();
        fs::remove_dir_all(loc.data_dir.join("library/revisions/content-holder")).unwrap();
        fs::write(
            revision_dir.join("revision.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "formatVersion": 1,
                "revision": revision,
                "files": [],
            }))
            .unwrap(),
        )
        .unwrap();
        (temp, loc, revision, revision_dir)
    }

    fn record(revision: &str, target: &str, status: &str) -> VerificationRecord {
        VerificationRecord {
            revision: revision.to_string(),
            target: target.to_string(),
            target_name: target.to_string(),
            status: status.to_string(),
            method: "automatic".to_string(),
            structure: StructureCheck {
                ok: true,
                reasons: Vec::new(),
            },
            content: ContentCheck {
                previous_revision: None,
                flags: Vec::new(),
            },
            load: LoadResult {
                status: "recognized".to_string(),
                harness: None,
                harness_version: None,
                skills: Vec::new(),
                reason: None,
            },
            note: None,
            recorded_at: "2026-01-01T00:00:00.000Z".to_string(),
        }
    }

    #[test]
    fn revision_verified_for_requires_intact_revision_and_passed_record() {
        let (_temp, loc, revision, revision_dir) = intact_revision_fixture();

        assert!(!revision_verified_for(&loc, &revision, "codex"));
        assert!(!revision_verified_for(&loc, "not-a-revision", "codex"));

        assert!(record_verification(&loc, &record(&revision, "codex", "passed")).unwrap());
        assert!(revision_verified_for(&loc, &revision, "codex"));
        assert!(!revision_verified_for(&loc, &revision, "claudeCode"));

        assert!(record_verification(&loc, &record(&revision, "cursor", "failed")).unwrap());
        assert!(!revision_verified_for(&loc, &revision, "cursor"));

        assert!(record_verification(&loc, &record(&revision, "trae", "unverified")).unwrap());
        assert!(!revision_verified_for(&loc, &revision, "trae"));

        assert!(record_verification(&loc, &record(&revision, "custom:abc", "passed")).unwrap());
        assert!(revision_verified_for(&loc, &revision, "custom:abc"));

        fs::write(revision_dir.join("content/note.txt"), b"tampered\n").unwrap();
        assert!(!revision_verified_for(&loc, &revision, "codex"));
    }

    #[test]
    fn revision_verified_for_counts_manual_pass() {
        let (_temp, loc, revision, _revision_dir) = intact_revision_fixture();

        let mut manual_pass = record(&revision, "cursor", "passed");
        manual_pass.method = "manual".to_string();
        assert!(record_verification(&loc, &manual_pass).unwrap());
        assert!(revision_verified_for(&loc, &revision, "cursor"));

        let mut manual_fail = record(&revision, "trae", "failed");
        manual_fail.method = "manual".to_string();
        assert!(record_verification(&loc, &manual_fail).unwrap());
        assert!(!revision_verified_for(&loc, &revision, "trae"));
    }
}
