//! 目标磁盘存不下的文件名：写入前检查并整批拒绝，避免覆盖、改名或丢内容。
//!
//! Windows 按固定规则判断：
//! - 冒号：内容会写进备用数据流，目录里只剩空文件；
//! - 结尾的点或空格：会被去掉，等于改名；
//! - 设备名（如 `NUL`）：内容直接丢失，哪些算设备名由正在运行的 Windows 决定；
//! - 只差大小写：是同一个文件或目录，后写的覆盖先写的。
//!
//! 其他平台只有最后一类问题，而且取决于目标所在的卷（macOS 默认磁盘不区分大小写，
//! 也不区分同一个字的两种 Unicode 写法），所以直接在目标磁盘上试，不自带大小写表。

use crate::error::{AppError, AppResult};
use std::{collections::BTreeSet, path::Path};

/// 检查一批要写进 `target` 的相对路径，有一个存不下就整批拒绝，并指出是哪些。
/// `target` 可以还不存在。
pub(crate) fn reject_unstorable_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
    target: &Path,
) -> AppResult<()> {
    #[cfg(windows)]
    let problems = {
        let _ = target;
        windows::problems(names)
    };
    #[cfg(not(windows))]
    let problems = target_disk::problems(names, target)?;
    match problems {
        Some(problems) => Err(AppError::UnstorableName(format!(
            "{problems}；未写入任何内容，来源未改动，请在来源处改名后重试"
        ))),
        None => Ok(()),
    }
}

/// 检查要整体复制到 `target` 的目录：来源所在的卷可能区分大小写而目标不区分，
/// WSL 等程序也能写出普通 Windows 程序读不对的名字。
pub(crate) fn reject_unstorable_tree(root: &Path, target: &Path) -> AppResult<()> {
    let names: Vec<String> = walkdir::WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(root).ok()?.to_string_lossy();
            // 反斜杠只在 Windows 上是分隔符，在其他平台是文件名的一部分。
            Some(if std::path::MAIN_SEPARATOR == '\\' {
                relative.replace('\\', "/")
            } else {
                relative.into_owned()
            })
        })
        .collect();
    reject_unstorable_names(names.iter().map(String::as_str), target)
}

/// 检查本程序克隆出来的仓库里的一个目录：磁盘会合并的文件，Git 只检出一个且仍算成功，
/// 所以要按 Git 的清单核对。不要用于用户提供的目录，以免按其中的 Git 配置执行命令。
pub(crate) fn reject_lossy_checkout(dir: &Path) -> AppResult<()> {
    let git = |args: &[&str]| {
        crate::util::command_no_window("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
    };
    // 不是 Git 检出（例如 GitHub ZIP，解包时已查过）就没有清单可核对。
    let prefix = match git(&["rev-parse", "--show-prefix"]) {
        Ok(output) if output.status.success() => output.stdout,
        _ => return Ok(()),
    };
    let prefix = String::from_utf8_lossy(&prefix).trim_end().to_string();
    let output = git(&["ls-files", "-z", "--full-name", ":/"])?;
    if !output.status.success() {
        return Err(AppError::Message(format!(
            "无法核对 Git 检出是否完整：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let tracked = String::from_utf8_lossy(&output.stdout);
    #[cfg(windows)]
    let inside = |name: &&str| windows::fold(name).starts_with(&windows::fold(&prefix));
    #[cfg(not(windows))]
    let mut inside = target_disk::inside(dir, &prefix);
    #[cfg(not(windows))]
    let inside = |name: &&str| inside(name);
    reject_unstorable_names(tracked.split('\0').filter(inside), dir)
}

/// `others` 里哪些目录名放进 `target` 后与 `name` 是同一个位置。
pub(crate) fn sharing_a_place<'a>(
    name: &str,
    others: impl IntoIterator<Item = &'a str>,
    target: &Path,
) -> AppResult<Vec<&'a str>> {
    #[cfg(windows)]
    {
        let _ = target;
        let same = |other: &&str| windows::fold(other) == windows::fold(name);
        return Ok(others.into_iter().filter(same).collect());
    }
    #[cfg(not(windows))]
    return target_disk::sharing_a_place(name, others, target);
}

fn list(title: &str, items: BTreeSet<String>) -> Option<String> {
    let total = items.len();
    let shown: Vec<String> = items.into_iter().take(5).collect();
    let more = if total > 5 {
        format!(" 等 {total} 个")
    } else {
        String::new()
    };
    (total > 0).then(|| format!("{title}：{}{more}", shown.join("、")))
}

/// 直接问目标磁盘哪些名字会落到同一个位置。
#[cfg(any(not(windows), test))]
#[cfg_attr(windows, allow(dead_code))]
mod target_disk {
    use super::*;
    use std::{
        collections::HashMap,
        fs,
        io::{ErrorKind, Write},
        path::PathBuf,
    };

    pub(super) fn problems<'a>(
        names: impl IntoIterator<Item = &'a str>,
        target: &Path,
    ) -> AppResult<Option<String>> {
        let names: Vec<&str> = names.into_iter().collect();
        let clashes = clashes(&names, target)?
            .into_iter()
            .map(|(first, name)| format!("{} 与 {}", names[first], names[name]))
            .collect();
        Ok(list(
            "只差大小写或字符写法，在目标磁盘上是同一个位置",
            clashes,
        ))
    }

    pub(super) fn sharing_a_place<'a>(
        name: &str,
        others: impl IntoIterator<Item = &'a str>,
        target: &Path,
    ) -> AppResult<Vec<&'a str>> {
        let others: Vec<&'a str> = others.into_iter().collect();
        let mut names = vec![name];
        names.extend(&others);
        Ok(clashes(&names, target)?
            .into_iter()
            .filter(|(first, _)| *first == 0)
            .map(|(_, other)| others[other - 1])
            .collect())
    }

    /// 仓库清单里的路径是否在目录 `dir` 里：清单里的写法可能与磁盘上的不同，所以按磁盘判断。
    pub(super) fn inside<'a>(dir: &'a Path, prefix: &'a str) -> impl FnMut(&str) -> bool + 'a {
        let depth = prefix.matches('/').count();
        let root = dir.join("../".repeat(depth));
        let mut known: HashMap<String, bool> = HashMap::new();
        move |name| {
            if name.starts_with(prefix) {
                return true;
            }
            let Some((end, _)) = name.match_indices('/').nth(depth - 1) else {
                return false;
            };
            let folder = &name[..end];
            *known.entry(folder.to_string()).or_insert_with(|| {
                same_file::is_same_file(root.join(folder), dir).unwrap_or(false)
            })
        }
    }

    /// 返回（先出现的, 后出现的）下标：两条路径在某一级写法不同，却落到同一个位置。
    fn clashes(names: &[&str], target: &Path) -> AppResult<Vec<(usize, usize)>> {
        let paths: Vec<Vec<&str>> = names.iter().map(|name| parts(name)).collect();
        let mut probe = Probe::new(target);
        let mut found = Vec::new();
        // 每个位置：首次出现时的完整写法和来自哪条路径。逐级往下，每条路径记住自己走到哪里。
        let mut places = vec![(String::new(), 0)];
        let mut at = vec![0; names.len()];
        let mut spelled = vec![String::new(); names.len()];
        for depth in 0..paths.iter().map(Vec::len).max().unwrap_or(0) {
            let mut folders: HashMap<usize, Vec<usize>> = HashMap::new();
            for (index, path) in paths.iter().enumerate() {
                if path.len() > depth {
                    folders.entry(at[index]).or_default().push(index);
                }
            }
            for members in folders.into_values() {
                let mut order: HashMap<&str, usize> = HashMap::new();
                let mut siblings = Vec::new();
                for &index in &members {
                    order.entry(paths[index][depth]).or_insert_with(|| {
                        siblings.push(paths[index][depth]);
                        siblings.len() - 1
                    });
                }
                let same = probe.first_with_same_place(&siblings)?;
                let mut place_of: HashMap<usize, usize> = HashMap::new();
                for index in members {
                    let part = paths[index][depth];
                    spelled[index].push('/');
                    spelled[index].push_str(part);
                    let place = *place_of.entry(same[order[part]]).or_insert_with(|| {
                        places.push((spelled[index].clone(), index));
                        places.len() - 1
                    });
                    at[index] = place;
                    let (spelling, first) = &places[place];
                    if *spelling != spelled[index] {
                        found.push((*first, index));
                    }
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// 按解包时的规则拆成逐级名字；以斜杠或反斜杠结尾的是目录条目，解包时两种都当分隔符。
    fn parts(name: &str) -> Vec<&str> {
        let separators: &[char] = if name.ends_with(['/', '\\']) {
            &['/', '\\']
        } else {
            &['/']
        };
        let mut parts = Vec::new();
        for part in name.split(separators) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        parts
    }

    /// 目标所在卷上的隐藏临时目录，用到时才建，用完即删。
    struct Probe<'a> {
        target: &'a Path,
        root: Option<PathBuf>,
        rounds: usize,
    }

    impl<'a> Probe<'a> {
        fn new(target: &'a Path) -> Self {
            Self {
                target,
                root: None,
                rounds: 0,
            }
        }

        /// 同一目录下的一组名字，各自与哪个先出现的名字是同一个位置（没有就是自己）。
        fn first_with_same_place(&mut self, names: &[&str]) -> AppResult<Vec<usize>> {
            let mut same: Vec<usize> = (0..names.len()).collect();
            if !might_share_a_place(names) {
                return Ok(same);
            }
            let folder = self.new_folder().map_err(|error| {
                AppError::Message(format!(
                    "无法确认目标磁盘能否分开保存这些文件名：{error}；未写入任何内容"
                ))
            })?;
            for (index, name) in names.iter().enumerate() {
                let path = folder.join(name);
                match fs::File::options().write(true).create_new(true).open(&path) {
                    // 文件里记下自己是第几个，后来的名字撞上时读出来就知道撞了谁。
                    Ok(mut file) => file.write_all(index.to_string().as_bytes())?,
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                        same[index] = fs::read_to_string(&path)?.parse().map_err(|_| {
                            AppError::Message(format!("无法确认目标磁盘能否保存文件名：{name}"))
                        })?;
                    }
                    // 磁盘不接受这个名字（例如太长）：真正写入时会报错，不会悄悄合并。
                    Err(_) => {}
                }
            }
            Ok(same)
        }

        fn new_folder(&mut self) -> std::io::Result<PathBuf> {
            if self.root.is_none() {
                let existing = self.target.ancestors().find(|path| path.is_dir());
                let root = existing.unwrap_or(Path::new(".")).join(format!(
                    ".skills-manager-names-{}",
                    uuid::Uuid::new_v4().simple()
                ));
                fs::create_dir(&root)?;
                self.root = Some(root);
            }
            self.rounds += 1;
            let folder = self.root.as_ref().expect("刚建好").join(self.rounds.to_string());
            fs::create_dir(&folder)?;
            Ok(folder)
        }
    }

    impl Drop for Probe<'_> {
        fn drop(&mut self) {
            if let Some(root) = &self.root {
                let _ = fs::remove_dir_all(root);
            }
        }
    }

    /// 只用来省掉不必要的试探，不据此拒绝：常见字符（ASCII 与常用汉字）除英文大小写外不会互相混同。
    fn might_share_a_place(names: &[&str]) -> bool {
        let common = |c: char| c.is_ascii() || ('\u{4e00}'..='\u{9fff}').contains(&c);
        let mut lower = BTreeSet::new();
        names.len() > 1
            && names
                .iter()
                .any(|name| !name.chars().all(common) || !lower.insert(name.to_ascii_lowercase()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::disk_names::{ignores_case, share_a_place};

        fn found(names: &[&str], target: &Path) -> Vec<(String, String)> {
            clashes(names, target)
                .unwrap()
                .into_iter()
                .map(|(a, b)| (names[a].to_string(), names[b].to_string()))
                .collect()
        }

        fn pair(a: &str, b: &str) -> (String, String) {
            (a.to_string(), b.to_string())
        }

        #[test]
        fn clashes_follow_the_target_disk_at_every_level() {
            let temp = tempfile::tempdir().unwrap();
            let target = temp.path().join("not/yet/created");
            let cases: [(&[&str], Vec<(String, String)>); 7] = [
                (&["A.md", "a.md"], vec![pair("A.md", "a.md")]),
                (&["Docs/a.md", "docs/b.md"], vec![pair("Docs/a.md", "docs/b.md")]),
                (&["Docs/", "docs\\"], vec![pair("Docs/", "docs\\")]),
                (&["Docs/x/A.md", "docs/x/a.md"], vec![pair("Docs/x/A.md", "docs/x/a.md")]),
                (&["x/../A.md", "./a.md"], vec![pair("x/../A.md", "./a.md")]),
                // 文件与目录撞名。
                (&["Notes", "notes/a.md"], vec![pair("Notes", "notes/a.md")]),
                (&["x/a.md", "y/A.md", "x/b.md", "x/a.md", "技能/a.md"], vec![]),
            ];
            for (names, expected) in cases {
                let expected = if ignores_case(temp.path()) { expected } else { vec![] };
                assert_eq!(found(names, &target), expected, "{names:?}");
            }
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0, "试探目录用完即删，也不提前创建目标");
        }

        /// 不自带大小写表：任意字符都与磁盘的实际行为一致。
        #[test]
        fn unusual_letters_are_judged_by_the_disk() {
            let temp = tempfile::tempdir().unwrap();
            for (a, b) in [
                ("caf\u{e9}", "cafe\u{301}"),
                ("\u{c4}", "\u{e4}"),
                ("\u{212a}", "k"),
                ("\u{df}", "SS"),
                ("\u{131}", "I"),
                ("\u{3a3}", "\u{3c2}"),
                ("\u{f900}", "\u{8c48}"),
            ] {
                let expected = if share_a_place(temp.path(), a, b) { vec![pair(a, b)] } else { vec![] };
                assert_eq!(found(&[a, b], temp.path()), expected, "{a} {b}");
            }
        }

        #[test]
        fn directory_names_taken_by_others_are_listed() {
            let temp = tempfile::tempdir().unwrap();
            let taken = sharing_a_place("DEMO", ["other", "demo", "OTHER", "技能"], temp.path()).unwrap();
            let expected: &[&str] = if ignores_case(temp.path()) { &["demo"] } else { &[] };
            assert_eq!(taken, expected);
        }

        /// Windows 可以把单个目录设为区分大小写，用来核对这类磁盘上的合法路径不受影响。
        #[cfg(windows)]
        #[test]
        fn a_case_sensitive_directory_keeps_every_name() {
            let temp = tempfile::tempdir().unwrap();
            crate::disk_names::make_case_sensitive(temp.path());
            let names = ["A.md", "a.md", "Docs/a.md", "docs/b.md", "CaseSkill/SKILL.md", "caseskill/SKILL.md"];
            assert_eq!(found(&names, temp.path()), vec![]);
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::list;
    use std::{
        collections::{BTreeSet, HashMap},
        path::Path,
    };
    use windows_sys::Wdk::System::SystemServices::RtlUpcaseUnicodeChar;

    /// NTFS 的大小写规则，与通用 Unicode 规则不同（例如 `ß` 与 `SS`、`ı` 与 `I` 是不同的文件）。
    pub(super) fn fold(name: &str) -> Vec<u16> {
        name.encode_utf16()
            .map(|unit| unsafe { RtlUpcaseUnicodeChar(unit) })
            .collect()
    }

    pub(super) fn problems<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<String> {
        let (mut colon, mut trimmed, mut device, mut clash) = (
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
        );
        // 每一级路径（按 Windows 规则归一）→ 首次出现时的写法和所在条目。
        let mut seen: HashMap<Vec<u16>, (String, &str)> = HashMap::new();
        for name in names {
            let unified = name.replace('\\', "/");
            let mut path = String::new();
            for part in unified
                .split('/')
                .filter(|part| !matches!(*part, "" | "." | ".."))
            {
                if part.contains(':') {
                    colon.insert(name.to_string());
                } else {
                    let base = Path::new(r"C:\x");
                    let wanted = base.join(part);
                    match std::path::absolute(&wanted) {
                        Ok(stored) if stored.as_os_str() == wanted.as_os_str() => {}
                        Ok(stored) if stored.starts_with(base) => {
                            trimmed.insert(name.to_string());
                        }
                        Ok(_) => {
                            device.insert(name.to_string());
                        }
                        Err(_) => {}
                    }
                }
                path.push('/');
                path.push_str(part);
                let (spelling, first) = seen
                    .entry(fold(&path))
                    .or_insert_with(|| (path.clone(), name));
                if *spelling != path {
                    clash.insert(format!("{first} 与 {name}"));
                }
            }
        }
        let problems: Vec<String> = [
            list("Windows 存不下带冒号的文件名", colon),
            list("Windows 会去掉文件名结尾的点或空格", trimmed),
            list("Windows 把这些文件名当作设备，内容会丢失", device),
            list("只差大小写，在 Windows 上是同一个位置", clash),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!problems.is_empty()).then(|| problems.join("；"))
    }
}
