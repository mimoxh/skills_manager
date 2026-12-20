//! 工单 11：草稿命令在迁移前必须被统一门禁拒绝。

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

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
    File(Vec<u8>),
    Symlink(String),
}

fn full_snapshot(root: &Path) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, SnapEntry>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if meta.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, out);
            } else if meta.is_file() {
                out.insert(rel, SnapEntry::File(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
        .output()
        .expect("启动程序失败")
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

struct McpSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 MCP 失败");
        let stdin = child.stdin.take().expect("MCP stdin");
        let stdout = BufReader::new(child.stdout.take().expect("MCP stdout"));
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        session.call(json!({
            "jsonrpc":"2.0",
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"draft-guard-test","version":"0"}}
        }));
        session
    }

    fn call(&mut self, mut request: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        request["jsonrpc"] = json!("2.0");
        request["id"] = json!(id);
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.call(json!({
            "method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }))
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn draft_commands_refuse_before_migration_without_writes() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let hub_skill = iso.join("hub/pdf-tools");
    fs::create_dir_all(&hub_skill).unwrap();
    fs::write(
        hub_skill.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\n---\n\n正文。\n",
    )
    .unwrap();
    let codex_skills = iso.join("home/.codex/skills");
    fs::create_dir_all(&codex_skills).unwrap();
    let state = json!({
        "agents": [{
            "id": format!("codex:{}", codex_skills.display()),
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }]
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();

    let inbox = iso.join("inbox/import-me");
    fs::create_dir_all(&inbox).unwrap();
    fs::write(
        inbox.join("SKILL.md"),
        "---\nname: import-me\ndescription: 导入\n---\n\n内容。\n",
    )
    .unwrap();
    let before = full_snapshot(&iso);

    let zero_revision = format!("sha256:{}", "0".repeat(64));
    let inbox_text = inbox.to_string_lossy().to_string();
    let cases: Vec<Vec<String>> = vec![
        vec!["draft-list".to_string()],
        vec!["draft-list".to_string(), "--json".to_string()],
        vec![
            "draft-create".to_string(),
            "--from".to_string(),
            zero_revision,
        ],
        vec!["draft-import".to_string(), inbox_text],
        vec!["draft-show".to_string(), "000000000000".to_string()],
        vec![
            "draft-verify".to_string(),
            "000000000000".to_string(),
            "--target".to_string(),
            "codex".to_string(),
        ],
        vec!["draft-promote".to_string(), "000000000000".to_string()],
    ];
    for args in cases {
        let output = run_owned(&args, &iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{} 应退出 1：{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("请先完成迁移"),
            "{} 应包含迁移提示：{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let mut mcp = McpSession::start(&iso);
    let response = mcp.call_tool("list_drafts", json!({}));
    drop(mcp);
    assert_eq!(response["result"]["isError"], json!(true), "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 错误文本");
    assert!(text.contains("请先完成迁移"), "{text}");

    assert_eq!(
        full_snapshot(&iso),
        before,
        "迁移前草稿命令不得写入任何内容"
    );
    assert!(!iso.join("data/library").exists(), "不得创建 data/library");
    assert!(!iso.join("data/drafts").exists(), "不得创建 data/drafts");
}
