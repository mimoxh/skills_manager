//! Harness 目录里已有、但没有安装记录的副本：只读列出，让各处如实显示。
//!
//! 归属依次看接管登记、内容指纹、名称；只凭名称对上的一律标成内容不同。
//! 能不能登记仍由 `cannot_manage_reason` 与登记预览决定，这里只负责说清现状。

use crate::{
    error::AppResult,
    harness_takeover::{cannot_manage_reason, TakeoverRecord},
    legacy_migration::{revision_fingerprint, LegacyLocations},
    library::LibraryIndex,
    library_install::{contained_in_isolation, sanitize_component, InstallRecord, LocalHarness},
    library_revisions::has_skill_manifest,
    util::normalize_title,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::SystemTime,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopy {
    pub skill: String,
    pub target: String,
    pub target_name: String,
    pub agent_id: String,
    pub path: String,
    /// 是链接时的指向；真实目录没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// registrable / linked / renamed / modified / unreadable
    pub state: String,
    pub reason: String,
    /// 内容是否等于资源库里该 Skill 的某个修订；没有读到内容时不下结论。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_content: Option<bool>,
    /// 现在的内容是否接管过；没接管过的要先接管才能登记。
    pub taken_over: bool,
}

#[derive(Default)]
pub(crate) struct Listing {
    pub(crate) copies: Vec<LocalCopy>,
    /// 整个目录读不出来的 Harness：agent id → 原因。
    pub(crate) unreadable: BTreeMap<String, String>,
}

/// 资源库里能用来认领副本的内容。
struct Library {
    /// 规范化名称 → 资源库里的名称。
    names: BTreeMap<String, String>,
    /// 修订 → 含有该修订的 Skill。
    revisions: BTreeMap<String, BTreeSet<String>>,
}

impl Library {
    fn new(index: &LibraryIndex) -> Self {
        let mut names = BTreeMap::new();
        let mut revisions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for skill in &index.skills {
            names.insert(normalize_title(&skill.name), skill.name.clone());
            for version in skill.variants.iter().flat_map(|variant| &variant.versions) {
                for revision in &version.revisions {
                    revisions
                        .entry(revision.revision.clone())
                        .or_default()
                        .insert(skill.name.clone());
                }
            }
        }
        Self { names, revisions }
    }

    fn named(&self, name: &str) -> Option<&String> {
        self.names.get(&normalize_title(name)).or_else(|| {
            // 安装目录用的是替换过特殊字符的名称。
            self.names
                .values()
                .find(|skill| sanitize_component(skill) == name)
        })
    }

    fn contains(&self, skill: &str) -> bool {
        self.names.values().any(|name| name == skill)
    }

    fn has_content(&self, skill: &str, fingerprint: &str) -> bool {
        self.revisions
            .get(fingerprint)
            .is_some_and(|skills| skills.contains(skill))
    }

    /// 接管登记 → 内容指纹 → 名称。
    fn owner(
        &self,
        taken: Option<&TakeoverRecord>,
        fingerprint: Option<&str>,
        names: &[String],
    ) -> Option<String> {
        if let Some(record) = taken.filter(|record| self.contains(&record.skill)) {
            return Some(record.skill.clone());
        }
        let named = || names.iter().find_map(|name| self.named(name));
        if let Some(skills) = fingerprint.and_then(|fingerprint| self.revisions.get(fingerprint)) {
            return named()
                .filter(|name| skills.contains(*name))
                .or_else(|| skills.first())
                .cloned();
        }
        named().cloned()
    }
}

/// 只读扫描可见 Harness；单个目录或单个 Harness 读不出来只影响它自己。
pub(crate) fn list(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    harnesses: &[LocalHarness],
    installs: &[InstallRecord],
    skill: Option<&str>,
) -> Listing {
    let library = Library::new(index);
    // 登记表读不出来时仍可按内容与名称认领；登记入口会另外报出这个错误。
    let taken = crate::harness_takeover::list_takeovers(loc).unwrap_or_default();
    let mut listing = Listing::default();
    for harness in harnesses {
        let root = Path::new(&harness.skills_path);
        let entries = match skill_dirs(root) {
            Ok(entries) => entries,
            Err(reason) => {
                listing.unreadable.insert(harness.agent_id.clone(), reason);
                continue;
            }
        };
        for path in entries {
            if installs
                .iter()
                .any(|record| record.agent_id == harness.agent_id
                    && same_place(Path::new(&record.path), &path))
            {
                continue;
            }
            let record = taken.iter().find(|record| {
                record.harness == harness.agent_id && same_place(Path::new(&record.path), &path)
            });
            if let Some(copy) = describe(&library, harness, record, &path) {
                if skill.is_none_or(|skill| skill == copy.skill) {
                    listing.copies.push(copy);
                }
            }
        }
    }
    listing.copies.sort_by(|a, b| {
        (&a.skill, &a.target, &a.agent_id, &a.path).cmp(&(
            &b.skill,
            &b.target,
            &b.agent_id,
            &b.path,
        ))
    });
    listing
}

/// 技能目录下可能是 Skill 的子目录与链接；目录还不存在就是没有。
fn skill_dirs(root: &Path) -> Result<Vec<PathBuf>, String> {
    if !contained_in_isolation(root) {
        return Err("技能目录不在隔离根目录内，未读取".to_string());
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("技能目录 {} 无法读取：{error}", root.display())),
    };
    Ok(entries
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| {
            fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.is_dir() || meta.file_type().is_symlink())
        })
        .filter(|path| !crate::maintenance_skills::is_reserved_dir(path))
        .collect())
}

/// 记录里的位置是否就是这个副本：目录写法可以不同，但不跟随副本自己的链接。
fn same_place(recorded: &Path, path: &Path) -> bool {
    if recorded == path {
        return true;
    }
    let same_name = match (recorded.file_name(), path.file_name()) {
        (Some(left), Some(right)) => {
            left == right || (cfg!(windows) && left.eq_ignore_ascii_case(right))
        }
        _ => false,
    };
    same_name
        && match (recorded.parent(), path.parent()) {
            (Some(left), Some(right)) => match (fs::canonicalize(left), fs::canonicalize(right)) {
                (Ok(left), Ok(right)) => left == right,
                _ => false,
            },
            _ => false,
        }
}

enum Content {
    Read(String),
    /// 指向隔离根目录之外：按约定不读。
    Outside,
    Failed(String),
}

fn describe(
    library: &Library,
    harness: &LocalHarness,
    taken: Option<&TakeoverRecord>,
    path: &Path,
) -> Option<LocalCopy> {
    let dir_name = path.file_name()?.to_string_lossy().into_owned();
    let link = fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_type().is_symlink())
        .then(|| {
            fs::read_link(path)
                .map(|target| target.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let (content, names) = match read_content(path) {
        Ok(None) => return None,
        Ok(Some(fingerprint)) => (Content::Read(fingerprint), vec![title(path), dir_name.clone()]),
        Err(unread) => (unread, vec![dir_name.clone()]),
    };
    let fingerprint = match &content {
        Content::Read(fingerprint) => Some(fingerprint.as_str()),
        _ => None,
    };
    let skill = library.owner(taken, fingerprint, &names)?;
    let same_content = fingerprint.map(|fingerprint| {
        library.has_content(&skill, fingerprint)
            || taken.is_some_and(|record| {
                record.skill == skill && record.fingerprint == fingerprint
            })
    });
    let (state, reason) = match (&link, &content) {
        (_, Content::Failed(error)) => ("unreadable", format!("{} 无法读取：{error}", path.display())),
        (Some(_), Content::Outside) => (
            "linked",
            "是链接，指向隔离根目录之外，未读取内容；不能登记，原件和链接保持不变".to_string(),
        ),
        (None, Content::Outside) => (
            "unreadable",
            "不在隔离根目录内，未读取内容".to_string(),
        ),
        (Some(target), Content::Read(_)) => (
            "linked",
            if same_content == Some(true) {
                format!("是链接，指向 {target}；登记后更新和卸载会改到原件，所以不能登记，原件和链接保持不变")
            } else {
                format!("是链接，指向 {target}，内容和资源库里的不同；不能登记，原件和链接保持不变")
            },
        ),
        (None, Content::Read(fingerprint)) => {
            own_folder(harness, taken, path, &dir_name, &skill, fingerprint, same_content)
        }
    };
    Some(LocalCopy {
        skill,
        target: harness.target.clone(),
        target_name: harness.target_name.clone(),
        agent_id: harness.agent_id.clone(),
        path: path.to_string_lossy().into_owned(),
        link,
        state: state.to_string(),
        reason,
        same_content,
        taken_over: taken.is_some_and(|record| Some(record.fingerprint.as_str()) == fingerprint),
    })
}

/// 真实目录（不是链接）的状态与说明。
fn own_folder(
    harness: &LocalHarness,
    taken: Option<&TakeoverRecord>,
    path: &Path,
    dir_name: &str,
    skill: &str,
    fingerprint: &str,
    same_content: Option<bool>,
) -> (&'static str, String) {
    if same_content != Some(true) {
        return (
            "modified",
            if taken.is_some() {
                "内容在接管后变过，和资源库里的不同，不能登记；想保留现在的内容，请重新接管".to_string()
            } else {
                "名称相同，但内容和资源库里的不同；想收进资源库，请先接管".to_string()
            },
        );
    }
    if cannot_manage_reason(Path::new(&harness.skills_path), skill, path).is_some() {
        return (
            "renamed",
            format!("目录名「{dir_name}」和 Skill 名称「{skill}」不一致，不能登记；改成同名目录后可重新扫描接管"),
        );
    }
    let reason = match taken.filter(|record| record.fingerprint == fingerprint) {
        Some(record) if record.status == "pending" => "已接管，登记后由本程序管理更新和卸载",
        Some(_) => "以前登记过，但没有留下安装记录；用资源库内容替换后可恢复管理",
        None => "内容和资源库里的相同，但还没有接管；先接管，再登记",
    };
    ("registrable", reason.to_string())
}

/// 内容指纹；不是 Skill 时为 `None`。隔离根目录之外的内容不读。
fn read_content(path: &Path) -> Result<Option<String>, Content> {
    let failed = |error: String| Content::Failed(error);
    let real = fs::canonicalize(path).map_err(|error| failed(error.to_string()))?;
    if !contained_in_isolation(&real) {
        return Err(Content::Outside);
    }
    fs::read_dir(&real).map_err(|error| failed(error.to_string()))?;
    if !has_skill_manifest(&real) {
        return Ok(None);
    }
    cached_fingerprint(&real)
        .map(Some)
        .map_err(|error| failed(error.to_string()))
}

/// Skill 自己写的名称；清单若是指到隔离根目录之外的链接，就不读它。
fn title(path: &Path) -> String {
    let outside = ["skill.json", "skill.yaml", "skill.yml", "SKILL.md"]
        .iter()
        .map(|name| path.join(name))
        .any(|file| fs::symlink_metadata(&file).is_ok() && !contained_in_isolation(&file));
    if outside {
        return String::new();
    }
    crate::skill_scan::read_agent_skill_info(path, false).0
}

// ── 指纹缓存 ──────────────────────────────────────────────────────────

/// 相对路径、大小、修改时间；内容没动过就不必重读全部文件。
type Stamp = Vec<(PathBuf, u64, Option<SystemTime>)>;

const CACHE_LIMIT: usize = 2000;

/// 只放在内存里、只供显示；登记时总是重新计算。
fn cached_fingerprint(dir: &Path) -> AppResult<String> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (Stamp, String)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let Some(stamp) = stamp(dir) else {
        return revision_fingerprint(dir);
    };
    if let Ok(cache) = cache.lock() {
        if let Some((known, fingerprint)) = cache.get(dir) {
            if *known == stamp {
                return Ok(fingerprint.clone());
            }
        }
    }
    let fingerprint = revision_fingerprint(dir)?;
    if let Ok(mut cache) = cache.lock() {
        if cache.len() >= CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(dir.to_path_buf(), (stamp, fingerprint.clone()));
    }
    Ok(fingerprint)
}

fn stamp(dir: &Path) -> Option<Stamp> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(dir)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.ok()?;
        let meta = fs::symlink_metadata(entry.path()).ok()?;
        files.push((
            entry.path().strip_prefix(dir).ok()?.to_path_buf(),
            meta.len(),
            meta.modified().ok(),
        ));
    }
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_fingerprint_follows_every_kind_of_change() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("notes");
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(dir.join("SKILL.md"), "一").unwrap();
        let check = |label: &str| {
            let expected = revision_fingerprint(&dir).unwrap();
            assert_eq!(cached_fingerprint(&dir).unwrap(), expected, "{label}");
            assert_eq!(cached_fingerprint(&dir).unwrap(), expected, "{label}（再读一次）");
            expected
        };
        let mut seen = BTreeSet::from([check("最初")]);
        fs::write(dir.join("SKILL.md"), "改长了的内容").unwrap();
        assert!(seen.insert(check("改内容")));
        fs::write(dir.join("docs/a.md"), "新文件").unwrap();
        assert!(seen.insert(check("加文件")));
        fs::rename(dir.join("docs/a.md"), dir.join("docs/b.md")).unwrap();
        assert!(seen.insert(check("改名")));
        fs::remove_file(dir.join("docs/b.md")).unwrap();
        assert!(!seen.insert(check("删文件")), "删掉后回到之前的内容");
    }
}
