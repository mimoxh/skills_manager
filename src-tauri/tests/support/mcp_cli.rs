//! MCP 命令行验收测试的共用隔离与运行助手。mcp_distribution.rs 与 mcp_write_safety.rs 共用。
#![allow(dead_code)]

use crate::confirm::Entry;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
pub const MARKER: &str = ".skills-manager-isolation";
pub const ACCESS_KEY: &str = "FAKEAKIDSM22TEST";
pub const SECRET_KEY: &str = "fake-secret-sm22-do-not-use";

pub fn token(prefix: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", prefix, &id[..12])
}

pub fn isolated_instance(root: &Path, name: &str) -> PathBuf {
    let iso = root.join(name);
    for dir in [
        "home",
        "data",
        "hub",
        "tmp",
        "secrets",
        "home/.config",
        "home/.local/share",
        "home/.cache",
        "data/webview",
    ] {
        fs::create_dir_all(iso.join(dir)).unwrap();
    }
    if cfg!(windows) {
        fs::create_dir_all(iso.join("home/AppData/Roaming")).unwrap();
        fs::create_dir_all(iso.join("home/AppData/Local")).unwrap();
    }
    fs::write(iso.join(MARKER), "").unwrap();
    iso
}

/// 单个隔离实例（不带同步）。
pub fn single_instance(root: &Path) -> PathBuf {
    isolated_instance(root, "iso")
}

pub fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SM22_AK")
        .env_remove("SM22_SK");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

pub fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

pub fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

pub fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：\nstdout:\n{}\nstderr:\n{}",
        stdout_text(output),
        stderr_text(output)
    );
    serde_json::from_str(stdout_text(output).trim()).unwrap_or_else(|error| {
        panic!("{label} stdout 应为 JSON：{error}\n{}", stdout_text(output))
    })
}

pub fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 全新安装（没有旧版数据）时，第一次运行资源库命令自动初始化空资源库。
pub fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
    assert!(iso.join("data/library").is_dir(), "资源库应已初始化");
}

pub fn add_library_mcp(iso: &Path, config: &Value) {
    let text = config.to_string();
    let output =
        crate::confirm::write(|| run(&["add-library-mcp", "--config", &text, "--json"], iso));
    json_stdout(&output, "add-library-mcp");
}

pub fn library_mcp(iso: &Path, name: &str) -> Value {
    let list = json_stdout(
        &run(&["list-library-mcp", "--json"], iso),
        "list-library-mcp",
    );
    list.as_array()
        .expect("list-library-mcp 应为数组")
        .iter()
        .find(|server| server["name"] == name)
        .unwrap_or_else(|| panic!("资源库应有 MCP 服务 {name}：{list}"))
        .clone()
}

/// MCP 分发命令：参数原样传入，末尾加 --json。
pub fn distribute(iso: &Path, args: &[&str]) -> Output {
    let mut all = vec!["library-mcp-distribute".to_string()];
    all.extend(args.iter().map(|arg| arg.to_string()));
    all.push("--json".to_string());
    run_owned(&all, iso)
}

pub fn preview(iso: &Path, args: &[&str]) -> Value {
    let value = json_stdout(&distribute(iso, args), "library-mcp-distribute 预览");
    assert_eq!(
        value["executed"], false,
        "不带 --preview-id 只出预览：{value}"
    );
    assert!(
        value["previewId"].as_str().is_some_and(|id| !id.is_empty()),
        "预览应有 previewId：{value}"
    );
    value
}

/// 用同样的参数加 --preview-id（以及额外参数）确认。
pub fn confirm_preview(iso: &Path, args: &[&str], preview: &Value, extra: &[&str]) -> Value {
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let mut all: Vec<&str> = args.to_vec();
    all.push("--preview-id");
    all.push(&preview_id);
    all.extend_from_slice(extra);
    let value = json_stdout(
        &crate::confirm::write(|| distribute(iso, &all)),
        "library-mcp-distribute 确认",
    );
    assert_eq!(value["executed"], true, "确认后应执行：{value}");
    value
}

pub fn item<'a>(value: &'a Value, id: &str) -> &'a Value {
    value["items"]
        .as_array()
        .unwrap_or_else(|| panic!("应有 items：{value}"))
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("应有项 {id}：{value}"))
}

pub fn read_toml(path: &Path) -> toml::Value {
    toml::from_str(&fs::read_to_string(path).unwrap())
        .unwrap_or_else(|error| panic!("{} 应为合法 TOML：{error}", path.display()))
}

pub fn scan_mcp(iso: &Path) -> Value {
    json_stdout(&run(&["scan-mcp", "--json"], iso), "scan-mcp")
}

pub fn configure_sync(iso: &Path, endpoint: &str, bucket: &str) {
    let output = crate::confirm::write(|| {
        run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                bucket,
                "--access-key-id-env",
                "SM22_AK",
                "--secret-access-key-env",
                "SM22_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("SM22_AK", ACCESS_KEY), ("SM22_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

pub fn sync(iso: &Path, label: &str) -> Value {
    json_stdout(&run(&["library-sync", "--json"], iso), label)
}

/// 两个隔离实例连同一个回环 S3 桶；返回 (s3, A, B)。
pub fn synced_pair(temp: &Path) -> (crate::local_s3::LocalS3, PathBuf, PathBuf) {
    let s3 = crate::local_s3::LocalS3::start(
        &temp.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        crate::local_s3::Policy::default(),
    );
    let iso_a = isolated_instance(temp, "iso-a");
    let iso_b = isolated_instance(temp, "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b)
}

/// 单实例并初始化资源库。
pub fn ready_instance(temp: &Path) -> PathBuf {
    let iso = isolated_instance(temp, "iso");
    initialize_library(&iso);
    iso
}

pub fn add_agent(iso: &Path, args: &[&str]) {
    let mut all = vec!["add-agent"];
    all.extend_from_slice(args);
    let output = crate::confirm::write(|| run(&all, iso));
    assert!(
        output.status.success(),
        "add-agent {args:?} 失败：\n{}{}",
        stdout_text(&output),
        stderr_text(&output)
    );
}

pub fn custom_agent_target(iso: &Path, name: &str) -> String {
    let agents = json_stdout(&run(&["list-agents", "--json"], iso), "list-agents");
    let id = agents
        .as_array()
        .expect("list-agents 应为数组")
        .iter()
        .find(|agent| agent["name"] == name)
        .unwrap_or_else(|| panic!("应有自定义 Harness {name}：{agents}"))["id"]
        .as_str()
        .unwrap()
        .to_string();
    format!("custom:{id}")
}

/// 平台的应用配置目录（隔离用户目录下）：Trae 的 mcp.json 在其中的 Trae/User 下。
pub fn app_config_dir(iso: &Path) -> PathBuf {
    let home = iso.join("home");
    if cfg!(windows) {
        home.join("AppData/Roaming")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    }
}

pub fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap())
        .unwrap_or_else(|error| panic!("{} 应为合法 JSON：{error}", path.display()))
}

pub fn assert_no_secret_in(output: &Output, secrets: &[&str], label: &str) {
    let all = format!("{}{}", stdout_text(output), stderr_text(output));
    for secret in secrets {
        assert!(!all.contains(secret), "{label} 输出不得包含真实密钥");
    }
}
