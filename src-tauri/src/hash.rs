use crate::error::{AppError, AppResult};
use serde::Serialize;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use walkdir::WalkDir;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn hash_dir(path: &Path) -> AppResult<String> {
    let path = resolve_dir_source(path);
    let mut files = Vec::new();
    for entry in WalkDir::new(&path).into_iter().filter_map(Result::ok) {
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();
    let mut hasher = Sha256::new();
    for file in files {
        let relative = file
            .strip_prefix(&path)
            .map_err(|_| AppError::Message(format!("路径前缀剥离失败: {}", file.display())))?
            .to_string_lossy();
        hasher.update(relative.as_bytes());
        hasher.update(b"\0");
        // 流式读取，避免大文件整体读入内存
        let mut reader = fs::File::open(&file)?;
        std::io::copy(&mut reader, &mut hasher)?;
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn is_vcs_dir(entry: &walkdir::DirEntry) -> bool {
    entry.depth() > 0 && entry.file_type().is_dir() && entry.file_name() == ".git"
}

/// 与 `hash_dir` 相同，但跳过 `.git`：每次 clone 的 .git 内容都不同，不能参与上游变更判定。
pub fn hash_skill_content(path: &Path) -> AppResult<String> {
    let path = resolve_dir_source(path);
    let mut files = Vec::new();
    for entry in WalkDir::new(&path)
        .into_iter()
        .filter_entry(|entry| !is_vcs_dir(entry))
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();
    let mut hasher = Sha256::new();
    for file in files {
        let relative = file
            .strip_prefix(&path)
            .map_err(|_| AppError::Message(format!("路径前缀剥离失败: {}", file.display())))?
            .to_string_lossy()
            .replace('\\', "/");
        hasher.update(relative.as_bytes());
        hasher.update(b"\0");
        let mut reader = fs::File::open(&file)?;
        std::io::copy(&mut reader, &mut hasher)?;
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// 复制一个文件并保证副本可写：来源可能是经链接安装的只读资源库修订。
fn copy_file_writable(source: &Path, destination: &Path) -> AppResult<()> {
    fs::copy(source, destination)?;
    let mut permissions = fs::metadata(destination)?.permissions();
    if permissions.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        #[cfg(not(unix))]
        #[allow(clippy::permissions_set_readonly_false)] // Windows 上只是清除只读属性
        permissions.set_readonly(false);
        fs::set_permissions(destination, permissions)?;
    }
    Ok(())
}

/// 复制 Skill 内容并跳过 `.git`，避免把仓库元数据带进中枢与同步包。
pub fn copy_skill_content(source: &Path, target: &Path) -> AppResult<()> {
    let source = resolve_dir_source(source);
    crate::storable_names::reject_unstorable_tree(&source, target)?;
    fs::create_dir_all(target)?;
    for entry in WalkDir::new(&source)
        .into_iter()
        .filter_entry(|entry| !is_vcs_dir(entry))
        .filter_map(Result::ok)
    {
        let relative = entry
            .path()
            .strip_prefix(&source)
            .map_err(|_| AppError::Message(format!("路径前缀剥离失败: {}", entry.path().display())))?;
        let destination = target.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&destination)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            copy_file_writable(entry.path(), &destination)?;
        }
    }
    Ok(())
}

/// 若路径是目录软链/Junction，解析为真实目录，避免 WalkDir 不跟链导致空复制。
pub fn resolve_dir_source(path: &Path) -> PathBuf {
    if is_symlink_path(path) {
        if let Ok(real) = fs::canonicalize(path) {
            return real;
        }
        if let Some(target) = read_symlink_target(path) {
            if target.is_relative() {
                if let Some(parent) = path.parent() {
                    return parent.join(target);
                }
            }
            return target;
        }
    }
    path.to_path_buf()
}

pub fn copy_dir_all(source: &Path, target: &Path) -> AppResult<()> {
    let source = resolve_dir_source(source);
    crate::storable_names::reject_unstorable_tree(&source, target)?;
    fs::create_dir_all(target)?;
    for entry in WalkDir::new(&source).into_iter().filter_map(Result::ok) {
        let relative = entry
            .path()
            .strip_prefix(&source)
            .map_err(|_| AppError::Message(format!("路径前缀剥离失败: {}", entry.path().display())))?;
        let destination = target.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&destination)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            copy_file_writable(entry.path(), &destination)?;
        }
    }
    Ok(())
}

/// 路径是否为符号链接/Junction（不跟随链接）。
pub fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// 读取符号链接/Junction 的目标路径（跟随语义由平台 API 决定）。
pub fn read_symlink_target(path: &Path) -> Option<PathBuf> {
    fs::read_link(path).ok()
}

#[cfg(windows)]
pub(crate) fn create_dir_symlink(source: &Path, target: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(source, target)
}

#[cfg(not(windows))]
pub(crate) fn create_dir_symlink(source: &Path, target: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}

/// Windows Junction：本地目录无需管理员/开发者模式。
#[cfg(windows)]
pub(crate) fn create_dir_junction(source: &Path, target: &Path) -> std::io::Result<()> {
    // mklink 把路径里的 /xxx 当成开关，只认反斜杠；重组路径各段即可统一分隔符。
    let native = |path: &Path| path.components().collect::<std::path::PathBuf>();
    let status = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(native(target))
        .arg(native(source))
        .creation_flags(CREATE_NO_WINDOW)
        // mklink 的提示不得混进本程序的标准输出（--json 与 stdio MCP 都靠它传结构化数据）。
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("mklink /J failed"))
    }
}

#[cfg(not(windows))]
pub(crate) fn create_dir_junction(_source: &Path, _target: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("junction unsupported"))
}

#[cfg(windows)]
fn remove_symlink(path: &Path) -> std::io::Result<()> {
    fs::remove_dir(path).or_else(|_| fs::remove_file(path))
}

#[cfg(not(windows))]
fn remove_symlink(path: &Path) -> std::io::Result<()> {
    fs::remove_file(path)
}

/// 安全移除目录、文件或软链接。如果路径是软链接，仅删除该链接节点，绝不伤及源目录。
pub fn remove_dir_or_symlink(path: &Path) -> AppResult<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            remove_symlink(path)?;
            return Ok(());
        }
    }
    if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// 优先创建目录链接（Symlink，失败则 Junction），最后回退复制。
/// 返回实际使用的分发方式。
pub fn symlink_or_copy_dir(source: &Path, target: &Path) -> AppResult<&'static str> {
    symlink_or_copy_dir_with(source, target, create_dir_symlink, create_dir_junction)
}

fn symlink_or_copy_dir_with<F, G>(source: &Path, target: &Path, symlink: F, junction: G) -> AppResult<&'static str>
where
    F: Fn(&Path, &Path) -> std::io::Result<()>,
    G: Fn(&Path, &Path) -> std::io::Result<()>,
{
    remove_dir_or_symlink(target)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if symlink(source, target).is_ok() { return Ok("symlink"); }
    if junction(source, target).is_ok() { return Ok("junction"); }
    copy_dir_all(source, target)?;
    Ok("copy")
}

/// 计算任意可序列化值的稳定指纹（sha256 over 键排序后的 JSON 表示）。
/// 与 Debug 格式化 + HashMap 迭代序不同，同一配置在任何进程/时刻算出同一指纹，
/// 用于 MCP 配置变更检测。
pub fn stable_fingerprint<T: Serialize>(value: &T) -> AppResult<String> {
    let json = serde_json::to_value(value).map_err(AppError::from)?;
    let mut hasher = Sha256::new();
    hash_value(&mut hasher, &json);
    Ok(format!("{:x}", hasher.finalize()))
}

fn hash_value(hasher: &mut Sha256, value: &serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            // 对象键排序后依次哈希，消除 HashMap 迭代顺序的不确定性
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                hasher.update(key.as_bytes());
                hasher.update(b"\0");
                hash_value(hasher, &map[key]);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                hash_value(hasher, item);
            }
        }
        _ => {
            hasher.update(value.to_string().as_bytes());
        }
    }
    hasher.update(b"\0");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// 来源所在的目录区分大小写、目标不区分：整体复制前就拒绝，不建目标目录，也不合并。
    #[cfg(windows)]
    #[test]
    fn copies_from_a_case_sensitive_folder_are_refused_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        crate::disk_names::make_case_sensitive(&source);
        fs::write(source.join("SKILL.md"), "body").unwrap();
        fs::write(source.join("A.md"), "upper").unwrap();
        fs::write(source.join("a.md"), "lower").unwrap();
        let target = temp.path().join("target");
        for (label, result) in [
            ("copy_dir_all", copy_dir_all(&source, &target)),
            ("copy_skill_content", copy_skill_content(&source, &target)),
            ("copy_content_tree", crate::library::copy_content_tree(&source, &target).map(|_| ())),
            ("copy_skill_tree", crate::variant_verification::copy_skill_tree(&source, &target)),
        ] {
            let error = result.expect_err(label).to_string();
            assert!(error.contains("A.md") && error.contains("a.md"), "{label}：{error}");
            assert!(!target.exists(), "{label}：拒绝时不应留下任何文件");
        }
        fs::remove_file(source.join("a.md")).unwrap();
        copy_dir_all(&source, &target).unwrap();
        assert_eq!(fs::read_to_string(target.join("A.md")).unwrap(), "upper");
    }

    /// 链接安装指向只读的资源库修订；从那里复制出来的内容归用户，必须可写。
    #[test]
    fn copies_of_read_only_files_are_writable() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        let file = source.join("SKILL.md");
        fs::write(&file, "只读\n").unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
        for (name, copy) in [
            ("all", copy_dir_all as fn(&Path, &Path) -> AppResult<()>),
            ("skill", copy_skill_content),
        ] {
            let target = temp.path().join(name);
            copy(&source, &target).unwrap();
            fs::write(target.join("SKILL.md"), "可写\n").unwrap();
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "只读\n");
        assert!(fs::metadata(&file).unwrap().permissions().readonly());
    }

    #[test]
    fn copy_dir_all_follows_symlink_source() {
        let real = tempfile::tempdir().unwrap();
        fs::write(real.path().join("SKILL.md"), "real-content").unwrap();
        let link_parent = tempfile::tempdir().unwrap();
        let link = link_parent.path().join("demo");
        symlink_or_copy_dir(real.path(), &link).unwrap();
        let target = tempfile::tempdir().unwrap();
        let dest = target.path().join("out");
        copy_dir_all(&link, &dest).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("SKILL.md")).unwrap(),
            "real-content"
        );
    }

    #[test]
    fn distribution_uses_copy_when_both_link_methods_fail() {
        let source = tempfile::tempdir().unwrap();
        let target_root = tempfile::tempdir().unwrap();
        fs::write(source.path().join("SKILL.md"), "fallback").unwrap();
        let target = target_root.path().join("demo");
        let fail = |_: &Path, _: &Path| Err(std::io::Error::other("unavailable"));
        assert_eq!(symlink_or_copy_dir_with(source.path(), &target, fail, fail).unwrap(), "copy");
        assert_eq!(fs::read_to_string(target.join("SKILL.md")).unwrap(), "fallback");
        assert!(!is_symlink_path(&target));
    }

    #[cfg(windows)]
    #[test]
    fn distribution_uses_junction_when_symlink_fails() {
        let source = tempfile::tempdir().unwrap();
        let target_root = tempfile::tempdir().unwrap();
        fs::write(source.path().join("SKILL.md"), "junction").unwrap();
        let target = target_root.path().join("demo");
        let fail = |_: &Path, _: &Path| Err(std::io::Error::other("unavailable"));
        assert_eq!(symlink_or_copy_dir_with(source.path(), &target, fail, create_dir_junction).unwrap(), "junction");
        assert_eq!(fs::read_to_string(target.join("SKILL.md")).unwrap(), "junction");
    }

    #[test]
    fn skill_content_hash_and_copy_ignore_git_dir() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        fs::write(a.path().join("SKILL.md"), "same").unwrap();
        fs::write(b.path().join("SKILL.md"), "same").unwrap();
        fs::create_dir_all(a.path().join(".git")).unwrap();
        fs::write(a.path().join(".git/index"), "clone-a").unwrap();
        assert_eq!(hash_skill_content(a.path()).unwrap(), hash_skill_content(b.path()).unwrap());

        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("copy");
        copy_skill_content(a.path(), &dest).unwrap();
        assert!(dest.join("SKILL.md").exists());
        assert!(!dest.join(".git").exists());
    }

    #[test]
    fn stable_fingerprint_is_deterministic_across_map_order() {
        // HashMap 迭代顺序随机，但指纹必须跨插入顺序一致
        let mut a = HashMap::new();
        a.insert("b".to_string(), "2".to_string());
        a.insert("a".to_string(), "1".to_string());
        let mut b = HashMap::new();
        b.insert("a".to_string(), "1".to_string());
        b.insert("b".to_string(), "2".to_string());
        assert_eq!(stable_fingerprint(&a).unwrap(), stable_fingerprint(&b).unwrap());
    }

    #[test]
    fn stable_fingerprint_differs_for_different_values() {
        assert_ne!(
            stable_fingerprint(&"hello").unwrap(),
            stable_fingerprint(&"world").unwrap()
        );
    }
}


