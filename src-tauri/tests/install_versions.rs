//! 工单 18：固定版本、更新与回退（T2 CLI 验收）。

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const CACHE_EXCLUDES: [&str; 3] = [
    "data/catalog-index.sqlite",
    "data/catalog-index.sqlite-wal",
    "data/catalog-index.sqlite-shm",
];

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Symlink(String),
}

fn full_snapshot(root: &Path, exclude: &[&str]) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, exclude: &[&str], out: &mut BTreeMap<String, SnapEntry>) {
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
                out.insert(rel, SnapEntry::File(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, exclude, &mut out);
    }
    out
}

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

fn run(args: &[&str], iso: &Path) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.output().expect("启动程序失败")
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

fn write_hub_skill(iso: &Path, dir_name: &str, skill_md: &str, extra: &[(&str, &str)]) {
    let dir = iso.join("hub").join(dir_name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), skill_md).unwrap();
    for (rel, content) in extra {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(
        &iso,
        "pdf-tools",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n",
        &[("scripts/run.txt", "run-script-bytes\n")],
    );

    let mut agents = Vec::new();
    for (target, name, leaf) in [
        ("opencode", "OpenCode", ".config/opencode/skills"),
        ("trae", "Trae", ".trae/skills"),
        ("cursor", "Cursor", ".cursor/skills"),
    ] {
        let skills = iso.join("home").join(leaf);
        agents.push(json!({
            "id": format!("{target}:{}", skills.display()),
            "name": name,
            "type": target,
            "skillsPath": skills.to_string_lossy(),
        }));
    }
    let state = json!({
        "agents": agents,
        "skillTags": { "pdf-tools": ["文档"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    Fixture { iso, _temp: temp }
}

fn migrate(iso: &Path) {
    let preview_output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm_output = run(
        &["migration-confirm", "--preview-id", preview_id, "--json"],
        iso,
    );
    assert_eq!(
        json_stdout(&confirm_output, "migration-confirm")["status"],
        "migrated"
    );
}

fn general_revision(iso: &Path, skill: &str) -> String {
    let output = run(&["library-show", skill, "--json"], iso);
    let show = json_stdout(&output, "library-show");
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

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

fn verify_revision(iso: &Path, revision: &str, target: &str) {
    let args = vec![
        "library-verify",
        revision,
        "--target",
        target,
        "--manual",
        "passed",
        "--json",
    ];
    let output = run(&args, iso);
    assert_eq!(json_stdout(&output, "library-verify")["status"], "passed");
}

fn install_confirmed(iso: &Path, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, "library-install preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    args.insert(args.len() - 1, "--preview-id".to_string());
    args.insert(args.len() - 1, preview_id);
    let confirm_output = run_owned(&args, iso);
    json_stdout(&confirm_output, "library-install confirm")
}

fn make_r2(iso: &Path, r1: &str, verify_targets: &[&str]) -> String {
    let create_output = run(&["draft-create", "--from", r1, "--json"], iso);
    let created = json_stdout(&create_output, "draft-create");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = draft_path.join("SKILL.md");
    let text = fs::read_to_string(&skill_md)
        .unwrap()
        .replace("version: \"1.2.0\"", "version: \"1.3.0\"")
        + "\nR2-MARKER\n";
    fs::write(&skill_md, text).unwrap();
    fs::write(draft_path.join("notes.txt"), "notes-r2\n").unwrap();
    fs::remove_file(draft_path.join("scripts/run.txt")).unwrap();
    for target in verify_targets {
        let args = vec![
            "draft-verify",
            &draft_id,
            "--target",
            target,
            "--manual",
            "passed",
            "--json",
        ];
        let output = run(&args, iso);
        assert_eq!(json_stdout(&output, "draft-verify")["status"], "passed");
    }
    let promote_output = run(
        &["draft-promote", &draft_id, "--variant", "general", "--json"],
        iso,
    );
    let promoted = json_stdout(&promote_output, "draft-promote");
    assert_eq!(promoted["status"], "added");
    promoted["revision"]
        .as_str()
        .expect("R2 revision")
        .to_string()
}

fn item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少项 {id}：{preview}"))
}

fn confirm_args(mut args: Vec<String>, preview_id: &str) -> Vec<String> {
    let json_position = args.len() - 1;
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    args
}

fn install_record<'a>(listing: &'a Value, target: &str) -> &'a Value {
    listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == target)
        .unwrap_or_else(|| panic!("缺少 {target} 安装记录：{listing}"))
}

fn update_suggestion<'a>(listing: &'a Value, target: &str) -> Option<&'a Value> {
    listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions")
        .iter()
        .find(|suggestion| suggestion["target"] == target)
}

fn list_installs(iso: &Path) -> Value {
    let output = run(&["library-installs", "--json"], iso);
    json_stdout(&output, "library-installs")
}

fn assert_points_to_revision(iso: &Path, path: &Path, revision: &str) {
    let content = iso
        .join("data/library/revisions")
        .join(revision_hex(revision))
        .join("content");
    let meta = fs::symlink_metadata(path).expect("安装路径应存在");
    if meta.file_type().is_symlink() {
        assert_eq!(
            fs::canonicalize(path).expect("安装路径应可规范化"),
            fs::canonicalize(&content).expect("修订内容应可规范化"),
            "{} 应指向 {revision}",
            path.display()
        );
    } else {
        assert_eq!(
            full_snapshot(path, &[]),
            full_snapshot(&content, &[]),
            "{} 内容应等于 {revision}",
            path.display()
        );
    }
}

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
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
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"install-versions-test","version":"0"}}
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

fn pin_current_confirmed(iso: &Path, target: &str) -> Value {
    let args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        target.to_string(),
        "--json".to_string(),
    ];
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, "library-pin preview");
    let preview_id = preview["previewId"].as_str().expect("pin previewId");
    let confirm_output = run_owned(&confirm_args(args, preview_id), iso);
    json_stdout(&confirm_output, "library-pin confirm")
}

#[test]
fn pinned_and_following_installs_only_following_is_batch_updated() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae"] {
        verify_revision(&fix.iso, &r1, target);
    }

    let installed = install_confirmed(&fix.iso, &["opencode", "trae"]);
    assert_eq!(installed["executed"], true);
    for target in ["opencode", "trae"] {
        let entry = item(&installed, &format!("pdf-tools@{target}"));
        assert_eq!(entry["result"], "succeeded", "{target} 安装结果");
        assert_eq!(entry["status"], "installed", "{target} 安装状态");
    }

    let trae_path = fix.iso.join("home/.trae/skills/pdf-tools");
    let trae_link_before = fs::symlink_metadata(&trae_path)
        .expect("trae 安装路径")
        .file_type()
        .is_symlink()
        .then(|| fs::read_link(&trae_path).unwrap());
    let trae_content_before = full_snapshot(&trae_path, &[]);

    let pin_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let before_pin_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let pin_preview_output = run_owned(&pin_args, &fix.iso);
    let pin_preview = json_stdout(&pin_preview_output, "library-pin preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_pin_preview,
        "固定预览不得写入隔离根"
    );
    assert_eq!(pin_preview["operation"], "pin");
    assert_eq!(pin_preview["executed"], false);
    let pin_preview_id = pin_preview["previewId"].as_str().expect("pin previewId");
    assert!(
        pin_preview_id.starts_with("vp-"),
        "固定 previewId 应以 vp- 开头"
    );
    let pin_item = item(&pin_preview, "pdf-tools@trae");
    assert_eq!(pin_item["action"], "pin");
    assert_eq!(pin_item["status"], "ready");
    assert_eq!(pin_item["selectable"], true);
    assert_eq!(pin_item["defaultSelected"], true);
    assert_eq!(pin_item["revision"], json!(r1));
    assert_eq!(pin_item["fromRevision"], json!(r1));

    let pin_confirm_output = run_owned(&confirm_args(pin_args, pin_preview_id), &fix.iso);
    let pin_confirmed = json_stdout(&pin_confirm_output, "library-pin confirm");
    let pinned_item = item(&pin_confirmed, "pdf-tools@trae");
    assert_eq!(pinned_item["result"], "succeeded");
    assert_eq!(pinned_item["status"], "pinned");

    let listing_after_pin = list_installs(&fix.iso);
    let trae_record = install_record(&listing_after_pin, "trae");
    assert_eq!(trae_record["mode"], "pinned");
    assert_eq!(trae_record["revision"], json!(r1));
    let opencode_record = install_record(&listing_after_pin, "opencode");
    assert_eq!(opencode_record["mode"], "follow");
    assert_eq!(opencode_record["revision"], json!(r1));
    if let Some(before) = trae_link_before {
        assert_eq!(
            fs::read_link(&trae_path).expect("trae 固定后仍应是链接"),
            before,
            "固定不得改变 trae 链接目标"
        );
    }
    assert_eq!(
        full_snapshot(&trae_path, &[]),
        trae_content_before,
        "固定不得改变 trae 内容"
    );

    let r2 = make_r2(&fix.iso, &r1, &["opencode", "trae"]);
    assert_ne!(r1, r2);
    let recommend_output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--variant",
            "general",
            "--revision",
            &r2,
            "--json",
        ],
        &fix.iso,
    );
    json_stdout(&recommend_output, "library-recommend R2");
    for target in ["opencode", "trae"] {
        verify_revision(&fix.iso, &r2, target);
    }

    let update_args = vec!["library-update".to_string(), "--json".to_string()];
    let before_update_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let update_preview_output = run_owned(&update_args, &fix.iso);
    let update_preview = json_stdout(&update_preview_output, "library-update preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_update_preview,
        "批量更新预览不得写入隔离根"
    );
    assert_eq!(update_preview["operation"], "update");
    assert_eq!(update_preview["executed"], false);
    let update_preview_id = update_preview["previewId"]
        .as_str()
        .expect("update previewId");
    assert!(
        update_preview_id.starts_with("vp-"),
        "更新 previewId 应以 vp- 开头"
    );
    let update_opencode = item(&update_preview, "pdf-tools@opencode");
    assert_eq!(update_opencode["action"], "update");
    assert_eq!(update_opencode["status"], "ready");
    assert_eq!(update_opencode["defaultSelected"], true);
    assert_eq!(update_opencode["fromRevision"], json!(r1));
    assert_eq!(update_opencode["revision"], json!(r2));
    let update_trae = item(&update_preview, "pdf-tools@trae");
    assert_eq!(update_trae["action"], "keep");
    assert_eq!(update_trae["selectable"], false);
    assert_eq!(update_trae["defaultSelected"], false);
    let keep_reason = update_trae["reason"].as_str().expect("固定项跳过原因");
    assert!(
        keep_reason.contains("已固定"),
        "固定项原因应说明已固定：{keep_reason}"
    );
    assert!(
        keep_reason.contains("批量更新跳过"),
        "固定项原因应说明批量更新跳过：{keep_reason}"
    );

    let distribute_args = vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let distribute_preview_output = run_owned(&distribute_args, &fix.iso);
    let distribute_preview = json_stdout(&distribute_preview_output, "library-distribute preview");
    let distribute_trae = item(&distribute_preview, "pdf-tools@trae");
    assert_eq!(distribute_trae["action"], "keep");
    assert!(
        distribute_trae["reason"]
            .as_str()
            .expect("分发固定项原因")
            .contains("已固定"),
        "分发预览固定项原因：{distribute_trae}"
    );

    let update_confirm_output = run_owned(&confirm_args(update_args, update_preview_id), &fix.iso);
    let update_confirmed = json_stdout(&update_confirm_output, "library-update confirm");
    assert_eq!(update_confirmed["executed"], true);
    let confirmed_opencode = item(&update_confirmed, "pdf-tools@opencode");
    assert_eq!(confirmed_opencode["result"], "succeeded");
    assert_eq!(confirmed_opencode["status"], "updated");
    let confirmed_trae = item(&update_confirmed, "pdf-tools@trae");
    assert_eq!(confirmed_trae["result"], "skipped");
    assert_eq!(
        update_confirmed["summary"],
        json!({"succeeded":1,"skipped":1,"failed":0})
    );

    let opencode_path = fix.iso.join("home/.config/opencode/skills/pdf-tools");
    assert_points_to_revision(&fix.iso, &opencode_path, &r2);
    assert_points_to_revision(&fix.iso, &trae_path, &r1);
    let final_listing = list_installs(&fix.iso);
    let final_opencode = install_record(&final_listing, "opencode");
    assert_eq!(final_opencode["revision"], json!(r2));
    assert_eq!(final_opencode["mode"], "follow");
    let final_trae = install_record(&final_listing, "trae");
    assert_eq!(final_trae["revision"], json!(r1));
    assert_eq!(final_trae["mode"], "pinned");
}

#[test]
fn follow_install_gets_update_suggestion_and_pinned_does_not() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_confirmed(&fix.iso, &["opencode", "trae", "cursor"]);
    assert_eq!(installed["executed"], true);
    let pinned = pin_current_confirmed(&fix.iso, "trae");
    assert_eq!(item(&pinned, "pdf-tools@trae")["result"], "succeeded");

    let initial_listing = list_installs(&fix.iso);
    assert_eq!(
        initial_listing["updateSuggestions"],
        json!([]),
        "推荐未变化时更新建议应为空数组"
    );

    let r2 = make_r2(&fix.iso, &r1, &["opencode", "trae"]);
    let recommend_output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--variant",
            "general",
            "--revision",
            &r2,
            "--json",
        ],
        &fix.iso,
    );
    json_stdout(&recommend_output, "library-recommend R2");

    let before_readonly = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let listing = list_installs(&fix.iso);
    let suggestions = listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions");
    assert_eq!(suggestions.len(), 2, "更新建议数量：{listing}");
    let opencode = update_suggestion(&listing, "opencode").expect("opencode 更新建议");
    assert_eq!(opencode["version"], "1.3.0");
    assert_eq!(opencode["revision"], json!(r2));
    assert_eq!(opencode["fromRevision"], json!(r1));
    assert_eq!(opencode["fromVersion"], "1.2.0");
    assert_eq!(opencode["status"], "ready");
    assert!(
        opencode.get("reason").is_none(),
        "ready 更新建议不应有 reason：{opencode}"
    );
    let cursor = update_suggestion(&listing, "cursor").expect("cursor 更新建议");
    assert_eq!(cursor["status"], "blocked");
    assert_eq!(cursor["revision"], json!(r2));
    assert!(
        cursor["reason"]
            .as_str()
            .expect("cursor 更新建议原因")
            .contains("未通过"),
        "cursor 更新建议：{cursor}"
    );
    assert!(
        update_suggestion(&listing, "trae").is_none(),
        "pinned 记录不应有更新建议：{listing}"
    );
    let trae = install_record(&listing, "trae");
    assert_eq!(trae["mode"], "pinned");
    for record in listing["installs"].as_array().expect("installs") {
        assert!(
            record.get("updateSuggestion").is_none(),
            "记录视图上不应有 updateSuggestion：{record}"
        );
    }

    let human_output = run(&["library-installs"], &fix.iso);
    assert!(
        human_output.status.success(),
        "library-installs 人类输出失败：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(
        human.contains("更新建议（共 2 条）"),
        "人类输出缺少更新建议汇总：{human}"
    );
    assert!(human.contains("固定"), "人类输出缺少固定模式：{human}");

    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool("list_library_installs", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_listing = mcp_result_json(&response);
    drop(mcp);
    assert_eq!(mcp_listing, listing, "MCP 列表应与 CLI JSON 相同");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_readonly,
        "读取更新建议、人类输出与 MCP 不得写入隔离根"
    );
}
