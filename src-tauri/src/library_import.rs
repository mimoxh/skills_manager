//! 统一技能导入入口：扫描文件夹/ZIP/Git 来源，并按勾选项入库。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{library_initialized, LegacyLocations, PreviewSource},
    library::{ArchiveOrigin, LibraryOrigin},
    library_revisions::{has_skill_manifest, read_index, source_within_isolation, AddOutcome},
};
use serde::Serialize;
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCandidate {
    pub path: String,
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub location: String,
    pub selected: bool,
    pub existing_skill: Option<String>,
    #[serde(skip)]
    pub(crate) real_dir: PathBuf,
    #[serde(skip)]
    pub(crate) container_path: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub source: ImportSource,
    pub imported: Vec<ImportedSkill>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSkill {
    pub path: String,
    #[serde(flatten)]
    pub outcome: AddOutcome,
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

fn prepare_git(input: &str) -> AppResult<PreparedSource> {
    let parsed = parse_git_input(input)?;
    if let Some(local) = file_url_path(&parsed.clone_url) {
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

    let repo_name = git_repo_name(&parsed.clone_url);
    let (temp, clone_dir) = create_temp_dir(&repo_name)?;
    let mut command = crate::util::command_no_window("git");
    command
        .arg("clone")
        .arg("--depth")
        .arg("1")
        .arg("--no-tags");
    if let Some(reference) = &parsed.git_ref {
        command.arg("--branch").arg(reference);
    }
    command
        .arg("--")
        .arg(&parsed.clone_url)
        .arg(&clone_dir)
        .env("GIT_TERMINAL_PROMPT", "0");
    let output = command.output()?;
    if !output.status.success() {
        return Err(git_failure(&output.stderr, &output.stdout));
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
        return Err(git_failure(&output.stderr, &output.stdout));
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();

    let scan_root = parsed
        .subpath
        .as_ref()
        .map(|subpath| clone_dir.join(subpath))
        .unwrap_or_else(|| clone_dir.clone());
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
            commit: Some(commit),
        },
        scan_root,
        scan_prefix: parsed.subpath,
        _temp: Some(temp),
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

/// 重新扫描来源并只导入勾选项；预检失败时整体拒绝、零写入。
pub fn import_selected(
    loc: &LegacyLocations,
    input: &str,
    selected: &[String],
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
    let mut existing = Vec::new();
    for skill in &chosen {
        if let Some(name) = &skill.existing_skill {
            existing.push((name, skill.path.as_str()));
        }
    }
    if !existing.is_empty() {
        let details = existing
            .iter()
            .map(|(name, path)| format!("「{name}」（勾选路径 {path}）"))
            .collect::<Vec<_>>()
            .join("、");
        return Err(AppError::Message(format!(
            "资源库已有同名 Skill{details}；导入不会自动合并同名技能，未做任何改动"
        )));
    }

    let mut names: BTreeMap<String, &str> = BTreeMap::new();
    for skill in &chosen {
        let normalized = crate::util::normalize_title(&skill.name);
        if let Some(previous) = names.insert(normalized, &skill.path) {
            return Err(AppError::Message(format!(
                "勾选项之间存在规范化同名 Skill「{}」（{}、{}），未做任何改动",
                skill.name, previous, skill.path
            )));
        }
    }

    let mut imported = Vec::new();
    for skill in chosen {
        let outcome = crate::library_revisions::add_to_library(
            loc,
            &crate::library_revisions::AddRequest {
                source: skill.real_dir.clone(),
                skill: None,
                origin: Some(origin_for(skill, &prepared.source)),
            },
        )?;
        imported.push(ImportedSkill {
            path: skill.path.clone(),
            outcome,
        });
    }
    Ok(ImportOutcome {
        source: scan.source,
        imported,
    })
}
