//! Windows 存不下的文件名：写入前检查并整批拒绝，其他平台恒为通过。
//!
//! - 冒号：内容会写进备用数据流，目录里只剩空文件；
//! - 结尾的点或空格：会被去掉，等于改名；
//! - 设备名（如 `NUL`）：内容直接丢失，哪些算设备名由正在运行的 Windows 决定；
//! - 只差大小写：是同一个文件或目录，后写的覆盖先写的。

use crate::error::{AppError, AppResult};
use std::path::Path;

/// 检查一批要写进同一目录的相对路径，有一个存不下就整批拒绝，并指出是哪些。
pub(crate) fn reject_unstorable_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> AppResult<()> {
    #[cfg(windows)]
    if let Some(problems) = windows::problems(names) {
        return Err(AppError::UnstorableName(format!(
            "{problems}；未写入任何内容，来源未改动，请在来源处改名后重试"
        )));
    }
    #[cfg(not(windows))]
    let _ = names;
    Ok(())
}

/// 检查要整体复制的目录：WSL 等程序能写出普通 Windows 程序读不对的名字。
pub(crate) fn reject_unstorable_tree(root: &Path) -> AppResult<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    let names: Vec<String> = walkdir::WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(root).ok()?;
            Some(relative.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    reject_unstorable_names(names.iter().map(String::as_str))
}

/// 检查本程序克隆出来的仓库里的一个目录：只差大小写的文件，Git 在 Windows 上只检出一个且仍算成功，
/// 所以要按 Git 的清单核对。不要用于用户提供的目录，以免按其中的 Git 配置执行命令。
pub(crate) fn reject_lossy_checkout(dir: &Path) -> AppResult<()> {
    if !cfg!(windows) {
        return Ok(());
    }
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
    reject_unstorable_names(tracked.split('\0').filter(|name| is_under(name, &prefix)))
}

/// 两个相对路径在 Windows 上是否指向同一位置；其他平台按原样比较。
pub(crate) fn same_entry(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    return windows::fold(a) == windows::fold(b);
    #[cfg(not(windows))]
    return a == b;
}

/// 路径是否以这个目录前缀开头，按同样的大小写规则。
fn is_under(name: &str, prefix: &str) -> bool {
    #[cfg(windows)]
    return windows::fold(name).starts_with(&windows::fold(prefix));
    #[cfg(not(windows))]
    return name.starts_with(prefix);
}

#[cfg(windows)]
mod windows {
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
        let list = |title: &str, items: BTreeSet<String>| {
            let total = items.len();
            let shown: Vec<String> = items.into_iter().take(5).collect();
            let more = if total > 5 {
                format!(" 等 {total} 个")
            } else {
                String::new()
            };
            (total > 0).then(|| format!("{title}：{}{more}", shown.join("、")))
        };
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
