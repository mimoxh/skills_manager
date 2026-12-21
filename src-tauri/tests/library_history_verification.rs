//! 衔接测试：#12 历史版本中的验证状态应消费 #10 的 verifications.json。
//!
//! 只通过真实程序 CLI/MCP 调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/revision_guard.rs"]
mod revision_guard;

use revision_guard::allow_tampering;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
const NOTE_SKILL_MD: &str = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";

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

fn write_skill(root: &Path, skill_md: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("SKILL.md"), skill_md).unwrap();
}

fn write_hub_skill(iso: &Path, dir_name: &str, skill_md: &str) {
    write_skill(&iso.join("hub").join(dir_name), skill_md);
}

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .entry_output()
        .expect("启动程序失败")
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|e| panic!("{label} stdout 应为 JSON：{e}"))
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools", PDF_SKILL_MD);
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD);
    Fixture { iso, _temp: temp }
}

fn migrate(iso: &Path) {
    let preview_output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm_output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
    let confirm = json_stdout(&confirm_output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn general_revision(iso: &Path, skill: &str) -> String {
    let show = show(iso, skill);
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .next()
        .expect("general 修订")["revision"]
        .as_str()
        .expect("revision")
        .to_string()
}

fn add_second_revision(iso: &Path) -> String {
    let dir = iso.join("inbox/pdf-tools-r1");
    write_skill(
        &dir,
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n第二次入库。\n",
    );
    let arg = dir.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &arg, "--skill", "pdf-tools", "--json"],
            iso,
        )
    });
    let added = json_stdout(&output, "library-add second revision");
    assert_eq!(added["status"], "added");
    added["revision"]
        .as_str()
        .expect("second revision")
        .to_string()
}

fn verify_library_manual(iso: &Path, revision: &str, target: &str, result: &str) -> Value {
    let args = vec![
        "library-verify".to_string(),
        revision.to_string(),
        "--target".to_string(),
        target.to_string(),
        "--manual".to_string(),
        result.to_string(),
        "--json".to_string(),
    ];
    let output = confirm::write(|| run_owned(&args, iso));
    let verified = json_stdout(&output, "library-verify manual");
    assert_eq!(verified["status"], json!(result));
    assert_eq!(verified["method"], "manual");
    verified
}

fn history(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-history", skill, "--json"], iso);
    json_stdout(&output, "library-history")
}

fn history_entry<'a>(history: &'a Value, revision: &str) -> &'a Value {
    history["variants"]
        .as_array()
        .expect("history variants")
        .iter()
        .flat_map(|variant| variant["history"].as_array().expect("history").iter())
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("历史中应有修订 {revision}"))
}

fn assert_target_record(target: &Value, target_key: &str, target_name: &str, status: &str) {
    assert_eq!(target["target"], target_key);
    assert_eq!(target["targetName"], target_name);
    assert_eq!(target["status"], status);
    assert_eq!(target["method"], "manual");
    assert_eq!(target["targetConfigured"], true);
    assert!(
        target["recordedAt"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "recordedAt 应为非空字符串：{target}"
    );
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
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"history-verification-test","version":"0"}}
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

fn mcp_result_json(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 文本结果");
    serde_json::from_str(text).expect("MCP 文本应为 JSON")
}

#[test]
fn history_combines_passed_and_failed_targets_and_mcp_matches_cli() {
    let fix = fixture();
    migrate(&fix.iso);
    let r0 = general_revision(&fix.iso, "pdf-tools");
    let r1 = add_second_revision(&fix.iso);

    let passed = verify_library_manual(&fix.iso, &r0, "cursor", "passed");
    let failed = verify_library_manual(&fix.iso, &r0, "trae", "failed");

    let cli_history = history(&fix.iso, "pdf-tools");
    let r0_entry = history_entry(&cli_history, &r0);
    let verification = &r0_entry["verification"];
    assert_eq!(verification["status"], "passed");
    let targets = verification["targets"]
        .as_array()
        .expect("verification.targets 应为数组");
    assert_eq!(targets.len(), 2, "targets 应按 target 升序列出两项");
    assert_target_record(&targets[0], "cursor", "Cursor", "passed");
    assert_target_record(&targets[1], "trae", "Trae", "failed");
    assert_eq!(targets[0]["recordedAt"], passed["recordedAt"]);
    assert_eq!(targets[1]["recordedAt"], failed["recordedAt"]);

    let r1_entry = history_entry(&cli_history, &r1);
    assert_eq!(
        r1_entry["verification"],
        json!({"status":"unverified"}),
        "无记录修订的 verification 应严格等于未验证对象"
    );

    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool("get_library_skill_history", json!({"name":"pdf-tools"}));
    let mcp_history = mcp_result_json(&response);
    assert_eq!(
        history_entry(&mcp_history, &r0)["verification"],
        r0_entry["verification"],
        "MCP 历史中的 verification 应与 CLI --json 一致"
    );

    let human_output = run(&["library-history", "pdf-tools"], &fix.iso);
    assert!(
        human_output.status.success(),
        "library-history 人类输出应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human = String::from_utf8_lossy(&human_output.stdout);
    let r0_line = human
        .lines()
        .find(|line| line.contains(&r0))
        .unwrap_or_else(|| panic!("人类输出应有 R0 行：\n{human}"));
    assert!(
        r0_line.contains("已验证（Cursor 通过、Trae 未通过）"),
        "R0 行应按 target 升序、用中文状态列出两个目标：{r0_line}"
    );
    let r1_line = human
        .lines()
        .find(|line| line.contains(&r1))
        .unwrap_or_else(|| panic!("人类输出应有 R1 行：\n{human}"));
    assert!(r1_line.contains("未验证"), "R1 行：{r1_line}");
}

#[test]
fn history_is_failed_when_only_failed_records_exist() {
    let fix = fixture();
    migrate(&fix.iso);
    let r0 = general_revision(&fix.iso, "pdf-tools");
    verify_library_manual(&fix.iso, &r0, "trae", "failed");

    let cli_history = history(&fix.iso, "pdf-tools");
    let verification = &history_entry(&cli_history, &r0)["verification"];
    assert_eq!(verification["status"], "failed");
    let targets = verification["targets"]
        .as_array()
        .expect("verification.targets 应为数组");
    assert_eq!(targets.len(), 1);
    assert_target_record(&targets[0], "trae", "Trae", "failed");
}

#[test]
fn tampered_revision_is_not_passed_even_with_passed_record() {
    let fix = fixture();
    migrate(&fix.iso);
    let r0 = general_revision(&fix.iso, "pdf-tools");
    verify_library_manual(&fix.iso, &r0, "cursor", "passed");

    let hex = r0.strip_prefix("sha256:").expect("sha256 修订指纹");
    let content_file = fix
        .iso
        .join("data/library/revisions")
        .join(hex)
        .join("content/SKILL.md");
    allow_tampering(&fix.iso, &content_file);
    fs::write(
        &content_file,
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n被篡改。\n",
    )
    .unwrap();

    let cli_history = history(&fix.iso, "pdf-tools");
    let entry = history_entry(&cli_history, &r0);
    assert_eq!(entry["integrity"], "mismatch");
    let verification = &entry["verification"];
    assert_eq!(
        verification["status"], "unverified",
        "修订不完好时 passed 记录不得让总体状态变为 passed"
    );
    let targets = verification["targets"]
        .as_array()
        .expect("即使修订被篡改，targets 仍应列出原始记录");
    assert_eq!(targets.len(), 1);
    assert_target_record(&targets[0], "cursor", "Cursor", "passed");
}
