//! 本机全部技能目录的只读清单：每个目录只扫一次，各工具按优先级引用并计数。
//! 已有、但没有安装记录的副本如实列出；资源库里没有的标成「未接管」。
//!
//! 归属依次看接管登记、内容指纹、名称；只凭名称对上的一律标成内容不同。
//! 能不能登记仍由 `cannot_manage_reason` 与登记预览决定，这里只负责说清现状。

use crate::{
    error::AppResult,
    harness_takeover::{cannot_manage_reason, TakeoverRecord},
    legacy_migration::{revision_fingerprint, LegacyLocations},
    library::LibraryIndex,
    custom_harness::dir_key,
    harness::RootKind,
    library_install::{
        contained_in_isolation, sanitize_component, unsupported_harness, InstallRecord,
        LocalHarness,
    },
    library_revisions::{
        existing_content, has_skill_manifest, revision_distributable_to, revision_integrity,
        RevisionIntegrity,
    },
    library_sync_scan::{scan_revision_content, RevisionScan},
    util::normalize_title,
    variant_verification::has_passed,
};
use serde::Serialize;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::SystemTime,
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalCopy {
    pub skill: String,
    pub target: String,
    pub target_name: String,
    pub agent_id: String,
    pub root_id: String,
    pub path: String,
    /// 是链接时的指向；真实目录没有。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// registrable / linked / renamed / modified / unmanaged / unreadable；
    /// 只读清单里是 system / builtin / isolated / foreign。
    pub state: String,
    pub reason: String,
    /// `skill` 是不是资源库里的名称；不是时就是目录里自己写的名称。
    pub in_library: bool,
    /// 内容是否等于资源库里该 Skill 的某个修订；没有读到内容时不下结论。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_content: Option<bool>,
    /// 现在的内容是否接管过；没接管过的要先接管才能登记。
    pub taken_over: bool,
}

/// 工具实际读取的一个目录；`rootId` 指向 `roots` 里的同一行。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadRootView {
    pub root_id: String,
    pub path: String,
    /// 相对这个工具的类别：own / shared / foreign / system / builtin。
    pub kind: RootKind,
    /// 从 1 开始；同名时数字小的生效。
    pub priority: usize,
    pub verified: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRootView {
    pub id: String,
    pub path: String,
    pub kind: RootKind,
    pub writable: bool,
    pub exists: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_error: Option<String>,
}

/// 一个工具实际能用到的 Skill：同一真实目录、同名的只算优先级最高的那一份。
/// `system` 与 `builtin` 单独列出，不计入 `total`。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub total: usize,
    pub direct: usize,
    pub shared: usize,
    pub foreign: usize,
    /// `total` 里资源库没有的。
    pub unmanaged: usize,
    pub system: usize,
    pub builtin: usize,
}

struct Entry {
    path: String,
    name: String,
    real: PathBuf,
    unmanaged: bool,
}

struct Root {
    id: String,
    key: String,
    path: PathBuf,
    kind: RootKind,
    writable: bool,
    isolated: bool,
    /// 副本与记录算在谁名下。
    owner: LocalHarness,
    entries: Vec<Entry>,
    read_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Listing {
    pub(crate) copies: Vec<LocalCopy>,
    /// 系统内置、应用内置、隔离目录与别家目录里的：只读。
    pub(crate) readonly: Vec<LocalCopy>,
    roots: Vec<Root>,
}

impl Listing {
    fn root(&self, path: &Path) -> Option<&Root> {
        let key = dir_key(path);
        self.roots.iter().find(|root| root.key == key)
    }

    /// 别家目录在自己那里仍是「别家」；其余以目录本身的类别为准。
    fn reads<'a>(
        &'a self,
        harness: &'a LocalHarness,
    ) -> impl Iterator<Item = (&'a Root, RootKind, &'static str)> + 'a {
        let mut seen = BTreeSet::new();
        harness.reads.iter().filter_map(move |read| {
            let root = self.root(&read.path)?;
            if !seen.insert(root.id.clone()) {
                return None;
            }
            let kind = if root.kind == RootKind::Shared {
                RootKind::Shared
            } else {
                read.kind
            };
            Some((root, kind, read.verified))
        })
    }

    pub(crate) fn root_views(&self) -> Vec<SkillRootView> {
        self.roots
            .iter()
            .map(|root| SkillRootView {
                id: root.id.clone(),
                path: root.path.to_string_lossy().into_owned(),
                kind: root.kind,
                writable: root.writable,
                exists: root.path.is_dir(),
                read_error: root.read_error.clone(),
            })
            .collect()
    }

    pub(crate) fn read_roots(&self, harness: &LocalHarness) -> Vec<ReadRootView> {
        self.reads(harness)
            .enumerate()
            .map(|(index, (root, kind, verified))| ReadRootView {
                root_id: root.id.clone(),
                path: root.path.to_string_lossy().into_owned(),
                kind,
                priority: index + 1,
                verified: verified.to_string(),
            })
            .collect()
    }

    /// 任何一个读取目录读不出来，数量就不完整。
    pub(crate) fn read_error(&self, harness: &LocalHarness) -> Option<String> {
        self.reads(harness)
            .find_map(|(root, _, _)| root.read_error.clone())
    }

    pub(crate) fn root_id(&self, path: &Path) -> Option<String> {
        self.root(path).map(|root| root.id.clone())
    }

    /// 数量，以及 `total` 具体数了哪些位置。
    pub(crate) fn counts(&self, harness: &LocalHarness) -> (Counts, Vec<String>) {
        let mut counts = Counts::default();
        let mut paths = Vec::new();
        let mut names = BTreeSet::new();
        let mut reals = BTreeSet::new();
        for (root, kind, _) in self.reads(harness) {
            match kind {
                RootKind::System => counts.system += root.entries.len(),
                RootKind::Builtin => counts.builtin += root.entries.len(),
                RootKind::Own | RootKind::Shared | RootKind::Foreign => {
                    for entry in &root.entries {
                        if !reals.insert(&entry.real) || !names.insert(&entry.name) {
                            continue;
                        }
                        counts.total += 1;
                        paths.push(entry.path.clone());
                        counts.unmanaged += usize::from(entry.unmanaged);
                        match kind {
                            RootKind::Shared => counts.shared += 1,
                            RootKind::Foreign => counts.foreign += 1,
                            _ => counts.direct += 1,
                        }
                    }
                }
            }
        }
        (counts, paths)
    }
}

/// 全部要看的目录，每个只出现一次：先共享目录，再各工具自己的，最后是没有主人的别家目录。
fn collect_roots(harnesses: &[LocalHarness]) -> Vec<Root> {
    let mut roots: Vec<Root> = Vec::new();
    for pass in 0..3 {
        for harness in harnesses {
            for read in &harness.reads {
                let mine = match read.kind {
                    RootKind::Shared => pass == 0,
                    RootKind::Own | RootKind::System | RootKind::Builtin => pass == 1,
                    RootKind::Foreign => pass == 2,
                };
                if !mine || (pass == 0 && !harness.is_shared_root()) {
                    continue;
                }
                let key = dir_key(&read.path);
                if roots.iter().any(|root| root.key == key) {
                    continue;
                }
                let own = matches!(read.kind, RootKind::Own | RootKind::Shared);
                roots.push(Root {
                    id: key.clone(),
                    key,
                    path: read.path.clone(),
                    kind: read.kind,
                    writable: own && !unsupported_harness(&harness.agent_type),
                    isolated: crate::harness::access_of(&harness.agent_type)
                        == crate::harness::Access::Isolated,
                    owner: harness.clone(),
                    entries: Vec::new(),
                    read_error: None,
                });
            }
        }
    }
    roots
}

/// 只读扫描可见 Harness 读取的全部目录；单个目录读不出来只影响它自己。
pub(crate) fn list(
    loc: &LegacyLocations,
    index: &LibraryIndex,
    harnesses: &[LocalHarness],
    installs: &[InstallRecord],
    skill: Option<&str>,
    check: &Check,
) -> Listing {
    let library = Library::new(index);
    // 登记表读不出来时仍可按内容与名称认领；登记入口会另外报出这个错误。
    let taken = crate::harness_takeover::list_takeovers(loc).unwrap_or_default();
    let mut listing = Listing {
        roots: collect_roots(harnesses),
        ..Listing::default()
    };
    let wanted = |copy: &LocalCopy| skill.is_none_or(|skill| skill == copy.skill);
    for root in &mut listing.roots {
        let paths = match skill_dirs(&root.path) {
            Ok(paths) => paths,
            Err(reason) => {
                root.read_error = Some(reason);
                continue;
            }
        };
        for path in paths {
            let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            let shown_as = |fallback: &str| {
                let title = title(&path);
                normalize_title(if title.is_empty() { fallback } else { &title })
            };
            if let Some(record) = installs
                .iter()
                .find(|record| same_place(Path::new(&record.path), &path))
            {
                if path.is_dir() {
                    root.entries.push(Entry {
                        path: path.to_string_lossy().into_owned(),
                        name: shown_as(&record.skill),
                        real,
                        unmanaged: false,
                    });
                }
                continue;
            }
            let read_only = root.isolated
                || matches!(root.kind, RootKind::System | RootKind::Builtin);
            let copy = if read_only {
                describe_read_only(root, &path)
            } else {
                let record = taken.iter().find(|record| {
                    record.harness == root.owner.agent_id
                        && same_place(Path::new(&record.path), &path)
                });
                describe(&library, root, record, &path, check)
            };
            let Some(copy) = copy else {
                continue;
            };
            if copy.state != "unreadable" {
                root.entries.push(Entry {
                    path: copy.path.clone(),
                    name: shown_as(&copy.skill),
                    real,
                    unmanaged: !read_only && !copy.in_library,
                });
            }
            if wanted(&copy) {
                if read_only || root.kind == RootKind::Foreign {
                    listing.readonly.push(copy);
                } else {
                    listing.copies.push(copy);
                }
            }
        }
    }
    for copies in [&mut listing.copies, &mut listing.readonly] {
        copies.sort_by(|a, b| {
            (&a.skill, &a.target, &a.agent_id, &a.path).cmp(&(
                &b.skill,
                &b.target,
                &b.agent_id,
                &b.path,
            ))
        });
    }
    listing
}

/// 工具或应用自带的，以及隔离目录里的：只说它在这里，不比对资源库。
fn describe_read_only(root: &Root, path: &Path) -> Option<LocalCopy> {
    let real = fs::canonicalize(path).ok()?;
    if !contained_in_isolation(&real) || !has_skill_manifest(&real) {
        return None;
    }
    let dir_name = path.file_name()?.to_string_lossy().into_owned();
    let title = title(path);
    let (state, reason) = match root.kind {
        RootKind::System => ("system", "工具自带的系统 Skill，由工具自己更新；只读显示"),
        RootKind::Builtin => ("builtin", "桌面应用内置的引擎 Skill；只读显示，不接管"),
        _ => ("isolated", "Orca Bot 的私有 Skill；彼此隔离，只读显示"),
    };
    Some(LocalCopy {
        skill: if title.is_empty() { dir_name } else { title },
        target: root.owner.target.clone(),
        target_name: root.owner.target_name.clone(),
        agent_id: root.owner.agent_id.clone(),
        root_id: root.id.clone(),
        path: path.to_string_lossy().into_owned(),
        link: link_target(path),
        state: state.to_string(),
        reason: reason.to_string(),
        in_library: false,
        same_content: None,
        taken_over: false,
    })
}

fn link_target(path: &Path) -> Option<String> {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.file_type().is_symlink())
        .then(|| {
            fs::read_link(path)
                .map(|target| target.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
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
pub(crate) fn same_place(recorded: &Path, path: &Path) -> bool {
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
    root: &Root,
    taken: Option<&TakeoverRecord>,
    path: &Path,
    check: &Check,
) -> Option<LocalCopy> {
    let dir_name = path.file_name()?.to_string_lossy().into_owned();
    let link = link_target(path);
    let (content, names) = match read_content(path, check) {
        Ok(None) => return None,
        Ok(Some(fingerprint)) => (Content::Read(fingerprint), vec![title(path), dir_name.clone()]),
        Err(unread) => (unread, vec![dir_name.clone()]),
    };
    let fingerprint = match &content {
        Content::Read(fingerprint) => Some(fingerprint.as_str()),
        _ => None,
    };
    let owner = library.owner(taken, fingerprint, &names);
    let in_library = owner.is_some();
    let skill = owner.unwrap_or_else(|| {
        names
            .iter()
            .find(|name| !name.is_empty())
            .unwrap_or(&dir_name)
            .clone()
    });
    let same_content = fingerprint.filter(|_| in_library).map(|fingerprint| {
        library.has_content(&skill, fingerprint)
            || taken.is_some_and(|record| {
                record.skill == skill && record.fingerprint == fingerprint
            })
    });
    let (state, reason) = match (&link, &content) {
        (_, Content::Failed(error)) => ("unreadable", format!("{} 无法读取：{error}", path.display())),
        (None, Content::Outside) => (
            "unreadable",
            "不在隔离根目录内，未读取内容".to_string(),
        ),
        _ if root.kind == RootKind::Foreign => (
            "foreign",
            "在别的工具的目录里，这里只读显示".to_string(),
        ),
        (link, _) if !in_library => (
            "unmanaged",
            match link {
                Some(target) => format!(
                    "未接管：资源库里没有这个 Skill；它是链接，指向 {target}。接管只收进内容，原件和链接保持不变"
                ),
                None => "未接管：资源库里没有这个 Skill；想统一管理，请先接管，原件保持不变".to_string(),
            },
        ),
        (Some(_), Content::Outside) => (
            "linked",
            "外部链接，只读显示：指向隔离根目录之外，未读取内容；原件和链接保持不变".to_string(),
        ),
        (Some(target), Content::Read(_)) => (
            "linked",
            if same_content == Some(true) {
                format!("外部链接，只读显示：指向 {target}；更新和卸载会改到原件，所以不登记，原件和链接保持不变")
            } else {
                format!("外部链接，只读显示：指向 {target}，内容和资源库里的不同；原件和链接保持不变")
            },
        ),
        (None, Content::Read(fingerprint)) => {
            own_folder(root, taken, path, &dir_name, &skill, fingerprint, same_content)
        }
    };
    Some(LocalCopy {
        skill,
        target: root.owner.target.clone(),
        target_name: root.owner.target_name.clone(),
        agent_id: root.owner.agent_id.clone(),
        root_id: root.id.clone(),
        path: path.to_string_lossy().into_owned(),
        link,
        state: state.to_string(),
        reason,
        in_library,
        same_content,
        taken_over: taken.is_some_and(|record| Some(record.fingerprint.as_str()) == fingerprint),
    })
}

/// 真实目录（不是链接）的状态与说明。
fn own_folder(
    root: &Root,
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
    if cannot_manage_reason(&root.path, skill, path).is_some() {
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
fn read_content(path: &Path, check: &Check) -> Result<Option<String>, Content> {
    let failed = |error: String| Content::Failed(error);
    let real = fs::canonicalize(path).map_err(|error| failed(error.to_string()))?;
    if !contained_in_isolation(&real) {
        return Err(Content::Outside);
    }
    fs::read_dir(&real).map_err(|error| failed(error.to_string()))?;
    if !has_skill_manifest(&real) {
        return Ok(None);
    }
    check
        .fingerprint(&real)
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

// ── 核对内容与显示缓存 ────────────────────────────────────────────────

/// 怎样核对一个目录的内容。
pub(crate) enum Check {
    /// 现场重读全部文件。上传、分发、登记这类写入之前必须用它。
    Fresh,
    /// 只供显示：文件没动过就沿用上次的结果，同一次读取里每个目录只遍历一次。
    Shown(Looked),
}

/// 一次读取里遍历过的目录，按真实路径记：几个链接指向同一处时只看一次。
#[derive(Default)]
pub(crate) struct Looked(RefCell<HashMap<PathBuf, Option<Arc<Stamp>>>>);

impl Looked {
    fn stamp(&self, real: &Path) -> Option<Arc<Stamp>> {
        if let Some(found) = self.0.borrow().get(real) {
            return found.clone();
        }
        let found = stamp(real).map(Arc::new);
        self.0
            .borrow_mut()
            .insert(real.to_path_buf(), found.clone());
        found
    }
}

impl Check {
    pub(crate) fn shown() -> Self {
        Self::Shown(Looked::default())
    }

    /// 目录的内容指纹。
    pub(crate) fn fingerprint(&self, dir: &Path) -> AppResult<String> {
        match self {
            Self::Fresh => revision_fingerprint(dir),
            Self::Shown(looked) => cached_fingerprint(looked, dir),
        }
    }

    /// 修订是否完好。
    pub(crate) fn integrity(&self, loc: &LegacyLocations, revision: &str) -> RevisionIntegrity {
        match self {
            Self::Fresh => revision_integrity(loc, revision),
            Self::Shown(_) => {
                let Some(content) = existing_content(loc, revision) else {
                    return RevisionIntegrity::Missing;
                };
                match self.fingerprint(&content) {
                    Ok(actual) if actual == revision => RevisionIntegrity::Ok,
                    _ => RevisionIntegrity::Mismatch,
                }
            }
        }
    }

    /// 修订能否分发到这个目标：完好，且在这个目标上验证通过。
    pub(crate) fn distributable_to(
        &self,
        loc: &LegacyLocations,
        revision: &str,
        target: &str,
    ) -> bool {
        match self {
            Self::Fresh => revision_distributable_to(loc, revision, target),
            Self::Shown(_) => {
                self.integrity(loc, revision) == RevisionIntegrity::Ok
                    && has_passed(loc, revision, target)
            }
        }
    }

    /// 修订里的敏感内容。
    pub(crate) fn scan(&self, content: &Path) -> AppResult<Arc<RevisionScan>> {
        match self {
            Self::Fresh => scan_revision_content(content).map(Arc::new),
            Self::Shown(looked) => cached_scan(looked, content),
        }
    }
}

/// 相对路径、大小、修改时间；内容没动过就不必重读全部文件。
type Stamp = Vec<(PathBuf, u64, Option<SystemTime>)>;

const CACHE_LIMIT: usize = 2000;

/// 每个目录上次的样子和当时算出的结果。同一个目录同时只算一次，其他读取等它算完再用。
#[derive(Default)]
struct Cache<T>(Mutex<HashMap<PathBuf, Slot<T>>>);
type Slot<T> = Arc<Mutex<Option<(Arc<Stamp>, T)>>>;

impl<T: Clone> Cache<T> {
    fn read(
        &self,
        looked: &Looked,
        dir: &Path,
        compute: impl Fn(&Path) -> AppResult<T>,
    ) -> AppResult<T> {
        let Ok(real) = fs::canonicalize(dir) else {
            return compute(dir);
        };
        let Some(stamp) = looked.stamp(&real) else {
            return compute(dir);
        };
        let slot = {
            let mut cache = self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(slot) = cache.get(&real) {
                slot.clone()
            } else {
                if cache.len() >= CACHE_LIMIT {
                    cache.clear();
                }
                let slot = Slot::<T>::default();
                cache.insert(real.clone(), slot.clone());
                slot
            }
        };
        let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((known, value)) = &*slot {
            if *known == stamp {
                return Ok(value.clone());
            }
        }
        let value = compute(&real)?;
        *slot = Some((stamp, value.clone()));
        Ok(value)
    }
}

/// 只放在内存里、只供显示；登记时总是重新计算。
fn cached_fingerprint(looked: &Looked, dir: &Path) -> AppResult<String> {
    static CACHE: LazyLock<Cache<String>> = LazyLock::new(Cache::default);
    CACHE.read(looked, dir, revision_fingerprint)
}

/// 按目录的样子判断有没有变过，不能只认修订号：指纹不含 .git，扫描却要看到后来放进去的内容。
fn cached_scan(looked: &Looked, dir: &Path) -> AppResult<Arc<RevisionScan>> {
    static CACHE: LazyLock<Cache<Arc<RevisionScan>>> = LazyLock::new(Cache::default);
    CACHE.read(looked, dir, |dir| scan_revision_content(dir).map(Arc::new))
}

fn stamp(dir: &Path) -> Option<Stamp> {
    #[cfg(test)]
    crate::work_log::note(crate::work_log::Work::Walk, dir);
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(dir)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.ok()?;
        let meta = entry.metadata().ok()?;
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
            let read = || Check::shown().fingerprint(&dir).unwrap();
            assert_eq!(read(), expected, "{label}");
            assert_eq!(read(), expected, "{label}（再读一次）");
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

    #[test]
    fn readers_of_one_folder_share_one_computation() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("SKILL.md"), "一").unwrap();
        let cache = Cache::<usize>::default();
        let runs = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    cache
                        .read(&Looked::default(), temp.path(), |_| {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            Ok(runs.fetch_add(1, Ordering::SeqCst))
                        })
                        .unwrap()
                });
            }
        });
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }
}
