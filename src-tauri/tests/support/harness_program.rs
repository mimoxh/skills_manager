//! 本机真实 Harness 程序的位置；没有就让用例注明未验证。
#![allow(dead_code)]

use std::path::{Path, PathBuf};

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    // npm 在 Windows 上会放一个同名、无扩展名的 sh 脚本，不能选它。
    let names = if cfg!(windows) {
        [".com", ".exe", ".bat", ".cmd"]
            .map(|extension| format!("{name}{extension}"))
            .to_vec()
    } else {
        vec![name.to_string()]
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|dir| {
            names
                .iter()
                .map(move |name| dir.join(name))
                .collect::<Vec<_>>()
        })
        .find(|path| path.is_file())
}

pub fn on_path(name: &str) -> bool {
    find_on_path(name).is_some()
}

/// 在产品的隔离命令（清空环境变量 + macOS sandbox-exec 禁网、只允许写隔离根）里运行真实 Harness，
/// 超时即结束进程；返回（退出成功，stdout，stderr）。
pub fn run_real_harness(binary: &Path, args: &[&str], iso: &Path) -> (bool, String, String) {
    let mut command =
        skill_sync_manager_lib::variant_verification::isolated_command(binary, args, iso)
            .expect("构造隔离命令");
    // 本程序把 Claude Code 的用户级 MCP 写到 $HOME/.claude.json（Claude Code 的默认位置）；
    // 设置 CLAUDE_CONFIG_DIR 会让 Claude Code 改读别处，所以这里只用隔离 HOME。
    command
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("启动真实 Harness");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}
