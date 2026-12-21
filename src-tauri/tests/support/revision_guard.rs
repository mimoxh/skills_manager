//! 夹具：用系统自带工具解除资源库修订的只读保护，模拟旧版留下的修订或绕过保护的改动。
//! 与 README 里给用户的手工解除办法一致；产品本身不提供「解除后原地修改」的入口。
#![allow(dead_code)]

use std::path::Path;

/// 解除目录树的保护；没有保护时不变。树里若要放指向外部的链接，先调用本函数再放。
pub fn strip_protection(root: &Path) {
    #[cfg(windows)]
    {
        let root = root.components().collect::<std::path::PathBuf>();
        run_tool(std::process::Command::new("icacls").arg(&root).args([
            "/remove:d",
            "*S-1-1-0",
            "/T",
            "/L",
            "/Q",
        ]));
        run_tool(
            std::process::Command::new("attrib")
                .arg("-R")
                .arg(root.join("*"))
                .args(["/S", "/D"]),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::symlink_metadata(root).unwrap();
        if meta.file_type().is_symlink() {
            return;
        }
        let mut permissions = meta.permissions();
        permissions.set_mode(permissions.mode() | 0o200);
        std::fs::set_permissions(root, permissions).unwrap();
        if meta.is_dir() {
            for entry in std::fs::read_dir(root).unwrap() {
                strip_protection(&entry.unwrap().path());
            }
        }
    }
}

#[cfg(windows)]
fn run_tool(command: &mut std::process::Command) {
    let output = command.output().expect("启动系统工具失败");
    assert!(
        output.status.success(),
        "解除保护失败：{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
