//! 夹具：直接问磁盘两个名字是否指向同一个位置（取决于所在的卷，不取决于系统）。

#![allow(dead_code)]

use std::{fs, path::Path};

pub fn share_a_place(dir: &Path, a: &str, b: &str) -> bool {
    let probe = tempfile::tempdir_in(dir).unwrap();
    fs::write(probe.path().join(a), "").unwrap();
    probe.path().join(b).exists()
}

/// 目录所在的卷是否把只差大小写的名字当作同一个。
pub fn ignores_case(dir: &Path) -> bool {
    share_a_place(dir, "case-probe", "CASE-PROBE")
}

/// Windows 可以把单个空目录设为区分大小写，新建的子目录会继承。
#[cfg(windows)]
pub fn make_case_sensitive(dir: &Path) {
    let output = std::process::Command::new("fsutil.exe")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(dir)
        .arg("enable")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    assert!(!ignores_case(dir), "设置应立即生效并由子目录继承");
}
