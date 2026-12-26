//! 统一技能导入入口：扫描文件夹/ZIP/Git 来源，并按勾选项入库。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, LegacyLocations, PreviewModifiedDiff, PreviewSource},
    library::{ArchiveOrigin, LibraryOrigin},
    library_revisions::{
        has_skill_manifest, read_index, source_within_isolation, AddOutcome, RevisionIntegrity,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSource {
    pub kind: String,
    pub input: String,
    pub location: String,
    #[serde(rename = "ref")]
    pub git_ref: Option<String>,
    pub subpath: Option<String>,
    pub commit: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportScan {
    pub source: ImportSource,
    pub skills: Vec<ImportCandidate>,
}

/// 一个依赖目录的提示；只是提示，内容仍整份处理。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyDir {
    pub path: String,
    pub files: usize,
}

/// 常见的依赖目录名；只在扫描时提示，不改变导入内容。
const DEPENDENCY_DIR_NAMES: [&str; 4] = ["node_modules", "bower_components", ".venv", "venv"];
/// 文件少于这个数不值得打扰。
const DEPENDENCY_FILE_HINT_LIMIT: usize = 200;

/// 找出技能里值得提示的依赖目录；根目录本身可以是链接，里面的链接不跟随。
pub(crate) fn dependency_dirs(skill: &Path) -> Vec<DependencyDir> {
    let mut found = Vec::new();
    let mut walk = walkdir::WalkDir::new(skill)
        .min_depth(1)
        .sort_by_file_name()
        .into_iter();
    while let Some(entry) = walk.next() {
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name().to_string_lossy();
        if !entry.file_type().is_dir() || !DEPENDENCY_DIR_NAMES.contains(&name.as_ref()) {
            continue;
        }
        walk.skip_current_dir();
        let files = walkdir::WalkDir::new(entry.path())
            .into_iter()
            .flatten()
            .filter(|entry| entry.file_type().is_file())
            .count();
        if files >= DEPENDENCY_FILE_HINT_LIMIT {
            found.push(DependencyDir {
                path: entry
                    .path()
                    .strip_prefix(skill)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .replace('\\', "/"),
                files,
            });
        }
    }
    found
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCandidate {
    pub path: String,
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub location: String,
    pub selected: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<DependencyDir>,
    pub existing_skill: Option<String>,
    #[serde(skip)]
    pub(crate) real_dir: PathBuf,
    #[serde(skip)]
    pub(crate) container_path: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareOutcome {
    pub source: ImportSource,
    pub items: Vec<CompareItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareItem {
    pub path: String,
    pub name: String,
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
    pub location: String,
    pub(crate) origin: LibraryOrigin,
    pub existing_skill: String,
    pub identical: Option<IdenticalRevision>,
    pub options: Vec<String>,
    pub suggested: CompareSuggested,
    pub comparisons: Vec<VariantComparison>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdenticalRevision {
    pub variant: String,
    pub version: String,
    pub revision: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareSuggested {
    pub variant: String,
    pub separate: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantComparison {
    pub variant: String,
    pub targets: Vec<String>,
    pub version: String,
    pub version_inferred: bool,
    pub revision: String,
    pub imported_at: String,
    pub(crate) origins: Vec<LibraryOrigin>,
    pub integrity: RevisionIntegrity,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<PreviewModifiedDiff>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDecision {
    pub path: String,
    pub choice: DecisionChoice,
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecisionChoice {
    History,
    Variant,
    Separate,
}

impl DecisionChoice {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::Variant => "variant",
            Self::Separate => "separate",
        }
    }
}

/// 解析 CLI 的 <路径>=<history|variant|separate>[:<名称>]；`=` 与 `:` 均只取第一个。
pub fn parse_decision(text: &str) -> AppResult<ImportDecision> {
    let Some((path, decision)) = text.split_once('=') else {
        return Err(AppError::Message(format!(
            "--decide 格式应为 <路径>=<history|variant|separate>[:<名称>]：{text}"
        )));
    };
    let (choice, name) = match decision.split_once(':') {
        Some((choice, name)) => (choice, Some(name.to_string())),
        None => (decision, None),
    };
    let choice = match choice {
        "history" => DecisionChoice::History,
        "variant" => DecisionChoice::Variant,
        "separate" => DecisionChoice::Separate,
        _ => {
            return Err(AppError::Message(format!(
                "--decide 选择必须是 history、variant 或 separate：{text}"
            )))
        }
    };
    if path.is_empty() {
        return Err(AppError::Message(format!("--decide 路径不能为空：{text}")));
    }
    Ok(ImportDecision {
        path: path.to_string(),
        choice,
        name,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub source: ImportSource,
    pub imported: Vec<ImportedSkill>,
    pub pending: Vec<PendingImport>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSkill {
    pub path: String,
    #[serde(flatten)]
    pub outcome: AddOutcome,
    pub decision: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingImport {
    pub path: String,
    pub name: String,
    pub existing_skill: String,
    pub options: Vec<String>,
}

struct ImportTempDir {
    root: PathBuf,
}

impl Drop for ImportTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct PreparedSource {
    source: ImportSource,
    scan_root: PathBuf,
    scan_prefix: Option<String>,
    _temp: Option<ImportTempDir>,
}

fn absolute_string(path: &Path) -> AppResult<String> {
    Ok(std::path::absolute(path)?.to_string_lossy().to_string())
}

fn scan_directories(root: &Path) -> Vec<(String, PathBuf)> {
    if has_skill_manifest(root) {
        return vec![(".".to_string(), root.to_path_buf())];
    }

    fn walk(current: &Path, root: &Path, depth: usize, found: &mut Vec<(String, PathBuf)>) {
        if depth > 3 {
            return;
        }
        let Ok(entries) = fs::read_dir(current) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "node_modules" || name == "target" || name == "dist"
            {
                continue;
            }
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if has_skill_manifest(&path) {
                found.push((relative, path));
            } else {
                walk(&path, root, depth + 1, found);
            }
        }
    }

    let mut found = Vec::new();
    walk(root, root, 0, &mut found);
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn looks_like_git_url(input: &str) -> bool {
    if input.starts_with('-')
        || input
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return false;
    }
    if ["file://", "https://", "http://", "ssh://", "git://"]
        .iter()
        .any(|prefix| input.starts_with(prefix))
    {
        return true;
    }
    input
        .split_once('@')
        .and_then(|(user, rest)| {
            (!user.is_empty() && !user.contains('/'))
                .then_some(rest)
                .and_then(|rest| rest.split_once(':'))
                .filter(|(host, path)| !host.is_empty() && !host.contains('/') && !path.is_empty())
        })
        .is_some()
}

fn create_temp_dir(leaf: &str) -> AppResult<(ImportTempDir, PathBuf)> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let root = std::env::temp_dir().join(format!("skills-manager-import-{}", &id[..8]));
    let target = root.join(leaf);
    fs::create_dir_all(&target)?;
    Ok((ImportTempDir { root }, target))
}

fn zip_entry_is_unsafe(normalized: &str) -> bool {
    normalized.starts_with('/')
        || normalized
            .as_bytes()
            .get(1)
            .is_some_and(|byte| *byte == b':')
            && normalized
                .as_bytes()
                .first()
                .is_some_and(|byte| byte.is_ascii_alphabetic())
        || normalized.split('/').any(|part| part == "..")
        || normalized.contains('\0')
}

fn zip_file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("archive")
        .to_string()
}

fn prepare_zip(input: &str, path: &Path) -> AppResult<PreparedSource> {
    const MAX_ZIP_BYTES: u64 = 100 * 1024 * 1024;

    source_within_isolation(path)?;
    let location = absolute_string(path)?;
    if fs::metadata(path)?.len() > MAX_ZIP_BYTES {
        return Err(AppError::Message(
            "ZIP 文件超过 100 MiB 上限；资源库未改动".to_string(),
        ));
    }
    let bytes = fs::read(path)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.as_slice()))
        .map_err(|_| AppError::Message("来源文件不是有效的 ZIP".to_string()))?;
    for index in 0..archive.len() {
        let file = archive
            .by_index(index)
            .map_err(|_| AppError::Message("来源文件不是有效的 ZIP".to_string()))?;
        let raw = String::from_utf8_lossy(file.name_raw()).to_string();
        let normalized = raw.replace('\\', "/");
        if zip_entry_is_unsafe(&normalized) || file.enclosed_name().is_none() {
            return Err(AppError::Message(format!(
                "ZIP 含不安全的条目（路径穿越或绝对路径）：{raw}；未写出任何文件，资源库未改动"
            )));
        }
    }

    let (temp, scan_root) = create_temp_dir(&zip_file_stem(path))?;
    crate::sync::unpack_zip_to_dir(&bytes, &scan_root)?;
    Ok(PreparedSource {
        source: ImportSource {
            kind: "zip".to_string(),
            input: input.to_string(),
            location,
            git_ref: None,
            subpath: None,
            commit: None,
        },
        scan_root,
        scan_prefix: None,
        _temp: Some(temp),
    })
}

fn prepare_folder(input: &str, path: &Path) -> AppResult<PreparedSource> {
    source_within_isolation(path)?;
    let location = absolute_string(path)?;
    Ok(PreparedSource {
        source: ImportSource {
            kind: "folder".to_string(),
            input: input.to_string(),
            location: location.clone(),
            git_ref: None,
            subpath: None,
            commit: None,
        },
        scan_root: PathBuf::from(location),
        scan_prefix: None,
        _temp: None,
    })
}

struct GitInput {
    clone_url: String,
    git_ref: Option<String>,
    subpath: Option<String>,
}

fn split_git_marker(input: &str) -> Option<(usize, &'static str)> {
    let mut best: Option<(usize, &'static str)> = None;
    for marker in ["/-/tree/", "/-/blob/", "/tree/", "/blob/", "/src/branch/"] {
        if let Some(position) = input.find(marker) {
            if best.is_none_or(|(best_position, _)| position < best_position) {
                best = Some((position, marker));
            }
        }
    }
    best
}

fn validate_git_subpath(subpath: &str) -> bool {
    !subpath.is_empty()
        && subpath
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn parse_git_input(input: &str) -> AppResult<GitInput> {
    let invalid = || AppError::Message(format!("来源不存在，也不是可识别的 Git URL：{input}"));
    let Some((position, marker)) = split_git_marker(input) else {
        return Ok(GitInput {
            clone_url: input.to_string(),
            git_ref: None,
            subpath: None,
        });
    };
    let clone_url = input[..position].to_string();
    if clone_url.is_empty() {
        return Err(invalid());
    }
    let rest = &input[position + marker.len()..];
    let (reference, remainder) = match rest.split_once('/') {
        Some((reference, remainder)) => (reference, remainder),
        None => (rest, ""),
    };
    if reference.is_empty()
        || reference.starts_with('-')
        || reference.contains("..")
        || reference
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(invalid());
    }
    let mut subpath = remainder.trim_end_matches('/').to_string();
    if marker.contains("/blob/") {
        if let Some((parent, file_name)) = subpath.rsplit_once('/') {
            if ["SKILL.md", "skill.json", "skill.yaml", "skill.yml"].contains(&file_name) {
                subpath = parent.to_string();
            }
        } else if ["SKILL.md", "skill.json", "skill.yaml", "skill.yml"].contains(&subpath.as_str())
        {
            subpath.clear();
        }
    }
    let subpath = if subpath.is_empty() {
        None
    } else {
        if !validate_git_subpath(&subpath) {
            return Err(invalid());
        }
        Some(subpath)
    };
    Ok(GitInput {
        clone_url,
        git_ref: Some(reference.to_string()),
        subpath,
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &text[index + 1..index + 3];
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let path = if rest.starts_with('/') {
        rest
    } else {
        rest.split_once('/').map(|(_, path)| path).unwrap_or("")
    };
    let decoded = percent_decode(path);
    #[cfg(windows)]
    {
        let bytes = decoded.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            return Some(PathBuf::from(&decoded[1..]));
        }
    }
    Some(PathBuf::from(decoded))
}

fn git_repo_name(clone_url: &str) -> String {
    let trimmed = clone_url.trim_end_matches('/');
    let last = trimmed
        .rsplit('/')
        .next()
        .or_else(|| trimmed.rsplit(':').next())
        .unwrap_or("repository");
    let last = if last == trimmed && trimmed.contains(':') {
        trimmed.rsplit(':').next().unwrap_or(last)
    } else {
        last
    };
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.is_empty() {
        "repository".to_string()
    } else {
        name.to_string()
    }
}

fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut current = Some(path);
    while let Some(candidate) = current {
        if candidate.exists() {
            return Some(candidate.to_path_buf());
        }
        current = candidate.parent();
    }
    None
}

fn git_failure(stderr: &[u8], stdout: &[u8]) -> AppError {
    let detail = String::from_utf8_lossy(stderr).trim().to_string();
    let detail = if detail.is_empty() {
        String::from_utf8_lossy(stdout).trim().to_string()
    } else {
        detail
    };
    AppError::Message(format!("Git 拉取失败：{detail}；资源库未改动"))
}

pub(crate) struct ClonedRepository {
    pub(crate) clone_dir: PathBuf,
    pub(crate) commit: String,
    _temp: ImportTempDir,
}

fn stable_git_failure(stderr: &[u8], stdout: &[u8], clone_dir: &Path) -> AppError {
    let error = git_failure(stderr, stdout);
    let clone_path = clone_dir.to_string_lossy().to_string();
    match error {
        AppError::Message(message) => AppError::Message(message.replace(&clone_path, "<临时目录>")),
        other => other,
    }
}

/// 克隆 Git 仓库到临时目录并解析 HEAD；临时目录随返回值 Drop 清理。
pub(crate) fn clone_repository(
    clone_url: &str,
    git_ref: Option<&str>,
) -> AppResult<ClonedRepository> {
    if let Some(local) = file_url_path(clone_url) {
        if crate::isolation::is_active() {
            let Some(existing) = nearest_existing_ancestor(&local) else {
                return Err(AppError::Message(format!(
                    "隔离模式下只能从隔离根目录内入库：{}（没有已存在的祖先目录）",
                    local.display()
                )));
            };
            source_within_isolation(&existing)?;
        }
    }

    let repo_name = git_repo_name(clone_url);
    let (temp, clone_dir) = create_temp_dir(&repo_name)?;
    let mut command = crate::util::command_no_window("git");
    command
        .arg("clone")
        .arg("--quiet")
        .arg("--depth")
        .arg("1")
        .arg("--no-tags");
    if let Some(reference) = git_ref {
        command.arg("--branch").arg(reference);
    }
    command
        .arg("--")
        .arg(clone_url)
        .arg(&clone_dir)
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = command.output()?;
    if !output.status.success() {
        return Err(stable_git_failure(
            &output.stderr,
            &output.stdout,
            &clone_dir,
        ));
    }

    let mut revparse = crate::util::command_no_window("git");
    revparse
        .arg("-C")
        .arg(&clone_dir)
        .arg("rev-parse")
        .arg("HEAD")
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = revparse.output()?;
    if !output.status.success() {
        return Err(stable_git_failure(
            &output.stderr,
            &output.stdout,
            &clone_dir,
        ));
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(ClonedRepository {
        clone_dir,
        commit,
        _temp: temp,
    })
}

fn prepare_git(input: &str) -> AppResult<PreparedSource> {
    let parsed = parse_git_input(input)?;
    let cloned = clone_repository(&parsed.clone_url, parsed.git_ref.as_deref())?;
    let scan_root = parsed
        .subpath
        .as_ref()
        .map(|subpath| cloned.clone_dir.join(subpath))
        .unwrap_or_else(|| cloned.clone_dir.clone());
    if let Some(subpath) = &parsed.subpath {
        if !scan_root.is_dir() {
            return Err(AppError::Message(format!(
                "仓库中不存在子目录 {subpath}；资源库未改动"
            )));
        }
    }

    Ok(PreparedSource {
        source: ImportSource {
            kind: "git".to_string(),
            input: input.to_string(),
            location: parsed.clone_url,
            git_ref: parsed.git_ref,
            subpath: parsed.subpath.clone(),
            commit: Some(cloned.commit),
        },
        scan_root,
        scan_prefix: parsed.subpath,
        _temp: Some(cloned._temp),
    })
}

fn prepare_source(input: &str) -> AppResult<PreparedSource> {
    let path = Path::new(input);
    if path.is_dir() {
        return prepare_folder(input, path);
    }
    if path.is_file() {
        return prepare_zip(input, path);
    }
    if looks_like_git_url(input) {
        return prepare_git(input);
    }
    Err(AppError::Message(format!(
        "来源不存在，也不是可识别的 Git URL：{input}"
    )))
}

fn join_container_path(prefix: Option<&str>, relative: &str) -> Option<String> {
    match (prefix, relative) {
        (Some(prefix), ".") => Some(prefix.to_string()),
        (None, ".") => None,
        (Some(prefix), relative) => Some(format!("{prefix}/{relative}")),
        (None, relative) => Some(relative.to_string()),
    }
}

fn container_location(base: &str, container_path: Option<&str>) -> String {
    container_path.map_or_else(
        || base.to_string(),
        |relative| format!("{base}!/{relative}"),
    )
}

fn scan_prepared(loc: &LegacyLocations, input: &str) -> AppResult<(ImportScan, PreparedSource)> {
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let prepared = prepare_source(input)?;
    let index = read_index(loc)?;
    let mut skills = Vec::new();
    for (relative, directory) in scan_directories(&prepared.scan_root) {
        let (name, version, description, _) =
            crate::skill_scan::read_agent_skill_info(&directory, false);
        let normalized = crate::util::normalize_title(&name);
        let existing_skill = index
            .skills
            .iter()
            .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
            .map(|skill| skill.name.clone());
        let container_path = join_container_path(prepared.scan_prefix.as_deref(), &relative);
        let location = if prepared.source.kind == "folder" {
            absolute_string(&directory)?
        } else {
            container_location(&prepared.source.location, container_path.as_deref())
        };
        skills.push(ImportCandidate {
            path: relative,
            name,
            description,
            version,
            location,
            selected: false,
            dependencies: dependency_dirs(&directory),
            existing_skill,
            real_dir: directory,
            container_path,
        });
    }
    skills.sort_by(|a, b| a.path.cmp(&b.path));
    if skills.is_empty() {
        return Err(AppError::Message(
            "未在来源中发现技能（识别规则：目录含 SKILL.md、skill.json、skill.yaml 或 skill.yml）；资源库未改动"
                .to_string(),
        ));
    }
    Ok((
        ImportScan {
            source: prepared.source.clone(),
            skills,
        },
        prepared,
    ))
}

/// 只读扫描导入来源。
pub fn scan_import(loc: &LegacyLocations, input: &str) -> AppResult<ImportScan> {
    Ok(scan_prepared(loc, input)?.0)
}

/// 来源里的一个技能，以及资源库是否已有同样的内容。
pub(crate) struct SourceSkill {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) revision: String,
    pub(crate) existing_skill: Option<String>,
    pub(crate) in_library: bool,
}

/// 这个技能能否完整写进本机。ZIP 解包时已整包查过；Git 还要核对检出时是否丢了文件。
fn reject_unstorable(
    loc: &LegacyLocations,
    candidate: &ImportCandidate,
    source: &ImportSource,
) -> AppResult<()> {
    crate::storable_names::reject_unstorable_tree(&candidate.real_dir, &loc.data_dir.join("library"))?;
    if source.kind == "git" {
        crate::storable_names::reject_lossy_checkout(&candidate.real_dir)?;
    }
    Ok(())
}

/// 只读扫描来源，并核对每个技能的内容指纹。
pub(crate) fn identify_source(loc: &LegacyLocations, input: &str) -> AppResult<Vec<SourceSkill>> {
    let (scan, _prepared) = scan_prepared(loc, input)?;
    let index = read_index(loc)?;
    scan.skills
        .iter()
        .map(|candidate| {
            reject_unstorable(loc, candidate, &scan.source)?;
            let revision = crate::legacy_migration::revision_fingerprint(&candidate.real_dir)?;
            let in_library = index
                .skills
                .iter()
                .filter(|skill| Some(&skill.name) == candidate.existing_skill.as_ref())
                .any(|skill| find_revision_in_skill(skill, &revision).is_some());
            Ok(SourceSkill {
                path: candidate.path.clone(),
                name: candidate.name.clone(),
                folder: leaf_name(candidate),
                revision,
                existing_skill: candidate.existing_skill.clone(),
                in_library,
            })
        })
        .collect()
}

fn origin_for(candidate: &ImportCandidate, source: &ImportSource) -> LibraryOrigin {
    match source.kind.as_str() {
        "zip" => LibraryOrigin {
            legacy_dir: None,
            source: None,
            folder: None,
            archive: Some(ArchiveOrigin {
                path: source.location.clone(),
                entry: candidate.container_path.clone(),
            }),
            derived_from: None,
        },
        "git" => LibraryOrigin {
            legacy_dir: None,
            source: Some(PreviewSource {
                source_url: source.location.clone(),
                relative_path: candidate.container_path.clone(),
                git_ref: source.git_ref.clone(),
                commit: source.commit.clone(),
            }),
            folder: None,
            archive: None,
            derived_from: None,
        },
        _ => LibraryOrigin {
            legacy_dir: None,
            source: None,
            folder: Some(
                std::path::absolute(&candidate.real_dir)
                    .map(|path| path.to_string_lossy().to_string())
                    .unwrap_or_else(|_| candidate.real_dir.to_string_lossy().to_string()),
            ),
            archive: None,
            derived_from: None,
        },
    }
}

fn revision_content_dir(loc: &LegacyLocations, revision: &str) -> Option<PathBuf> {
    let hex = revision.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit())).then(|| {
        loc.data_dir
            .join("library/revisions")
            .join(hex)
            .join("content")
    })
}

fn find_identical_revision<'a>(
    skill: &'a crate::library::LibrarySkill,
    revision: &str,
) -> Option<(&'a str, &'a str)> {
    skill.variants.iter().find_map(|variant| {
        variant
            .versions
            .iter()
            .flat_map(|version| {
                version
                    .revisions
                    .iter()
                    .map(move |entry| (version.version.as_str(), entry))
            })
            .find(|(_, entry)| entry.revision == revision)
            .map(|(version, _)| (variant.name.as_str(), version))
    })
}

/// 只读比较导入来源中的同名项：已有修订为 base，候选目录为 other。
pub fn compare_import(
    loc: &LegacyLocations,
    input: &str,
    paths: Option<&[String]>,
) -> AppResult<CompareOutcome> {
    let (scan, prepared) = scan_prepared(loc, input)?;
    let index = read_index(loc)?;
    let same_name: Vec<&ImportCandidate> = scan
        .skills
        .iter()
        .filter(|skill| skill.existing_skill.is_some())
        .collect();
    let chosen: Vec<&ImportCandidate> = match paths {
        None => same_name,
        Some(paths) => {
            let mut out = Vec::new();
            for path in paths {
                let candidate = scan
                    .skills
                    .iter()
                    .find(|skill| &skill.path == path)
                    .ok_or_else(|| {
                        AppError::Message(format!("比较路径不在扫描结果中：{path}；资源库未改动"))
                    })?;
                if candidate.existing_skill.is_none() {
                    return Err(AppError::Message(format!(
                        "比较路径不是同名项：{path}；资源库未改动"
                    )));
                }
                out.push(candidate);
            }
            out
        }
    };

    let mut items = Vec::new();
    for candidate in chosen {
        reject_unstorable(loc, candidate, &scan.source)?;
        let existing_skill = candidate
            .existing_skill
            .as_ref()
            .expect("同名项已过滤")
            .clone();
        let normalized = crate::util::normalize_title(&existing_skill);
        let existing = index
            .skills
            .iter()
            .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
            .ok_or_else(|| {
                AppError::Message(format!("资源库中没有名为「{existing_skill}」的 Skill"))
            })?;
        let revision = crate::legacy_migration::revision_fingerprint(&candidate.real_dir)?;
        let identical = find_identical_revision(existing, &revision).map(|(variant, version)| {
            IdenticalRevision {
                variant: variant.to_string(),
                version: version.to_string(),
                revision: revision.clone(),
            }
        });
        let base = leaf_name(candidate);
        let suggested_variant = unique_name(&base, |name| {
            let normalized = crate::util::normalize_title(name);
            existing
                .variants
                .iter()
                .any(|variant| crate::util::normalize_title(&variant.name) == normalized)
        });
        let suggested_separate = unique_name(&base, |name| {
            let normalized = crate::util::normalize_title(name);
            index
                .skills
                .iter()
                .any(|skill| crate::util::normalize_title(&skill.name) == normalized)
        });

        let mut comparisons = Vec::new();
        for variant in &existing.variants {
            let mut latest: Option<(
                &crate::library::LibraryVersion,
                &crate::library::LibraryRevision,
            )> = None;
            for version in &variant.versions {
                for entry in &version.revisions {
                    let replace = latest.is_none_or(|(latest_version, latest_entry)| {
                        crate::library_recommend::compare_timestamps(
                            &entry.imported_at,
                            &latest_entry.imported_at,
                        )
                        .then_with(|| {
                            crate::library_recommend::compare_versions(
                                &version.version,
                                &latest_version.version,
                            )
                        })
                        .then_with(|| entry.revision.cmp(&latest_entry.revision))
                            == std::cmp::Ordering::Greater
                    });
                    if replace {
                        latest = Some((version, entry));
                    }
                }
            }
            let Some((version, entry)) = latest else {
                continue;
            };
            let integrity = crate::library_revisions::revision_integrity(loc, &entry.revision);
            let (added, removed, modified) = if integrity == RevisionIntegrity::Ok {
                let base_dir = revision_content_dir(loc, &entry.revision).ok_or_else(|| {
                    AppError::Message(format!("修订编号格式无效：{}", entry.revision))
                })?;
                crate::legacy_migration::content_diff(&base_dir, &candidate.real_dir)?
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            comparisons.push(VariantComparison {
                variant: variant.name.clone(),
                targets: variant.targets.clone(),
                version: version.version.clone(),
                version_inferred: version.version_inferred,
                revision: entry.revision.clone(),
                imported_at: entry.imported_at.clone(),
                origins: entry.origins.clone(),
                integrity,
                added,
                removed,
                modified,
            });
        }

        let version_inferred = candidate.version.is_none();
        items.push(CompareItem {
            path: candidate.path.clone(),
            name: candidate.name.clone(),
            version: candidate
                .version
                .clone()
                .unwrap_or_else(|| "1.0.0".to_string()),
            version_inferred,
            revision,
            location: candidate.location.clone(),
            origin: origin_for(candidate, &prepared.source),
            existing_skill,
            identical,
            options: vec![
                "history".to_string(),
                "variant".to_string(),
                "separate".to_string(),
            ],
            suggested: CompareSuggested {
                variant: suggested_variant,
                separate: suggested_separate,
            },
            comparisons,
        });
    }
    Ok(CompareOutcome {
        source: scan.source,
        items,
    })
}

fn valid_decision_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.chars().any(|ch| ch.is_control())
}

fn leaf_name(candidate: &ImportCandidate) -> String {
    candidate
        .real_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(&candidate.name)
        .to_string()
}

fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    for suffix in 2.. {
        let candidate = format!("{base}-{suffix}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn find_revision_in_skill<'a>(
    skill: &'a crate::library::LibrarySkill,
    revision: &str,
) -> Option<&'a str> {
    skill.variants.iter().find_map(|variant| {
        variant
            .versions
            .iter()
            .flat_map(|version| version.revisions.iter())
            .any(|entry| entry.revision == revision)
            .then_some(variant.name.as_str())
    })
}

fn decision_error(reason: impl std::fmt::Display) -> AppError {
    AppError::Message(format!("--decide 无效：{reason}；资源库未改动"))
}

/// 重新扫描来源并只导入勾选项；预检失败时整体拒绝、零写入。
pub fn import_selected(
    loc: &LegacyLocations,
    input: &str,
    selected: &[String],
    decisions: &[ImportDecision],
) -> AppResult<ImportOutcome> {
    let (scan, prepared) = scan_prepared(loc, input)?;
    if selected.is_empty() {
        return Err(AppError::Message(
            "未勾选任何技能，未导入任何内容；先用 library-scan 查看扫描结果".to_string(),
        ));
    }
    let wanted: BTreeSet<&str> = selected.iter().map(String::as_str).collect();
    let available: BTreeSet<&str> = scan
        .skills
        .iter()
        .map(|skill| skill.path.as_str())
        .collect();
    let unknown: Vec<&str> = wanted.difference(&available).copied().collect();
    if !unknown.is_empty() {
        return Err(AppError::Message(format!(
            "勾选路径不在扫描结果中：{}；可选路径：{}；资源库未改动",
            unknown.join("、"),
            scan.skills
                .iter()
                .map(|skill| skill.path.as_str())
                .collect::<Vec<_>>()
                .join("、")
        )));
    }

    let chosen: Vec<&ImportCandidate> = scan
        .skills
        .iter()
        .filter(|skill| wanted.contains(skill.path.as_str()))
        .collect();
    for skill in &chosen {
        reject_unstorable(loc, skill, &scan.source)?;
    }
    let initial_index = read_index(loc)?;
    let mut decision_by_path: BTreeMap<&str, &ImportDecision> = BTreeMap::new();
    for decision in decisions {
        if decision_by_path
            .insert(decision.path.as_str(), decision)
            .is_some()
        {
            return Err(decision_error(format!(
                "路径 {} 重复指定处理方式",
                decision.path
            )));
        }
    }
    let mut explicit_variants: BTreeMap<(String, String), &str> = BTreeMap::new();
    let mut explicit_separates: BTreeMap<String, &str> = BTreeMap::new();
    for decision in decisions {
        if !wanted.contains(decision.path.as_str()) {
            return Err(decision_error(format!(
                "路径 {} 未用 --select 勾选",
                decision.path
            )));
        }
        let candidate = chosen
            .iter()
            .find(|skill| skill.path == decision.path)
            .expect("勾选路径已校验");
        let Some(existing_skill) = &candidate.existing_skill else {
            return Err(decision_error(format!(
                "路径 {} 在资源库中没有同名 Skill",
                decision.path
            )));
        };
        if let Some(name) = &decision.name {
            if !valid_decision_name(name) {
                return Err(decision_error(format!("名称为空或含控制字符：{name:?}")));
            }
        }
        let skill = initial_index
            .skills
            .iter()
            .find(|skill| {
                crate::util::normalize_title(&skill.name)
                    == crate::util::normalize_title(existing_skill)
            })
            .expect("扫描同名索引");
        match decision.choice {
            DecisionChoice::History => {
                let variant = decision.name.as_deref().unwrap_or("general");
                let wanted_variant = crate::util::normalize_title(variant);
                if !skill
                    .variants
                    .iter()
                    .any(|entry| crate::util::normalize_title(&entry.name) == wanted_variant)
                {
                    return Err(decision_error(format!(
                        "history 指定的变体不存在：{variant}"
                    )));
                }
            }
            DecisionChoice::Variant => {
                if let Some(name) = &decision.name {
                    let normalized = crate::util::normalize_title(name);
                    if skill
                        .variants
                        .iter()
                        .any(|entry| crate::util::normalize_title(&entry.name) == normalized)
                    {
                        return Err(decision_error(format!(
                            "variant 名称与该 Skill 已有变体重名：{name}"
                        )));
                    }
                    let key = (crate::util::normalize_title(&skill.name), normalized);
                    if let Some(previous) = explicit_variants.insert(key, &decision.path) {
                        return Err(decision_error(format!(
                            "同批两个 variant 显式名称冲突：{}、{}",
                            previous, decision.path
                        )));
                    }
                }
            }
            DecisionChoice::Separate => {
                if let Some(name) = &decision.name {
                    let normalized = crate::util::normalize_title(name);
                    if initial_index
                        .skills
                        .iter()
                        .any(|entry| crate::util::normalize_title(&entry.name) == normalized)
                    {
                        return Err(decision_error(format!(
                            "separate 名称与已有 Skill 重名：{name}"
                        )));
                    }
                    if let Some(conflict) = chosen.iter().find(|entry| {
                        entry.existing_skill.is_none()
                            && crate::util::normalize_title(&entry.name) == normalized
                    }) {
                        return Err(decision_error(format!(
                            "separate 名称与同批新 Skill 重名：{}（{}）",
                            name, conflict.path
                        )));
                    }
                    if let Some(previous) = explicit_separates.insert(normalized, &decision.path) {
                        return Err(decision_error(format!(
                            "同批两个 separate 显式名称冲突：{}、{}",
                            previous, decision.path
                        )));
                    }
                }
            }
        }
    }

    let mut names: BTreeMap<String, &str> = BTreeMap::new();
    for skill in &chosen {
        if skill.existing_skill.is_some() {
            continue;
        }
        let normalized = crate::util::normalize_title(&skill.name);
        if let Some(previous) = names.insert(normalized, &skill.path) {
            return Err(AppError::Message(format!(
                "勾选项之间存在规范化同名 Skill「{}」（{}、{}），未做任何改动",
                skill.name, previous, skill.path
            )));
        }
    }

    let mut processing_order: Vec<&ImportCandidate> = chosen
        .iter()
        .filter(|skill| skill.existing_skill.is_none())
        .copied()
        .collect();
    processing_order.extend(
        chosen
            .iter()
            .filter(|skill| skill.existing_skill.is_some())
            .copied(),
    );

    let mut imported = Vec::new();
    let mut pending = Vec::new();
    for skill in processing_order {
        let Some(existing_skill) = &skill.existing_skill else {
            let outcome = crate::library_revisions::add_to_library_at(
                loc,
                &crate::library_revisions::AddRequest {
                    source: skill.real_dir.clone(),
                    skill: None,
                    origin: Some(origin_for(skill, &prepared.source)),
                },
                &crate::library_revisions::AddTarget::Default,
            )?;
            imported.push(ImportedSkill {
                path: skill.path.clone(),
                outcome,
                decision: None,
            });
            continue;
        };

        let current_index = read_index(loc)?;
        let normalized_existing = crate::util::normalize_title(existing_skill);
        let existing = current_index
            .skills
            .iter()
            .find(|entry| crate::util::normalize_title(&entry.name) == normalized_existing)
            .ok_or_else(|| {
                AppError::Message(format!("资源库中没有名为「{existing_skill}」的 Skill"))
            })?;
        let fingerprint = crate::legacy_migration::revision_fingerprint(&skill.real_dir)?;
        let duplicate_variant = find_revision_in_skill(existing, &fingerprint).map(str::to_string);
        let decision = decision_by_path.get(skill.path.as_str()).copied();
        let (target, decision_text) = if let Some(variant) = duplicate_variant {
            (
                crate::library_revisions::AddTarget::ExistingVariant {
                    skill: existing.name.clone(),
                    variant,
                },
                None,
            )
        } else if let Some(decision) = decision {
            match decision.choice {
                DecisionChoice::History => {
                    let variant = decision
                        .name
                        .clone()
                        .unwrap_or_else(|| "general".to_string());
                    (
                        crate::library_revisions::AddTarget::ExistingVariant {
                            skill: existing.name.clone(),
                            variant,
                        },
                        Some(decision.choice.as_str().to_string()),
                    )
                }
                DecisionChoice::Variant => {
                    let variant = decision.name.clone().unwrap_or_else(|| {
                        let base = leaf_name(skill);
                        unique_name(&base, |name| {
                            let normalized = crate::util::normalize_title(name);
                            existing.variants.iter().any(|variant| {
                                crate::util::normalize_title(&variant.name) == normalized
                            })
                        })
                    });
                    (
                        crate::library_revisions::AddTarget::NewVariant {
                            skill: existing.name.clone(),
                            variant,
                        },
                        Some(decision.choice.as_str().to_string()),
                    )
                }
                DecisionChoice::Separate => {
                    let name = decision.name.clone().unwrap_or_else(|| {
                        let base = leaf_name(skill);
                        unique_name(&base, |name| {
                            let normalized = crate::util::normalize_title(name);
                            current_index.skills.iter().any(|skill| {
                                crate::util::normalize_title(&skill.name) == normalized
                            })
                        })
                    });
                    (
                        crate::library_revisions::AddTarget::NewSkill { name },
                        Some(decision.choice.as_str().to_string()),
                    )
                }
            }
        } else {
            pending.push(PendingImport {
                path: skill.path.clone(),
                name: skill.name.clone(),
                existing_skill: existing.name.clone(),
                options: vec![
                    "history".to_string(),
                    "variant".to_string(),
                    "separate".to_string(),
                ],
            });
            continue;
        };

        let outcome = crate::library_revisions::add_to_library_at(
            loc,
            &crate::library_revisions::AddRequest {
                source: skill.real_dir.clone(),
                skill: None,
                origin: Some(origin_for(skill, &prepared.source)),
            },
            &target,
        )?;
        imported.push(ImportedSkill {
            path: skill.path.clone(),
            outcome,
            decision: decision_text,
        });
    }
    Ok(ImportOutcome {
        source: scan.source,
        imported,
        pending,
    })
}
