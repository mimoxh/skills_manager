//! 工单 #25「MCP 分发与配置保护」验收测试：只通过真实程序的 CLI（T2）、stdio MCP（T3）
//! 与真实 Codex / Claude Code（T4，产品 sandbox 内只读列出）验收。
//!
//! 每个测试新建带隔离标记的根目录，Harness 配置都在隔离用户目录里合成；需要「对端同步来的
//! 服务」时用进程内回环 S3（127.0.0.1）。密钥一律是明显虚构的值，子进程 PATH 不含真实 Harness。

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM22TEST";
const SECRET_KEY: &str = "fake-secret-sm22-do-not-use";

fn token(prefix: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", prefix, &id[..12])
}

fn isolated_instance(root: &Path, name: &str) -> PathBuf {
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

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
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
    command.output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：\nstdout:\n{}\nstderr:\n{}",
        stdout_text(output),
        stderr_text(output)
    );
    serde_json::from_str(stdout_text(output).trim()).unwrap_or_else(|error| {
        panic!(
            "{label} stdout 应为 JSON：{error}\n{}",
            stdout_text(output)
        )
    })
}

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 全新安装（没有旧版数据）时，第一次运行资源库命令自动初始化空资源库。
fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
    assert!(iso.join("data/library").is_dir(), "资源库应已初始化");
}

fn configure_sync(iso: &Path, endpoint: &str, bucket: &str) {
    let output = run_with_env(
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
    );
    json_stdout(&output, "library-sync-config");
}

fn sync(iso: &Path, label: &str) -> Value {
    json_stdout(&run(&["library-sync", "--json"], iso), label)
}

/// 两个隔离实例连同一个回环 S3 桶；返回 (s3, A, B)。
fn synced_pair(temp: &Path) -> (LocalS3, PathBuf, PathBuf) {
    let s3 = LocalS3::start(
        &temp.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp, "iso-a");
    let iso_b = isolated_instance(temp, "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b)
}

fn add_library_mcp(iso: &Path, config: &Value) {
    let text = config.to_string();
    let output = run(&["add-library-mcp", "--config", &text, "--json"], iso);
    json_stdout(&output, "add-library-mcp");
}

fn library_mcp(iso: &Path, name: &str) -> Value {
    let list = json_stdout(&run(&["list-library-mcp", "--json"], iso), "list-library-mcp");
    list.as_array()
        .expect("list-library-mcp 应为数组")
        .iter()
        .find(|server| server["name"] == name)
        .unwrap_or_else(|| panic!("资源库应有 MCP 服务 {name}：{list}"))
        .clone()
}

/// MCP 分发命令：参数原样传入，末尾加 --json。
fn distribute(iso: &Path, args: &[&str]) -> Output {
    let mut all = vec!["library-mcp-distribute".to_string()];
    all.extend(args.iter().map(|arg| arg.to_string()));
    all.push("--json".to_string());
    run_owned(&all, iso)
}

fn preview(iso: &Path, args: &[&str]) -> Value {
    let value = json_stdout(&distribute(iso, args), "library-mcp-distribute 预览");
    assert_eq!(value["executed"], false, "不带 --preview-id 只出预览：{value}");
    assert!(
        value["previewId"].as_str().is_some_and(|id| !id.is_empty()),
        "预览应有 previewId：{value}"
    );
    value
}

/// 用同样的参数加 --preview-id（以及额外参数）确认。
fn confirm(iso: &Path, args: &[&str], preview: &Value, extra: &[&str]) -> Value {
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let mut all: Vec<&str> = args.to_vec();
    all.push("--preview-id");
    all.push(&preview_id);
    all.extend_from_slice(extra);
    let value = json_stdout(&distribute(iso, &all), "library-mcp-distribute 确认");
    assert_eq!(value["executed"], true, "确认后应执行：{value}");
    value
}

fn item<'a>(value: &'a Value, id: &str) -> &'a Value {
    value["items"]
        .as_array()
        .unwrap_or_else(|| panic!("应有 items：{value}"))
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("应有项 {id}：{value}"))
}

fn read_toml(path: &Path) -> toml::Value {
    toml::from_str(&fs::read_to_string(path).unwrap())
        .unwrap_or_else(|error| panic!("{} 应为合法 TOML：{error}", path.display()))
}

const CODEX_USER_CONFIG: &str = r#"# 用户手写的 Codex 配置（合成，测试用）
model = "o3" # 行尾注释：默认模型

[profiles.fast]
# 小节内注释
model = "o4-mini"

# 用户自己的 MCP 服务，不归 Skills Manager 管理
[mcp_servers.mine]
command = "my-own-mcp"
args = ["--port", "7001"]
"#;

/// TDD 入口：隔离 Codex 配置里有无关条目与注释；写入两个 MCP 服务，其中一个缺密钥。
/// 无关条目与注释保留，缺密钥的项暂停为「待补填」，另一项写入。
#[test]
fn codex_write_keeps_unrelated_entries_pauses_missing_secret_and_writes_the_other() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = synced_pair(temp.path());

    // A 添加带密钥的 beta，同步到 B：B 只有占位符，缺密钥。
    let beta_secret = token("FAKE-sm22-beta-key");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {"beta": {
            "command": "npx",
            "args": ["-y", "beta-mcp"],
            "env": {"BETA_API_KEY": beta_secret}
        }}}),
    );
    sync(&iso_a, "A 同步");
    sync(&iso_b, "B 同步");
    let beta_b = library_mcp(&iso_b, "beta");
    assert_eq!(beta_b["missingSecrets"], json!(["env.BETA_API_KEY"]));
    assert_eq!(beta_b["writable"], false);

    // B 本机添加不含密钥的 alpha。
    add_library_mcp(
        &iso_b,
        &json!({"mcpServers": {"alpha": {
            "command": "npx",
            "args": ["-y", "alpha-mcp"],
            "env": {"LOG_LEVEL": "info"}
        }}}),
    );

    let codex_config = iso_b.join("home/.codex/config.toml");
    write_file(&codex_config, CODEX_USER_CONFIG);

    let args = ["--target", "alpha=codex", "--target", "beta=codex"];
    let planned = preview(&iso_b, &args);
    assert_eq!(
        fs::read_to_string(&codex_config).unwrap(),
        CODEX_USER_CONFIG,
        "预览不得改动 Codex 配置"
    );
    let alpha = item(&planned, "alpha@codex");
    assert_eq!(alpha["status"], "ready", "alpha 可写入：{alpha}");
    assert_eq!(alpha["action"], "install");
    assert_eq!(alpha["defaultSelected"], true);
    let beta = item(&planned, "beta@codex");
    assert_eq!(beta["status"], "pendingFill", "beta 缺密钥应待补填：{beta}");
    assert_eq!(beta["selectable"], false);
    assert_eq!(beta["defaultSelected"], false);
    assert_eq!(beta["missingSecrets"], json!(["env.BETA_API_KEY"]));
    assert!(
        beta["reason"].as_str().is_some_and(|r| r.contains("待补填")),
        "beta 的原因应写明待补填：{beta}"
    );

    let done = confirm(&iso_b, &args, &planned, &[]);
    assert_eq!(item(&done, "alpha@codex")["result"], "succeeded", "{done}");
    assert_eq!(item(&done, "beta@codex")["result"], "skipped", "{done}");

    let written = fs::read_to_string(&codex_config).unwrap();
    for line in CODEX_USER_CONFIG.lines() {
        assert!(
            written.lines().any(|candidate| candidate == line),
            "原有行应保留：{line:?}\n写入后：\n{written}"
        );
    }
    let parsed = read_toml(&codex_config);
    assert_eq!(parsed["model"].as_str(), Some("o3"));
    assert_eq!(parsed["profiles"]["fast"]["model"].as_str(), Some("o4-mini"));
    assert_eq!(
        parsed["mcp_servers"]["mine"]["command"].as_str(),
        Some("my-own-mcp")
    );
    let alpha_entry = &parsed["mcp_servers"]["alpha"];
    assert_eq!(alpha_entry["command"].as_str(), Some("npx"));
    assert_eq!(
        alpha_entry["args"],
        toml::Value::Array(vec!["-y".into(), "alpha-mcp".into()])
    );
    assert_eq!(alpha_entry["env"]["LOG_LEVEL"].as_str(), Some("info"));
    assert!(
        parsed["mcp_servers"].get("beta").is_none(),
        "待补填的 beta 不得写入：\n{written}"
    );
    assert!(!written.contains(&beta_secret));
}
