#![cfg(unix)]
//! 工单 01：隔离实例启动的 git 子进程看不到隔离根目录之外的凭据助手。
//!
//! 探针只调用真实 git 读取配置，不发网络请求、不调用任何凭据助手。

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::Command,
};

#[test]
fn git_children_see_no_credential_helper_from_outside_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();

    let original_path = std::env::var_os("PATH").expect("PATH 不存在");
    let real_git = std::env::split_paths(&original_path)
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .expect("PATH 中找不到真实 git");

    let bin = outside.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let probe_git = bin.join("git");
    fs::write(
        &probe_git,
        "#!/bin/sh\n\"$SM_TEST_REAL_GIT\" config --show-origin --get-all credential.helper > \"$SM_TEST_GIT_PROBE\" 2>&1\nexit 1\n",
    )
    .unwrap();
    let mut permissions = fs::metadata(&probe_git).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&probe_git, permissions).unwrap();

    let decoy = outside.join("decoy.gitconfig");
    fs::write(&decoy, "[credential]\n\thelper = decoy-global\n").unwrap();
    let probe = outside.join("git-probe.txt");

    let mut path_entries = vec![bin];
    path_entries.extend(std::env::split_paths(&original_path));
    let path = std::env::join_paths(path_entries).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"))
        .args(["inspect", "https://example.invalid/owner/repo"])
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env("PATH", path)
        .env("SM_TEST_REAL_GIT", &real_git)
        .env("SM_TEST_GIT_PROBE", &probe)
        .env("GIT_CONFIG_GLOBAL", &decoy)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "credential.helper")
        .env("GIT_CONFIG_VALUE_0", "decoy-env")
        .output()
        .expect("启动程序失败");
    let program_output = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(
        probe.exists(),
        "探针 git 未被执行，隔离实例没有启动 git；程序输出：\n{program_output}"
    );
    let content = fs::read_to_string(&probe).unwrap();
    assert!(
        content.trim().is_empty(),
        "隔离实例的 git 子进程仍能看到外部凭据助手：\n{content}"
    );
}
