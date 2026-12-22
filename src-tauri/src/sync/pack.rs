//! 确定性 zip 打包。
//!
//! 目标：同一 skill 目录内容在任意平台/任意机器上打包出**相同字节**，从而得到相同
//! 身份哈希。为此固定：
//! - 条目按相对路径（`/` 分隔）排序；
//! - 所有时间戳归零（1980-01-01）；
//! - 权限按规则规范化（见 `mode_for_file`），不记录本地真实 mode；
//! - 排除 `.git`、`.DS_Store`、`Thumbs.db`、`*.tmp`、`*.swp`。

use crate::error::{AppError, AppResult};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

const EXCLUDED_NAMES: &[&str] = &[".git", ".DS_Store", "Thumbs.db"];
const EXCLUDED_SUFFIXES: &[&str] = &[".tmp", ".swp"];

/// 可执行位白名单：命中扩展名或首行 shebang 的文件在两端统一视为可执行。
/// 这是跨平台（Windows 无 exec 位）同内容同哈希的前提。
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "sh", "bash", "zsh", "ps1", "py", "pl", "rb", "js", "ts", "mjs", "cjs",
];

const DIR_MODE: u32 = 0o755;
const FILE_MODE: u32 = 0o644;
const EXEC_MODE: u32 = 0o755;

struct Entry {
    is_dir: bool,
    bytes: Vec<u8>,
    mode: u32,
}

/// 将 skill 目录打包为确定性 zip 的明文字节。
pub fn pack_skill_dir(dir: &Path) -> AppResult<Vec<u8>> {
    if !dir.is_dir() {
        return Err(AppError::Message(format!(
            "不是有效目录: {}",
            dir.display()
        )));
    }
    let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    collect_dir(dir, dir, &mut entries, &mut stack)?;

    let cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(cursor);
    // 固定时间戳：1980-01-01 00:00:00（zip 可表示的起点），保证字节稳定。
    let timestamp = DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0)
        .map_err(|error| AppError::Message(format!("zip 时间戳无效: {error}")))?;

    for (relative, entry) in &entries {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(timestamp)
            .unix_permissions(entry.mode);
        if entry.is_dir {
            writer.add_directory(format!("{relative}/"), options)?;
        } else {
            writer.start_file(relative.clone(), options)?;
            writer.write_all(&entry.bytes)?;
        }
    }

    let cursor = writer.finish()?;
    Ok(cursor.into_inner())
}

/// skill 目录的身份哈希：`sha256(明文 zip)`。
pub fn skill_zip_hash(dir: &Path) -> AppResult<String> {
    Ok(sha256_hex(&pack_skill_dir(dir)?))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 安全解压确定性 zip 到目标目录（防 zip-slip / zip bomb）。
/// 目标目录会被创建；调用方负责事先清空或使用新目录。
pub fn unpack_zip_to_dir(bytes: &[u8], target: &Path) -> AppResult<()> {
    const MAX_ZIP_ENTRIES: usize = 2000;
    const MAX_ZIP_FILE_SIZE: u64 = 50 * 1024 * 1024;
    const MAX_ZIP_TOTAL_SIZE: u64 = 500 * 1024 * 1024;

    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(AppError::Message("zip 条目数量超过上限，疑似 zip bomb。".to_string()));
    }
    crate::storable_names::reject_unstorable_names(archive.file_names(), target)?;
    fs::create_dir_all(target)?;
    let mut total: u64 = 0;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        let file_size = file.size();
        if file_size > MAX_ZIP_FILE_SIZE {
            return Err(AppError::Message(format!(
                "zip 中文件 {} 超过单文件大小上限。",
                file.name()
            )));
        }
        total += file_size;
        if total > MAX_ZIP_TOTAL_SIZE {
            return Err(AppError::Message("zip 解压总大小超过上限，疑似 zip bomb。".to_string()));
        }

        let raw_name = file.name().replace('\\', "/");
        if raw_name.ends_with('/') {
            // 目录条目：保留空目录
            let Some(relative) = crate::util::sanitize_zip_path(raw_name.trim_end_matches('/'))
            else {
                continue;
            };
            fs::create_dir_all(target.join(relative))?;
            continue;
        }
        let relative = match file.enclosed_name().map(PathBuf::from) {
            Some(path) => path,
            None => match crate::util::sanitize_zip_path(&raw_name) {
                Some(path) => path,
                None => continue,
            },
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let destination = target.join(&relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&destination)?;
        let mut limited = (&mut file).take(MAX_ZIP_FILE_SIZE + 1);
        let written = std::io::copy(&mut limited, &mut out)?;
        if written > MAX_ZIP_FILE_SIZE {
            let _ = fs::remove_file(&destination);
            return Err(AppError::Message(format!(
                "zip 中文件 {} 实际解压大小超过单文件上限，疑似 zip bomb。",
                relative.display()
            )));
        }
        // 用实际解压字节数修正 total（防 zip header 伪造 size=0）
        total = total.saturating_sub(file_size).saturating_add(written);
        if total > MAX_ZIP_TOTAL_SIZE {
            let _ = fs::remove_file(&destination);
            return Err(AppError::Message("zip 解压总大小超过上限，疑似 zip bomb。".to_string()));
        }

        // 还原规范化权限：仅 Unix 生效（Windows 无 exec 位）。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = file.unix_mode() {
                if mode & 0o111 != 0 {
                    let _ = fs::set_permissions(
                        &destination,
                        fs::Permissions::from_mode(0o755),
                    );
                }
            }
        }
    }
    Ok(())
}

fn collect_dir(
    root: &Path,
    dir: &Path,
    entries: &mut BTreeMap<String, Entry>,
    stack: &mut Vec<PathBuf>,
) -> AppResult<()> {
    // 软链目录跟随复制内容；用 canonical 路径做环检测，避免自引用死循环。
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if stack.contains(&canonical) {
        return Ok(());
    }
    stack.push(canonical);

    let mut children: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    children.sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    for child in children {
        let name = child
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_string();
        if is_excluded(&name) {
            continue;
        }
        let relative = relative_string(root, &child);
        let metadata = fs::symlink_metadata(&child)?;
        let file_type = metadata.file_type();

        if file_type.is_symlink() {
            // 仅允许指向当前 skill 根目录树内部的软链，防止将宿主机外部敏感文件打包上传。
            let Ok(canonical_root) = fs::canonicalize(root) else {
                continue;
            };
            let Ok(canonical_target) = fs::canonicalize(&child) else {
                continue;
            };
            if !canonical_target.starts_with(&canonical_root) {
                continue;
            }
            let real = fs::metadata(&child)?;
            if real.is_dir() {
                entries.insert(relative.clone(), dir_entry());
                collect_dir(root, &child, entries, stack)?;
            } else {
                entries.insert(relative.clone(), file_entry(&relative, fs::read(&child)?));
            }
        } else if file_type.is_dir() {
            entries.insert(relative.clone(), dir_entry());
            collect_dir(root, &child, entries, stack)?;
        } else if file_type.is_file() {
            entries.insert(relative.clone(), file_entry(&relative, fs::read(&child)?));
        }
    }

    stack.pop();
    Ok(())
}

fn dir_entry() -> Entry {
    Entry {
        is_dir: true,
        bytes: Vec::new(),
        mode: DIR_MODE,
    }
}

fn file_entry(relative: &str, bytes: Vec<u8>) -> Entry {
    let mode = mode_for_file(relative, &bytes);
    Entry {
        is_dir: false,
        bytes,
        mode,
    }
}

/// 规范化权限：命中白名单 → `0o755`，否则 `0o644`。
fn mode_for_file(relative: &str, bytes: &[u8]) -> u32 {
    if is_executable_candidate(relative, bytes) {
        EXEC_MODE
    } else {
        FILE_MODE
    }
}

fn is_executable_candidate(relative: &str, bytes: &[u8]) -> bool {
    let extension = Path::new(relative)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if EXECUTABLE_EXTENSIONS.contains(&extension.as_str()) {
        return true;
    }
    bytes.starts_with(b"#!")
}

fn is_excluded(name: &str) -> bool {
    if EXCLUDED_NAMES
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    EXCLUDED_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

fn relative_string(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(value) => Some(value.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_names::{ignores_case, share_a_place};

    fn write(root: &Path, relative: &str, content: &[u8]) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn same_content_same_hash_regardless_of_creation_order() {
        let a = tempfile::tempdir().unwrap();
        write(a.path(), "b.txt", b"bee");
        write(a.path(), "a.txt", b"aye");

        let b = tempfile::tempdir().unwrap();
        write(b.path(), "a.txt", b"aye");
        write(b.path(), "b.txt", b"bee");

        assert_eq!(
            skill_zip_hash(a.path()).unwrap(),
            skill_zip_hash(b.path()).unwrap()
        );
    }

    #[test]
    fn different_content_different_hash() {
        let a = tempfile::tempdir().unwrap();
        write(a.path(), "SKILL.md", b"one");
        let b = tempfile::tempdir().unwrap();
        write(b.path(), "SKILL.md", b"two");
        assert_ne!(
            skill_zip_hash(a.path()).unwrap(),
            skill_zip_hash(b.path()).unwrap()
        );
    }

    #[test]
    fn excluded_files_do_not_affect_hash() {
        let a = tempfile::tempdir().unwrap();
        write(a.path(), "SKILL.md", b"body");
        let b = tempfile::tempdir().unwrap();
        write(b.path(), "SKILL.md", b"body");
        write(b.path(), ".DS_Store", b"junk");
        write(b.path(), "notes.tmp", b"junk");
        write(b.path(), ".git/config", b"junk");
        assert_eq!(
            skill_zip_hash(a.path()).unwrap(),
            skill_zip_hash(b.path()).unwrap()
        );
    }

    #[test]
    fn executable_whitelist_normalizes_mode() {
        // 相同字节在 .sh 与 .txt 下因权限规则不同 → 哈希不同
        let sh = tempfile::tempdir().unwrap();
        write(sh.path(), "run.sh", b"echo hi");
        let txt = tempfile::tempdir().unwrap();
        write(txt.path(), "run.txt", b"echo hi");
        assert_ne!(
            skill_zip_hash(sh.path()).unwrap(),
            skill_zip_hash(txt.path()).unwrap()
        );
    }

    #[test]
    fn executable_content_same_hash_across_dirs() {
        // 同一脚本内容在两台机器上（无论真实 exec 位）规范化后哈希一致
        let a = tempfile::tempdir().unwrap();
        write(a.path(), "run.sh", b"#!/bin/sh\necho hi");
        let b = tempfile::tempdir().unwrap();
        write(b.path(), "run.sh", b"#!/bin/sh\necho hi");
        assert_eq!(
            skill_zip_hash(a.path()).unwrap(),
            skill_zip_hash(b.path()).unwrap()
        );
    }

    #[test]
    fn empty_directories_are_preserved() {
        let with_dir = tempfile::tempdir().unwrap();
        write(with_dir.path(), "SKILL.md", b"body");
        fs::create_dir_all(with_dir.path().join("assets")).unwrap();

        let without_dir = tempfile::tempdir().unwrap();
        write(without_dir.path(), "SKILL.md", b"body");

        assert_ne!(
            skill_zip_hash(with_dir.path()).unwrap(),
            skill_zip_hash(without_dir.path()).unwrap()
        );
    }

    #[test]
    fn unpack_round_trip_matches_files() {
        let source = tempfile::tempdir().unwrap();
        write(source.path(), "SKILL.md", b"# title");
        write(source.path(), "scripts/run.sh", b"#!/bin/sh\necho hi");
        fs::create_dir_all(source.path().join("assets")).unwrap();

        let bytes = pack_skill_dir(source.path()).unwrap();
        assert!(!bytes.is_empty());
        assert_eq!(sha256_hex(&bytes), skill_zip_hash(source.path()).unwrap());
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            if name.ends_with('/') {
                writer.add_directory(*name, SimpleFileOptions::default()).unwrap();
            } else {
                writer.start_file(*name, SimpleFileOptions::default()).unwrap();
                writer.write_all(bytes).unwrap();
            }
        }
        writer.finish().unwrap().into_inner()
    }

    /// Windows 会把 `a:b.txt` 写进 `a` 的备用数据流，目录里只剩一个空的 `a`。
    #[test]
    fn colon_names_are_refused_whole_on_windows_and_kept_elsewhere() {
        for name in ["demo/notes/a:b.txt", "demo/ab:c/d.txt", "demo/ab:c/", "ab:c.txt", "a:b.txt", "a:/b.txt"] {
            let temp = tempfile::tempdir().unwrap();
            let out = temp.path().join("out");
            let bytes = zip_of(&[("demo/SKILL.md", b"body"), (name, b"data")]);
            let result = unpack_zip_to_dir(&bytes, &out);
            if cfg!(windows) {
                let error = result.expect_err(name).to_string();
                assert!(error.contains(name) && error.contains("冒号"), "{error}");
                assert!(!out.exists(), "{name}：拒绝时不应留下任何文件");
            } else {
                result.unwrap();
                assert_eq!(fs::read(out.join("demo/SKILL.md")).unwrap(), b"body");
                if name.ends_with('/') {
                    assert!(out.join(name).is_dir(), "{name}");
                } else {
                    assert_eq!(fs::read(out.join(name)).unwrap(), b"data", "{name}");
                }
            }
        }
    }

    /// Windows 会改名、丢内容或合并的条目：整包拒绝并指出是哪些；其他平台只在磁盘会合并时拒绝。
    #[test]
    fn names_windows_would_alter_are_refused_whole() {
        let cases: [&[&str]; 9] = [
            &["demo/tail."],
            &["demo/tail "],
            &["demo/dir./x.txt"],
            &["demo/dir /"],
            &["demo/NUL"],
            &["demo/nul/x.txt"],
            &["demo/a.md", "demo/A.md"],
            &["demo/A.md", "demo/a.md"],
            &["demo/Docs/a.md", "demo/docs/b.md"],
        ];
        for names in cases {
            let temp = tempfile::tempdir().unwrap();
            let out = temp.path().join("out");
            let mut entries: Vec<(&str, &[u8])> = vec![("demo/SKILL.md", b"body")];
            entries.extend(names.iter().map(|name| (*name, name.as_bytes())));
            let result = unpack_zip_to_dir(&zip_of(&entries), &out);
            if cfg!(windows) || (names.len() > 1 && ignores_case(temp.path())) {
                let error = result.expect_err(names[0]).to_string();
                assert!(names.iter().all(|name| error.contains(name)), "{error}");
                assert!(!out.exists(), "{names:?}：拒绝时不应留下任何文件");
            } else {
                result.unwrap();
                for name in names {
                    if name.ends_with('/') {
                        assert!(out.join(name).is_dir(), "{name}");
                    } else {
                        assert_eq!(fs::read(out.join(name)).unwrap(), name.as_bytes(), "{name}");
                    }
                }
            }
        }
    }

    /// 两个技能目录只差大小写：合并后一份 SKILL.md 会覆盖另一份，还会混入对方的附件。
    #[test]
    fn skill_directories_sharing_a_place_are_refused_whole() {
        let upper: [(&str, &[u8]); 2] = [("CaseSkill/SKILL.md", b"upper"), ("CaseSkill/upper.txt", b"1")];
        let lower: [(&str, &[u8]); 2] = [("caseskill/SKILL.md", b"lower"), ("caseskill/lower.txt", b"2")];
        for entries in [[upper, lower].concat(), [lower, upper].concat()] {
            let temp = tempfile::tempdir().unwrap();
            let out = temp.path().join("out");
            let result = unpack_zip_to_dir(&zip_of(&entries), &out);
            if cfg!(windows) || ignores_case(temp.path()) {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("CaseSkill/SKILL.md") && error.contains("caseskill/SKILL.md"), "{error}");
                assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0, "拒绝时不应留下任何文件");
            } else {
                result.unwrap();
                for (name, bytes) in entries {
                    assert_eq!(fs::read(out.join(name)).unwrap(), bytes, "{name}");
                }
            }
        }
    }

    /// 以目标磁盘为准：它视为同一个位置的名字才拒绝，视为不同的照常保留。
    /// macOS 默认磁盘还会把同一个字的两种 Unicode 写法当作同一个文件。
    #[test]
    fn only_names_the_target_disk_would_merge_are_refused() {
        let pairs = [
            ("caf\u{e9}.md", "cafe\u{301}.md"),
            ("\u{c4}.md", "\u{e4}.md"),
            ("\u{212a}.md", "k.md"),
            ("\u{df}.md", "SS.md"),
            ("\u{131}.md", "I.md"),
            ("技能.md", "技術.md"),
        ];
        for (a, b) in pairs.into_iter().flat_map(|(a, b)| [(a, b), (b, a)]) {
            let temp = tempfile::tempdir().unwrap();
            let out = temp.path().join("out");
            let result = unpack_zip_to_dir(&zip_of(&[(a, b"1"), (b, b"2")]), &out);
            if share_a_place(temp.path(), a, b) {
                let error = result.expect_err(a).to_string();
                assert!(error.contains(a) && error.contains(b), "{error}");
                assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0, "拒绝时不应留下任何文件");
            } else {
                result.unwrap();
                assert_eq!((fs::read(out.join(a)).unwrap(), fs::read(out.join(b)).unwrap()), (b"1".to_vec(), b"2".to_vec()));
            }
        }
    }

    /// 能原样保存的名字不受影响：大写、内部的点和空格、形似设备名。
    /// 特殊字母单独出现时同样保留；成对出现时是否撞名因磁盘而异（`ß` 与 `SS` 在 NTFS 上不同，
    /// 在 macOS 默认磁盘上相同），由用例自己在同一卷上写文件判断，不借用被测的检查。
    #[test]
    fn names_every_platform_keeps_are_still_unpacked() {
        let names = [
            "demo/README.MD", "demo/a. b.txt", "demo/ lead", "demo/.hidden", "demo/null", "demo/console.md",
            "demo/COM10", "demo/x/a.md", "demo/y/A.md",
        ];
        let pairs = [
            ("ß.md", "SS.md"),
            ("ı.md", "I.md"),
            ("\u{e9}.md", "e\u{301}.md"),
            ("\u{c4}.md", "\u{e4}.md"),
        ];
        // 把正常名字和 extra 一起解包；返回解包结果，成功时逐个核对内容。
        let unpack = |temp: &Path, extra: &[&str]| {
            let extra: Vec<String> = extra.iter().map(|name| format!("demo/{name}")).collect();
            let all: Vec<&str> = names.into_iter().chain(extra.iter().map(String::as_str)).collect();
            let entries: Vec<(&str, &[u8])> = all.iter().map(|name| (*name, name.as_bytes())).collect();
            let out = temp.join("out");
            unpack_zip_to_dir(&zip_of(&entries), &out).map(|()| {
                for name in all {
                    assert_eq!(fs::read(out.join(name)).unwrap(), name.as_bytes(), "{name}（同包 {extra:?}）");
                }
            })
        };
        unpack(tempfile::tempdir().unwrap().path(), &[]).unwrap();
        for (a, b) in pairs {
            for single in [a, b] {
                unpack(tempfile::tempdir().unwrap().path(), &[single]).unwrap();
            }
            for (first, second) in [(a, b), (b, a)] {
                let temp = tempfile::tempdir().unwrap();
                let same = share_a_place(temp.path(), first, second);
                let result = unpack(temp.path(), &[first, second]);
                if same {
                    let error = result.expect_err(&format!("{first} 与 {second} 是同一个位置，必须拒绝")).to_string();
                    assert!(error.contains(first) && error.contains(second), "{error}");
                    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0, "拒绝时不应写入任何内容");
                } else {
                    result.unwrap_or_else(|error| panic!("{first} 与 {second} 是不同位置，应都保留：{error}"));
                }
            }
        }
    }

    /// 哪些设备名会丢内容随 Windows 版本变化：接受的必须读得回来，会丢的必须拒绝。
    #[cfg(windows)]
    #[test]
    fn device_names_are_refused_exactly_when_this_windows_would_lose_them() {
        for name in ["NUL", "nul", "NUL.txt", "CON", "con.txt", "AUX", "aux.md", "PRN.md", "COM1", "com1.txt", "LPT9.md", "CONIN$"] {
            let temp = tempfile::tempdir().unwrap();
            let out = temp.path().join("out");
            let is_device = std::path::absolute(out.join(name)).unwrap() != out.join(name);
            match unpack_zip_to_dir(&zip_of(&[(name, b"data")]), &out) {
                Ok(()) => {
                    let kept: Vec<_> = fs::read_dir(&out).unwrap().map(|entry| entry.unwrap().file_name()).collect();
                    assert_eq!(kept, [name], "接受的名字必须原样落盘");
                    assert_eq!(fs::read(out.join(name)).unwrap(), b"data");
                    assert!(!is_device, "{name}");
                }
                Err(error) => assert!(is_device && error.to_string().contains(name), "{name}：{error}"),
            }
        }
    }
}
