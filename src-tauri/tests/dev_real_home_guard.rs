#![cfg(all(debug_assertions, unix))]

//! 工单 #4：debug 构建不得在账户真实主目录中启动。
//! 子进程只用受控环境启动真实程序，绝不依赖测试进程自己的 HOME。
//! 只在 Unix 上运行：Windows 的有效主目录取自 Known Folder，无法用临时目录模拟，无参数用例会真的拉起桌面。

use std::{
    fs,
    io::Read,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const WAIT_LIMIT: Duration = Duration::from_secs(20);

struct CapturedRun {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

fn entry_count(root: &Path) -> usize {
    fn walk(dir: &Path, count: &mut usize) {
        for entry in fs::read_dir(dir).expect("统计目录条目") {
            let path = entry.expect("读取目录条目").path();
            *count += 1;
            if path.is_dir() {
                walk(&path, count);
            }
        }
    }
    let mut count = 0;
    if root.exists() {
        walk(root, &mut count);
    }
    count
}

fn wait_captured(mut child: Child) -> CapturedRun {
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("轮询子进程") {
            let mut out = Vec::new();
            let mut err = Vec::new();
            stdout.read_to_end(&mut out).expect("读取 stdout");
            stderr.read_to_end(&mut err).expect("读取 stderr");
            return CapturedRun {
                status,
                stdout: String::from_utf8_lossy(&out).to_string(),
                stderr: String::from_utf8_lossy(&err).to_string(),
            };
        }
        if started.elapsed() >= WAIT_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "子进程超过 {:?} 未退出，已终止（可能误启动了桌面程序）",
                WAIT_LIMIT
            );
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn run_controlled(args: &[&str], fake: &Path, real_home: &Path, allow: bool) -> CapturedRun {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env_clear()
        .env("HOME", fake)
        .env("CFFIXED_USER_HOME", fake)
        .env("TMPDIR", fake.join("tmp"))
        .env("PATH", "/usr/bin:/bin")
        .env("SKILLS_MANAGER_DEV_TEST_REAL_HOME", real_home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if allow {
        command.env("SKILLS_MANAGER_DEV_ALLOW_REAL_HOME", "1");
    }
    let child = command.spawn().expect("启动被测程序");
    wait_captured(child)
}

fn assert_empty_tree(path: &Path, label: &str) {
    assert_eq!(
        entry_count(path),
        0,
        "{label} 下应递归零条目：{}",
        path.display()
    );
}

#[test]
fn no_args_desktop_launch_is_refused_in_real_home_without_writing() {
    let fake_temp = tempfile::tempdir().unwrap();
    let fake = fake_temp.path();
    let run = run_controlled(&[], fake, fake, false);
    assert_eq!(run.status.code(), Some(2), "stderr：{}", run.stderr);
    assert!(
        run.stderr.contains("SKILLS_MANAGER_DEV_ALLOW_REAL_HOME"),
        "stderr 应提示显式放行变量：{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("SKILLS_MANAGER_ISOLATION_ROOT"),
        "stderr 应提示隔离根目录变量：{}",
        run.stderr
    );
    assert_empty_tree(fake, "fake");
}

#[test]
fn help_is_refused_in_real_home_without_writing() {
    let fake_temp = tempfile::tempdir().unwrap();
    let fake = fake_temp.path();
    let run = run_controlled(&["--help"], fake, fake, false);
    assert_eq!(run.status.code(), Some(2), "stderr：{}", run.stderr);
    assert!(
        run.stdout.is_empty(),
        "被拒绝时 stdout 应为空：{}",
        run.stdout
    );
    assert!(
        run.stderr.contains("SKILLS_MANAGER_DEV_ALLOW_REAL_HOME"),
        "stderr 应提示显式放行变量：{}",
        run.stderr
    );
    assert!(
        run.stderr.contains("SKILLS_MANAGER_ISOLATION_ROOT"),
        "stderr 应提示隔离根目录变量：{}",
        run.stderr
    );
    assert_empty_tree(fake, "fake");
}

#[test]
fn help_runs_when_home_is_not_the_real_home() {
    let fake_temp = tempfile::tempdir().unwrap();
    let real_temp = tempfile::tempdir().unwrap();
    let fake = fake_temp.path();
    let real = real_temp.path();
    let run = run_controlled(&["--help"], fake, real, false);
    assert_eq!(run.status.code(), Some(0), "stderr：{}", run.stderr);
    assert!(
        run.stdout.contains("Skills Manager CLI & MCP"),
        "stdout 应含稳定帮助文本：{}",
        run.stdout
    );
    assert_empty_tree(fake, "fake");
    assert_empty_tree(real, "real");
}

#[test]
fn explicit_allow_lets_help_run_in_real_home() {
    let fake_temp = tempfile::tempdir().unwrap();
    let fake = fake_temp.path();
    let run = run_controlled(&["--help"], fake, fake, true);
    assert_eq!(run.status.code(), Some(0), "stderr：{}", run.stderr);
    assert!(
        run.stdout.contains("Skills Manager CLI & MCP"),
        "stdout 应含稳定帮助文本：{}",
        run.stdout
    );
}
