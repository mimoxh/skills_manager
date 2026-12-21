//! 工单 #6（P1）：迁移前 CLI 与 stdio MCP 统一拒绝且零写入；全新安装先初始化空资源库。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 预先创建隔离入场每次启动都会创建的空目录，使快照只反映被测行为本身。
fn isolation_scaffold(iso: &Path) {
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
}

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(String),
    Symlink(String),
}

/// 完整快照（sha256 字节级）：文件 → 内容摘要，符号链接 → 链接目标，目录 → 标记。
fn full_snapshot(root: &Path, exclude: &[&str]) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, exclude: &[&str], out: &mut BTreeMap<String, SnapEntry>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if confirm::is_registry(&path) {
                continue;
            }
            if exclude
                .iter()
                .any(|ex| rel == *ex || rel.starts_with(&format!("{ex}/")))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if meta.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, exclude, out);
            } else if meta.is_file() {
                out.insert(rel, SnapEntry::File(sha256_hex(&fs::read(&path).unwrap())));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, exclude, &mut out);
    }
    out
}

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

fn empty_sandbox() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(MARKER), "").unwrap();
    Sandbox { _temp: temp, root }
}

/// 旧版装置：state.json 中一个 custom Agent（skillsPath 在隔离根内）、中枢 pdf-tools、Harness config.toml。
fn legacy_sandbox() -> Sandbox {
    let sandbox = empty_sandbox();
    let root = &sandbox.root;
    isolation_scaffold(root);

    let pdf = root.join("hub/pdf-tools");
    fs::create_dir_all(&pdf).unwrap();
    fs::write(pdf.join("SKILL.md"), PDF_SKILL_MD).unwrap();

    let codex_skills = root.join("home/.codex/skills");
    fs::create_dir_all(&codex_skills).unwrap();
    fs::write(
        root.join("home/.codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();

    let agent_id = format!("custom:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": agent_id,
            "name": "Codex Custom",
            "type": "custom",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": { "pdf-tools": ["文档"] },
        "agentTags": {},
    });
    fs::write(
        root.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    sandbox
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .entry_output()
        .expect("启动程序失败")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_gate_refusal(root: &Path, args: &[&str], before: &BTreeMap<String, SnapEntry>) {
    let output = run(root, args);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{args:?} 应以退出码 1 拒绝：\n{}{}",
        stdout(&output),
        stderr(&output)
    );
    let err = stderr(&output);
    for needle in [
        "请先完成迁移",
        "migration-preview",
        "migration-confirm",
        "桌面",
    ] {
        assert!(
            err.contains(needle),
            "{args:?}  stderr 应包含 {needle}：\n{err}"
        );
    }
    assert!(
        stdout(&output).is_empty(),
        "{args:?} stdout 应为空：\n{}",
        stdout(&output)
    );
    assert_eq!(
        &full_snapshot(root, &[]),
        before,
        "{args:?} 不得写入任何文件"
    );
    assert!(
        !root.join("data/catalog-index.sqlite").exists(),
        "{args:?} 不得创建 catalog-index.sqlite"
    );
    assert!(
        !root.join("data/library").is_dir(),
        "{args:?} 不得创建 data/library"
    );
}

#[test]
fn pending_cli_rejects_every_ordinary_command_and_writes_nothing() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;
    let inbox = root.join("inbox/demo");
    fs::create_dir_all(&inbox).unwrap();
    fs::write(inbox.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    let before = full_snapshot(root, &[]);
    let xskills = root.join("home/x/skills");
    let install_source = root.join("inbox/demo");
    for args in [
        vec!["list-agents"],
        vec!["list-agents", "--json"],
        vec!["harness-presets", "--json"],
        vec!["list-skills"],
        vec!["sync"],
        vec!["scan-mcp", "--json"],
        vec!["list-library-mcp"],
        vec!["library-list"],
        vec![
            "add-agent",
            "custom",
            "--name",
            "X",
            "--path",
            &xskills.to_string_lossy(),
        ],
        vec!["install", &install_source.to_string_lossy(), "-y"],
        vec!["no-such-command"],
        vec!["--version"],
    ] {
        assert_gate_refusal(root, &args, &before);
    }
}

#[test]
fn pending_help_prints_usage_and_writes_nothing() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;
    let before = full_snapshot(root, &[]);
    for args in [["--help"], ["-h"], ["help"]] {
        let output = run(root, &args);
        assert!(
            output.status.success(),
            "{args:?} 应成功：\n{}",
            stderr(&output)
        );
        assert!(
            stdout(&output).contains("用法"),
            "{args:?} stdout 应包含用法：\n{}",
            stdout(&output)
        );
        assert_eq!(&full_snapshot(root, &[]), &before, "{args:?} 不得写入");
    }
}

#[test]
fn pending_allowed_commands_still_work_and_migration_unlocks_ordinary_commands() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    let output = run(root, &["migration-status", "--json"]);
    assert!(
        output.status.success(),
        "migration-status：\n{}",
        stderr(&output)
    );
    let status: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    assert_eq!(status["needsPreview"], json!(true), "迁移前应需要预览");

    let output = run(root, &["migration-rollback"]);
    assert!(!output.status.success(), "未初始化时回退应失败");
    let err = stderr(&output);
    assert!(
        err.contains("新版资源库未初始化"),
        "回退应报自己的拒绝：\n{err}"
    );
    assert!(!err.contains("请先完成迁移"), "回退不应报守卫提示：\n{err}");

    let output = run(root, &["isolation-clean"]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "缺参 isolation-clean 应退出 2"
    );
    assert!(
        stderr(&output).contains("用法"),
        "应打印用法：\n{}",
        stderr(&output)
    );

    let before = full_snapshot(root, &["data/migration"]);
    let output = run(root, &["migration-preview", "--json"]);
    assert!(
        output.status.success(),
        "migration-preview：\n{}",
        stderr(&output)
    );
    let preview: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    assert_eq!(
        full_snapshot(root, &["data/migration"]),
        before,
        "预览不得改动 data/migration 之外的任何内容"
    );

    let output = confirm::write(|| run(root, &["migration-confirm", "--preview-id", &preview_id]));
    assert!(
        output.status.success(),
        "migration-confirm：\n{}",
        stderr(&output)
    );

    let output = run(root, &["list-agents", "--json"]);
    assert!(
        output.status.success(),
        "迁移后 list-agents：\n{}",
        stderr(&output)
    );

    let output = run(root, &["migration-status", "--json"]);
    assert!(output.status.success());
    let status: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    assert_eq!(status["needsPreview"], json!(false), "迁移后不再需要预览");
}

struct Mcp {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Mcp {
    fn spawn(root: &Path) -> Mcp {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("启动 MCP 失败");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, request: Value) {
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn call(&mut self, request: Value) -> Value {
        self.send(request);
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("MCP 响应不是 JSON：{e}\n{line}"))
    }

    fn finish(mut self) -> (std::process::ExitStatus, String) {
        drop(self.stdin);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let mut err = String::new();
                use std::io::Read;
                self.child
                    .stderr
                    .take()
                    .unwrap()
                    .read_to_string(&mut err)
                    .unwrap();
                return (status, err);
            }
            assert!(Instant::now() < deadline, "MCP 进程未在 10 秒内退出");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn pending_stdio_mcp_serves_handshake_but_refuses_every_tool_call_without_writes() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;
    let before = full_snapshot(root, &[]);

    let mut mcp = Mcp::spawn(root);
    let init = mcp.call(
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"guard-test","version":"0"}}}),
    );
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        json!("skills-manager"),
        "initialize 应返回 serverInfo：{init}"
    );
    mcp.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let tools = mcp.call(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == json!("list_agents")),
        "tools/list 应包含 list_agents：{tools}"
    );
    for (index, tool) in [
        "list_agents",
        "list_harness_presets",
        "list_library_mcp_servers",
    ]
    .iter()
    .enumerate()
    {
        let response = mcp.call(
            json!({"jsonrpc":"2.0","id":index + 2,"method":"tools/call","params":{"name":tool,"arguments":{}}}),
        );
        let result = &response["result"];
        assert_eq!(
            result["isError"],
            json!(true),
            "{tool} 应返回错误结果：{result}"
        );
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("migration-preview"),
            "{tool} 文本应含 migration-preview：{text}"
        );
        assert!(
            text.contains("请先完成迁移"),
            "{tool} 文本应含请先完成迁移：{text}"
        );
    }
    let (status, err) = mcp.finish();
    assert!(status.success(), "MCP 进程应正常退出：{status}");
    assert!(err.contains("请先完成迁移"), "stderr 应含守卫提示：\n{err}");

    assert_eq!(full_snapshot(root, &[]), before, "MCP 拒绝期间不得写入");
    assert!(!root.join("data/catalog-index.sqlite").exists());
    assert!(!root.join("data/library").is_dir());
}

#[test]
fn fresh_install_first_and_second_commands_succeed_with_empty_library() {
    let sandbox = empty_sandbox();
    let root = &sandbox.root;

    let output = run(root, &["list-agents", "--json"]);
    assert!(
        output.status.success(),
        "首次 list-agents：\n{}",
        stderr(&output)
    );

    let index_text = fs::read_to_string(root.join("data/library/library.json"))
        .expect("首次命令后应初始化空资源库");
    let index: Value = serde_json::from_str(&index_text).unwrap();
    assert_eq!(index["formatVersion"], json!(1));
    assert_eq!(
        index["migration"],
        Value::Null,
        "全新安装 migration 应为 null"
    );
    assert_eq!(index["skills"], json!([]));
    assert_eq!(index["categories"], json!([]));

    let output = run(root, &["migration-status", "--json"]);
    assert!(output.status.success());
    let status: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    assert_eq!(status["libraryInitialized"], json!(true));
    assert_eq!(
        status["needsPreview"],
        json!(false),
        "state.json 由新版自己创建，不得误判为旧版数据"
    );

    let output = run(root, &["list-agents", "--json"]);
    assert!(
        output.status.success(),
        "第二次 list-agents：\n{}",
        stderr(&output)
    );

    let output = run(root, &["library-list", "--json"]);
    assert!(
        output.status.success(),
        "library-list：\n{}",
        stderr(&output)
    );
    let listing: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    assert_eq!(
        listing["skills"].as_array().unwrap().len(),
        0,
        "空资源库应无技能"
    );

    let migration_dir = root.join("data/migration");
    if migration_dir.exists() {
        let leftovers: Vec<_> = fs::read_dir(&migration_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".library-staging-")
            })
            .collect();
        assert!(leftovers.is_empty(), "不得残留 staging：{leftovers:?}");
    }
}

#[test]
fn fresh_install_stdio_mcp_initializes_library_and_serves_tools() {
    let sandbox = empty_sandbox();
    let root = &sandbox.root;

    let mut mcp = Mcp::spawn(root);
    mcp.call(
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"guard-test","version":"0"}}}),
    );
    mcp.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let response = mcp.call(
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_agents","arguments":{}}}),
    );
    assert_ne!(
        response["result"]["isError"],
        json!(true),
        "list_agents 不应报错：{response}"
    );
    let (status, _) = mcp.finish();
    assert!(status.success(), "MCP 进程应正常退出：{status}");

    assert!(
        root.join("data/library").is_dir(),
        "MCP 首次调用应初始化空资源库"
    );
    let output = run(root, &["migration-status", "--json"]);
    assert!(output.status.success());
    let status_json: Value = serde_json::from_str(stdout(&output).trim()).unwrap();
    assert_eq!(status_json["needsPreview"], json!(false));
}

#[test]
fn fresh_install_library_cannot_be_rolled_back_and_help_writes_nothing() {
    let sandbox = empty_sandbox();
    let root = &sandbox.root;

    let output = run(root, &["--help"]);
    assert!(output.status.success(), "--help：\n{}", stderr(&output));
    assert!(
        !root.join("data").exists(),
        "--help 不得创建 data 目录（help 不产生任何文件）"
    );

    let output = run(root, &["list-agents"]);
    assert!(
        output.status.success(),
        "list-agents：\n{}",
        stderr(&output)
    );
    assert!(root.join("data/library").is_dir());

    let before = full_snapshot(root, &[]);
    let output = run(root, &["migration-rollback", "--yes"]);
    assert!(!output.status.success(), "全新安装的资源库不得可回退");
    assert!(
        stderr(&output).contains("全新安装"),
        "回退拒绝应说明全新安装：\n{}",
        stderr(&output)
    );
    assert_eq!(full_snapshot(root, &[]), before, "回退拒绝不得写入");
}

#[test]
fn hub_only_content_counts_as_legacy_but_dot_entries_do_not() {
    let sandbox = empty_sandbox();
    let root = &sandbox.root;
    isolation_scaffold(root);
    let pdf = root.join("hub/pdf-tools");
    fs::create_dir_all(&pdf).unwrap();
    fs::write(pdf.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    let before = full_snapshot(root, &[]);
    assert_gate_refusal(root, &["list-agents"], &before);

    let sandbox = empty_sandbox();
    let root = &sandbox.root;
    isolation_scaffold(root);
    fs::write(root.join("hub/.DS_Store"), "junk").unwrap();
    let output = run(root, &["list-agents"]);
    assert!(
        output.status.success(),
        "只有点开头条目时不算旧版数据：\n{}",
        stderr(&output)
    );
    assert!(root.join("data/library").is_dir(), "应初始化空资源库");
    let index: Value =
        serde_json::from_str(&fs::read_to_string(root.join("data/library/library.json")).unwrap())
            .unwrap();
    assert_eq!(index["skills"], json!([]));
}
