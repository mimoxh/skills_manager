//! 夹具：解除合成修订的只读保护，模拟旧版留下的修订或绕过保护的改动。
//! 只处理测试自己临时隔离根里的资源库；产品本身不提供「解除后原地修改」的入口。
#![allow(dead_code)]

use std::{
    fs,
    path::{Path, PathBuf},
};

/// 允许夹具改动 `target`：文件只放开这一个，目录放开其下的普通文件与目录。
/// `target` 可以经链接安装给出；先解析出真实位置，不在本测试临时根的资源库里就拒绝。
/// 之后逐项处理，遇到链接一律跳过。
pub fn allow_tampering(iso: &Path, target: &Path) {
    let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
    let iso = fs::canonicalize(iso).unwrap();
    assert!(
        iso != temp && iso.starts_with(&temp) && iso.join(".skills-manager-isolation").is_file(),
        "不是测试临时隔离根：{}",
        iso.display()
    );
    let real = fs::canonicalize(target).unwrap();
    assert!(
        real.starts_with(iso.join("data").join("library")),
        "真实位置不在本测试的资源库里：{}",
        real.display()
    );
    release(&real);
}

fn release(path: &Path) {
    let meta = fs::symlink_metadata(path).unwrap();
    if meta.file_type().is_symlink() {
        return;
    }
    release_one(path, &meta);
    if meta.is_dir() {
        let children: Vec<PathBuf> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        for child in children {
            release(&child);
        }
    }
}

#[cfg(unix)]
fn release_one(path: &Path, meta: &fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = meta.permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    fs::set_permissions(path, permissions).unwrap();
}

/// 用系统自带的 icacls 移除「拒绝所有人」那一条；不递归，只作用于这一项。
#[cfg(windows)]
fn release_one(path: &Path, meta: &fs::Metadata) {
    let text = path.to_string_lossy().to_string();
    let output = std::process::Command::new("icacls")
        .arg(text.strip_prefix(r"\\?\").unwrap_or(&text))
        .args(["/remove:d", "*S-1-1-0", "/L", "/Q"])
        .output()
        .expect("启动 icacls 失败");
    assert!(
        output.status.success(),
        "解除保护失败：{text}：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if meta.is_file() {
        let mut permissions = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows 上只是清除只读属性
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).unwrap();
    }
}
