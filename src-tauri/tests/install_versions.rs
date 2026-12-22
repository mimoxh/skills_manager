//! 工单 18：固定版本、更新与回退（T2 CLI 验收）。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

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
    command.entry_output().expect("启动程序失败")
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
    let confirm_output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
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
    let output = confirm::write(|| run(&args, iso));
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
    let confirm_output = confirm::write(|| run_owned(&args, iso));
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
    let promote_output = confirm::write(|| {
        run(
            &["draft-promote", &draft_id, "--variant", "general", "--json"],
            iso,
        )
    });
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

fn confirm_json_command(args: Vec<String>, iso: &Path, label: &str) -> Value {
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, &format!("{label} preview"));
    let preview_id = preview["previewId"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} 预览应含 previewId"));
    let confirm_output = confirm::write(|| run_owned(&confirm_args(args, preview_id), iso));
    json_stdout(&confirm_output, &format!("{label} confirm"))
}

fn pin_current_confirmed(iso: &Path, target: &str) -> Value {
    confirm_json_command(
        vec![
            "library-pin".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            target.to_string(),
            "--json".to_string(),
        ],
        iso,
        "library-pin",
    )
}

fn update_confirmed(iso: &Path, targets: &[&str]) -> Value {
    let mut args = vec!["library-update".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    confirm_json_command(args, iso, "library-update")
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

    let pin_confirm_output =
        confirm::write(|| run_owned(&confirm_args(pin_args, &pin_preview_id), &fix.iso));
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
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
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

    let update_confirm_output =
        confirm::write(|| run_owned(&confirm_args(update_args, update_preview_id), &fix.iso));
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
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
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

#[test]
fn rollback_to_older_version_pins_the_install() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_confirmed(&fix.iso, &["opencode", "trae"]);
    assert_eq!(installed["executed"], true);
    let r2 = make_r2(&fix.iso, &r1, &["opencode", "trae"]);
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&recommend_output, "library-recommend R2");
    let updated = update_confirmed(&fix.iso, &[]);
    for target in ["opencode", "trae"] {
        let entry = item(&updated, &format!("pdf-tools@{target}"));
        assert_eq!(entry["result"], "succeeded");
        assert_eq!(entry["status"], "updated");
    }

    let missing_version_args = vec![
        "library-rollback".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let before_missing = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let missing_version_output = run_owned(&missing_version_args, &fix.iso);
    assert!(
        !missing_version_output.status.success(),
        "不给版本的 rollback 应失败"
    );
    assert!(
        String::from_utf8_lossy(&missing_version_output.stderr).contains("--version"),
        "缺少版本错误应提到 --version：{}",
        String::from_utf8_lossy(&missing_version_output.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_missing,
        "缺少版本的 rollback 不得写入"
    );

    let same_args = vec![
        "library-rollback".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--version".to_string(),
        "1.3.0".to_string(),
        "--json".to_string(),
    ];
    let same_output = run_owned(&same_args, &fix.iso);
    let same_preview = json_stdout(&same_output, "rollback same-version preview");
    let same_item = item(&same_preview, "pdf-tools@trae");
    assert_eq!(same_item["status"], "blocked");
    assert_eq!(same_item["selectable"], false);
    assert!(
        same_item["reason"]
            .as_str()
            .expect("同版本回退原因")
            .contains("无需回退"),
        "同版本回退项：{same_item}"
    );

    let rollback_args = vec![
        "library-rollback".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--version".to_string(),
        "1.2.0".to_string(),
        "--json".to_string(),
    ];
    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let rollback_preview_output = run_owned(&rollback_args, &fix.iso);
    let rollback_preview = json_stdout(&rollback_preview_output, "rollback preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "回退预览不得写入"
    );
    let rollback_item = item(&rollback_preview, "pdf-tools@trae");
    assert_eq!(rollback_item["action"], "rollback");
    assert_eq!(rollback_item["status"], "ready");
    assert_eq!(rollback_item["defaultSelected"], true);
    assert_eq!(rollback_item["fromRevision"], json!(r2));
    assert_eq!(rollback_item["revision"], json!(r1));
    assert_eq!(rollback_item["method"], "link");
    assert!(
        rollback_item["diff"]["added"]
            .as_array()
            .expect("diff.added")
            .iter()
            .any(|path| path == "scripts/run.txt"),
        "rollback diff：{rollback_item}"
    );
    assert!(
        rollback_item["diff"]["removed"]
            .as_array()
            .expect("diff.removed")
            .iter()
            .any(|path| path == "notes.txt"),
        "rollback diff：{rollback_item}"
    );
    assert!(
        rollback_item["diff"]["modified"]
            .as_array()
            .expect("diff.modified")
            .iter()
            .any(|path| path == "SKILL.md"),
        "rollback diff：{rollback_item}"
    );

    let rollback_preview_id = rollback_preview["previewId"]
        .as_str()
        .expect("rollback previewId");
    let rollback_confirm_output = confirm::write(|| {
        run_owned(
            &confirm_args(rollback_args.clone(), rollback_preview_id),
            &fix.iso,
        )
    });
    let rollback_confirmed = json_stdout(&rollback_confirm_output, "rollback confirm");
    let confirmed_trae = item(&rollback_confirmed, "pdf-tools@trae");
    assert_eq!(confirmed_trae["result"], "succeeded");
    assert_eq!(confirmed_trae["status"], "rolledBack");
    let trae_path = fix.iso.join("home/.trae/skills/pdf-tools");
    let opencode_path = fix.iso.join("home/.config/opencode/skills/pdf-tools");
    assert_points_to_revision(&fix.iso, &trae_path, &r1);
    assert_points_to_revision(&fix.iso, &opencode_path, &r2);
    let listing_after_rollback = list_installs(&fix.iso);
    let trae_record = install_record(&listing_after_rollback, "trae");
    assert_eq!(trae_record["revision"], json!(r1));
    assert_eq!(trae_record["version"], "1.2.0");
    assert_eq!(trae_record["mode"], "pinned");
    let opencode_record = install_record(&listing_after_rollback, "opencode");
    assert_eq!(opencode_record["revision"], json!(r2));
    assert_eq!(opencode_record["mode"], "follow");

    let update_preview_output = run(&["library-update", "--json"], &fix.iso);
    let update_preview = json_stdout(&update_preview_output, "update after rollback preview");
    let update_trae = item(&update_preview, "pdf-tools@trae");
    assert_eq!(update_trae["action"], "keep");
    assert_eq!(update_trae["selectable"], false);
    assert!(
        update_trae["reason"]
            .as_str()
            .expect("固定项原因")
            .contains("已固定在 1.2.0"),
        "固定项：{update_trae}"
    );

    let opencode_rollback = confirm_json_command(
        vec![
            "library-rollback".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "opencode".to_string(),
            "--version".to_string(),
            "1.2.0".to_string(),
            "--json".to_string(),
        ],
        &fix.iso,
        "opencode rollback",
    );
    assert_eq!(
        item(&opencode_rollback, "pdf-tools@opencode")["result"],
        "succeeded"
    );

    let newer_args = vec![
        "library-rollback".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--version".to_string(),
        "1.3.0".to_string(),
        "--json".to_string(),
    ];
    let before_newer = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let newer_output = run_owned(&newer_args, &fix.iso);
    let newer_preview = json_stdout(&newer_output, "rollback newer preview");
    let newer_item = item(&newer_preview, "pdf-tools@opencode");
    assert_eq!(newer_item["status"], "blocked");
    assert!(
        newer_item["reason"]
            .as_str()
            .expect("向新版本回退原因")
            .contains("回退只能回到旧版本"),
        "向新版本回退项：{newer_item}"
    );
    let newer_preview_id = newer_preview["previewId"]
        .as_str()
        .expect("newer rollback previewId");
    let mut newer_confirm_args = confirm_args(newer_args, newer_preview_id);
    let json_position = newer_confirm_args.len() - 1;
    newer_confirm_args.insert(json_position, "--select".to_string());
    newer_confirm_args.insert(json_position + 1, "pdf-tools@opencode".to_string());
    let newer_confirm_output = run_owned(&newer_confirm_args, &fix.iso);
    assert!(
        !newer_confirm_output.status.success(),
        "选择不可执行回退项应失败：{}",
        String::from_utf8_lossy(&newer_confirm_output.stdout)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_newer,
        "不可执行回退确认不得写入"
    );
}

#[test]
fn unpin_restores_follow_and_update_suggestion() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &r1, "trae");
    let installed = install_confirmed(&fix.iso, &["trae"]);
    assert_eq!(item(&installed, "pdf-tools@trae")["result"], "succeeded");
    let pinned = pin_current_confirmed(&fix.iso, "trae");
    assert_eq!(item(&pinned, "pdf-tools@trae")["result"], "succeeded");

    let r2 = make_r2(&fix.iso, &r1, &["trae"]);
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&recommend_output, "library-recommend R2");
    let listing_before_unpin = list_installs(&fix.iso);
    assert!(
        update_suggestion(&listing_before_unpin, "trae").is_none(),
        "固定时不应有 trae 更新建议：{listing_before_unpin}"
    );

    let unpin_args = vec![
        "library-unpin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let unpin_preview_output = run_owned(&unpin_args, &fix.iso);
    let unpin_preview = json_stdout(&unpin_preview_output, "library-unpin preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "取消固定预览不得写入"
    );
    let unpin_item = item(&unpin_preview, "pdf-tools@trae");
    assert_eq!(unpin_item["action"], "unpin");
    assert_eq!(unpin_item["status"], "ready");
    assert_eq!(unpin_item["defaultSelected"], true);
    assert!(
        unpin_item["cause"]
            .as_str()
            .expect("取消固定 cause")
            .contains("推荐版本为 1.3.0"),
        "取消固定 cause：{unpin_item}"
    );

    let unpin_preview_id = unpin_preview["previewId"]
        .as_str()
        .expect("unpin previewId");
    let home_before_confirm = full_snapshot(&fix.iso.join("home"), &[]);
    let unpin_confirm_output = confirm::write(|| {
        run_owned(
            &confirm_args(unpin_args.clone(), unpin_preview_id),
            &fix.iso,
        )
    });
    let unpin_confirmed = json_stdout(&unpin_confirm_output, "library-unpin confirm");
    let confirmed = item(&unpin_confirmed, "pdf-tools@trae");
    assert_eq!(confirmed["result"], "succeeded");
    assert_eq!(confirmed["status"], "unpinned");
    assert_eq!(
        full_snapshot(&fix.iso.join("home"), &[]),
        home_before_confirm,
        "取消固定确认不得改动 Harness 内容"
    );

    let listing_after_unpin = list_installs(&fix.iso);
    let record = install_record(&listing_after_unpin, "trae");
    assert_eq!(record["mode"], "follow");
    assert_eq!(record["revision"], json!(r1));
    let suggestion = update_suggestion(&listing_after_unpin, "trae").expect("trae 更新建议");
    assert_eq!(suggestion["status"], "ready");
    assert_eq!(suggestion["revision"], json!(r2));

    let update_preview_output = run(&["library-update", "--json"], &fix.iso);
    let update_preview = json_stdout(&update_preview_output, "update after unpin preview");
    let update_trae = item(&update_preview, "pdf-tools@trae");
    assert_eq!(update_trae["action"], "update");
    assert_eq!(update_trae["status"], "ready");

    let second_output = run_owned(&unpin_args, &fix.iso);
    let second_preview = json_stdout(&second_output, "second library-unpin preview");
    let second_item = item(&second_preview, "pdf-tools@trae");
    assert_eq!(second_item["selectable"], false);
    assert!(
        second_item["reason"]
            .as_str()
            .expect("重复取消固定原因")
            .contains("未固定"),
        "重复取消固定项：{second_item}"
    );

    let mut version_args = unpin_args;
    version_args.insert(version_args.len() - 1, "--version".to_string());
    version_args.insert(version_args.len() - 1, "1.2.0".to_string());
    let version_output = run_owned(&version_args, &fix.iso);
    assert!(
        !version_output.status.success(),
        "library-unpin 不应接受 --version：{}",
        String::from_utf8_lossy(&version_output.stdout)
    );
}

#[test]
fn pin_to_any_verified_version_and_refuse_unverified() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_confirmed(&fix.iso, &["opencode", "trae", "cursor"]);
    assert_eq!(installed["executed"], true);
    let r2 = make_r2(&fix.iso, &r1, &["opencode", "trae"]);
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&recommend_output, "library-recommend R2");
    let updated = update_confirmed(&fix.iso, &["opencode", "trae"]);
    for target in ["opencode", "trae"] {
        let entry = item(&updated, &format!("pdf-tools@{target}"));
        assert_eq!(entry["result"], "succeeded");
        assert_eq!(entry["status"], "updated");
    }

    let pin_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--version".to_string(),
        "1.2.0".to_string(),
        "--json".to_string(),
    ];
    let before_pin_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let pin_preview_output = run_owned(&pin_args, &fix.iso);
    let pin_preview = json_stdout(&pin_preview_output, "pin to 1.2.0 preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_pin_preview,
        "固定预览不得写入"
    );
    let pin_item = item(&pin_preview, "pdf-tools@trae");
    assert_eq!(pin_item["action"], "pin");
    assert_eq!(pin_item["status"], "ready");
    assert_eq!(pin_item["fromRevision"], json!(r2));
    assert_eq!(pin_item["revision"], json!(r1));
    assert_eq!(pin_item["method"], "link");
    assert!(
        pin_item["diff"]["added"]
            .as_array()
            .expect("diff.added")
            .len()
            + pin_item["diff"]["removed"]
                .as_array()
                .expect("diff.removed")
                .len()
            + pin_item["diff"]["modified"]
                .as_array()
                .expect("diff.modified")
                .len()
            > 0,
        "固定切换版本应有非空 diff：{pin_item}"
    );
    let pin_preview_id = pin_preview["previewId"]
        .as_str()
        .expect("pin to 1.2.0 previewId");
    let pin_confirm_output =
        confirm::write(|| run_owned(&confirm_args(pin_args, pin_preview_id), &fix.iso));
    let pin_confirmed = json_stdout(&pin_confirm_output, "pin to 1.2.0 confirm");
    assert_eq!(item(&pin_confirmed, "pdf-tools@trae")["status"], "pinned");
    let trae_path = fix.iso.join("home/.trae/skills/pdf-tools");
    assert_points_to_revision(&fix.iso, &trae_path, &r1);
    let listing_after_pin = list_installs(&fix.iso);
    let trae_record = install_record(&listing_after_pin, "trae");
    assert_eq!(trae_record["revision"], json!(r1));
    assert_eq!(trae_record["version"], "1.2.0");
    assert_eq!(trae_record["mode"], "pinned");

    let cursor_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--version".to_string(),
        "1.3.0".to_string(),
        "--json".to_string(),
    ];
    let before_cursor = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let cursor_output = run_owned(&cursor_args, &fix.iso);
    let cursor_preview = json_stdout(&cursor_output, "pin unverified cursor preview");
    let cursor_item = item(&cursor_preview, "pdf-tools@cursor");
    assert_eq!(cursor_item["status"], "blocked");
    assert_eq!(cursor_item["selectable"], false);
    let cursor_reason = cursor_item["reason"].as_str().expect("cursor 固定原因");
    assert!(
        cursor_reason.contains("未通过"),
        "未验证固定原因应说明未通过：{cursor_item}"
    );
    assert!(
        cursor_reason.contains("不能固定"),
        "未验证固定原因应说明不能固定：{cursor_item}"
    );
    let cursor_preview_id = cursor_preview["previewId"]
        .as_str()
        .expect("cursor pin previewId");
    let mut cursor_confirm_args = confirm_args(cursor_args, cursor_preview_id);
    let json_position = cursor_confirm_args.len() - 1;
    cursor_confirm_args.insert(json_position, "--select".to_string());
    cursor_confirm_args.insert(json_position + 1, "pdf-tools@cursor".to_string());
    let cursor_confirm_output = run_owned(&cursor_confirm_args, &fix.iso);
    assert!(
        !cursor_confirm_output.status.success(),
        "选择未验证固定项应失败：{}",
        String::from_utf8_lossy(&cursor_confirm_output.stdout)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_cursor,
        "未验证固定确认不得写入"
    );
    let listing_after_cursor = list_installs(&fix.iso);
    let cursor_record = install_record(&listing_after_cursor, "cursor");
    assert_eq!(cursor_record["revision"], json!(r1));
    assert_eq!(cursor_record["mode"], "follow");

    let create_output = run(&["draft-create", "--from", &r1, "--json"], &fix.iso);
    let created = json_stdout(&create_output, "draft-create same-version");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = draft_path.join("SKILL.md");
    let text = fs::read_to_string(&skill_md).unwrap() + "\n同版本另一修订\n";
    fs::write(&skill_md, text).unwrap();
    let verify_output = run(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "opencode",
            "--manual",
            "passed",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(
        json_stdout(&verify_output, "draft-verify same-version")["status"],
        "passed"
    );
    let promote_output = confirm::write(|| {
        run(
            &["draft-promote", &draft_id, "--variant", "general", "--json"],
            &fix.iso,
        )
    });
    let promoted = json_stdout(&promote_output, "draft-promote same-version");
    let r1b = promoted["revision"]
        .as_str()
        .expect("same-version revision")
        .to_string();
    assert_ne!(r1b, r1, "同版本第二修订应有不同指纹");

    let multi_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--version".to_string(),
        "1.2.0".to_string(),
        "--json".to_string(),
    ];
    let multi_output = run_owned(&multi_args, &fix.iso);
    let multi_preview = json_stdout(&multi_output, "pin multi-revision preview");
    let multi_item = item(&multi_preview, "pdf-tools@opencode");
    assert_eq!(multi_item["status"], "blocked");
    assert!(
        multi_item["reason"]
            .as_str()
            .expect("多个修订原因")
            .contains("多个修订"),
        "多个修订项：{multi_item}"
    );

    let revision_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--revision".to_string(),
        r1b.clone(),
        "--json".to_string(),
    ];
    let revision_output = run_owned(&revision_args, &fix.iso);
    let revision_preview = json_stdout(&revision_output, "pin explicit revision preview");
    let revision_item = item(&revision_preview, "pdf-tools@opencode");
    assert_eq!(revision_item["status"], "ready");
    assert_eq!(revision_item["revision"], json!(r1b));

    let missing_version_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--version".to_string(),
        "9.9.9".to_string(),
        "--json".to_string(),
    ];
    let missing_version_output = run_owned(&missing_version_args, &fix.iso);
    let missing_version_preview =
        json_stdout(&missing_version_output, "pin missing version preview");
    assert_eq!(
        item(&missing_version_preview, "pdf-tools@opencode")["status"],
        "blocked"
    );

    let zero_revision = format!("sha256:{}", "0".repeat(64));
    let missing_revision_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--revision".to_string(),
        zero_revision,
        "--json".to_string(),
    ];
    let missing_revision_output = run_owned(&missing_revision_args, &fix.iso);
    let missing_revision_preview =
        json_stdout(&missing_revision_output, "pin missing revision preview");
    let missing_revision_item = item(&missing_revision_preview, "pdf-tools@opencode");
    assert_eq!(missing_revision_item["status"], "blocked");
    assert!(
        missing_revision_item["reason"]
            .as_str()
            .expect("缺失修订原因")
            .contains("没有修订"),
        "缺失修订项：{missing_revision_item}"
    );

    let both_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--version".to_string(),
        "1.2.0".to_string(),
        "--revision".to_string(),
        r1.clone(),
        "--json".to_string(),
    ];
    let both_output = run_owned(&both_args, &fix.iso);
    assert!(
        !both_output.status.success(),
        "--version 与 --revision 同给应失败：{}",
        String::from_utf8_lossy(&both_output.stdout)
    );
}

#[cfg(unix)]
fn run_owned_with_fail_point(args: &[String], iso: &Path, fail_point: &str) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut command = Command::new(BIN);
    command
        .args(&refs)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", fail_point)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.entry_output().expect("启动程序失败")
}

#[cfg(unix)]
fn install_confirmed_with_fail_point(iso: &Path, targets: &[&str], fail_point: &str) -> Value {
    let mut args = vec!["library-install".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned_with_fail_point(&args, iso, fail_point);
    let preview = json_stdout(&preview_output, "library-install fail-point preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    let confirm_args = confirm_args(args, &preview_id);
    let confirm_output =
        confirm::write(|| run_owned_with_fail_point(&confirm_args, iso, fail_point));
    json_stdout(&confirm_output, "library-install fail-point confirm")
}

#[cfg(unix)]
fn assert_no_manager_temp_entries(root: &Path) {
    fn walk(dir: &Path, leftovers: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(".skills-manager-") {
                leftovers.push(entry.path().display().to_string());
            }
            let meta = fs::symlink_metadata(entry.path()).unwrap();
            if meta.is_dir() && !meta.file_type().is_symlink() {
                walk(&entry.path(), leftovers);
            }
        }
    }
    let mut leftovers = Vec::new();
    walk(root, &mut leftovers);
    assert!(leftovers.is_empty(), "不应留下临时项：{leftovers:?}");
}

#[cfg(unix)]
#[test]
fn update_failure_restores_previous_link_and_copy_installs() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let copy_installed =
        install_confirmed_with_fail_point(&fix.iso, &["opencode"], "distribution:link");
    assert_eq!(
        item(&copy_installed, "pdf-tools@opencode")["method"],
        "copy"
    );
    let link_installed = install_confirmed(&fix.iso, &["trae"]);
    assert_eq!(item(&link_installed, "pdf-tools@trae")["method"], "link");

    let r2 = make_r2(&fix.iso, &r1, &["opencode", "trae"]);
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&recommend_output, "library-recommend R2");
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let update_args = vec!["library-update".to_string(), "--json".to_string()];
    let update_preview_output = run_owned(&update_args, &fix.iso);
    let update_preview = json_stdout(
        &update_preview_output,
        "library-update preview before swap failure",
    );
    let update_preview_id = update_preview["previewId"]
        .as_str()
        .expect("update previewId")
        .to_string();
    let swap_confirm_args = confirm_args(update_args.clone(), &update_preview_id);
    let swap_output = confirm::write(|| {
        run_owned_with_fail_point(&swap_confirm_args, &fix.iso, "distribution:update-swap")
    });
    assert!(
        swap_output.status.success(),
        "交换失败也应退出 0 并逐项报告：{}",
        String::from_utf8_lossy(&swap_output.stderr)
    );
    let swap_result = json_stdout(&swap_output, "update swap-failure confirm");
    for target in ["opencode", "trae"] {
        let entry = item(&swap_result, &format!("pdf-tools@{target}"));
        assert_eq!(entry["result"], "failed");
        assert_eq!(entry["status"], "failed");
        assert!(
            entry["reason"]
                .as_str()
                .expect("交换失败原因")
                .contains("更新失败"),
            "交换失败项：{entry}"
        );
    }
    assert_eq!(swap_result["summary"]["failed"], 2);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "交换失败后应恢复到操作前"
    );
    assert_no_manager_temp_entries(&fix.iso.join("home"));

    let second_preview_output = run_owned(&update_args, &fix.iso);
    let second_preview = json_stdout(
        &second_preview_output,
        "library-update preview before write failure",
    );
    assert_eq!(
        second_preview["previewId"].as_str(),
        Some(update_preview_id.as_str()),
        "失败恢复后重新预览编号应相同"
    );
    let write_confirm_args = confirm_args(update_args.clone(), &update_preview_id);
    let write_output = confirm::write(|| {
        run_owned_with_fail_point(&write_confirm_args, &fix.iso, "library-installs:write")
    });
    assert!(
        write_output.status.success(),
        "记录写入失败也应退出 0 并逐项报告：{}",
        String::from_utf8_lossy(&write_output.stderr)
    );
    let write_result = json_stdout(&write_output, "update write-failure confirm");
    for target in ["opencode", "trae"] {
        let entry = item(&write_result, &format!("pdf-tools@{target}"));
        assert_eq!(entry["result"], "failed");
        assert_eq!(entry["status"], "failed");
        assert!(
            entry["reason"]
                .as_str()
                .expect("记录写入失败原因")
                .contains("已恢复"),
            "记录写入失败项：{entry}"
        );
    }
    assert_eq!(write_result["summary"]["failed"], 2);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "记录写入失败后应恢复到操作前"
    );
    assert_no_manager_temp_entries(&fix.iso.join("home"));

    let final_update = update_confirmed(&fix.iso, &[]);
    for target in ["opencode", "trae"] {
        let entry = item(&final_update, &format!("pdf-tools@{target}"));
        assert_eq!(entry["result"], "succeeded");
        assert_eq!(entry["status"], "updated");
    }
    let opencode_path = fix.iso.join("home/.config/opencode/skills/pdf-tools");
    let trae_path = fix.iso.join("home/.trae/skills/pdf-tools");
    assert_points_to_revision(&fix.iso, &opencode_path, &r2);
    assert_points_to_revision(&fix.iso, &trae_path, &r2);
    let listing = list_installs(&fix.iso);
    for target in ["opencode", "trae"] {
        assert_eq!(install_record(&listing, target)["revision"], json!(r2));
    }
}

fn preview_json_without_writes(args: &[String], iso: &Path, label: &str) -> Value {
    let before = full_snapshot(iso, &CACHE_EXCLUDES);
    let output = run_owned(args, iso);
    let preview = json_stdout(&output, label);
    assert_eq!(
        full_snapshot(iso, &CACHE_EXCLUDES),
        before,
        "{label} 不得写入隔离根"
    );
    preview
}

#[test]
fn version_operations_write_nothing_until_confirmed_and_refuse_stale_or_premigration() {
    let fix = fixture();
    let before_premigration = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    for args in [
        vec!["library-update".to_string(), "--json".to_string()],
        vec![
            "library-pin".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "trae".to_string(),
            "--json".to_string(),
        ],
        vec![
            "library-unpin".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "trae".to_string(),
            "--json".to_string(),
        ],
        vec![
            "library-rollback".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "trae".to_string(),
            "--version".to_string(),
            "1.2.0".to_string(),
            "--json".to_string(),
        ],
    ] {
        let output = run_owned(&args, &fix.iso);
        assert!(!output.status.success(), "迁移前命令应失败：{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("尚未迁移"),
            "迁移前错误应说明尚未迁移：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut premigration_mcp = McpSession::start(&fix.iso);
    let premigration_response = premigration_mcp.call_tool("preview_library_update", json!({}));
    assert_eq!(
        premigration_response["result"]["isError"],
        json!(true),
        "迁移前 MCP 工具应返回错误结果：{premigration_response}"
    );
    drop(premigration_mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_premigration,
        "迁移前拒绝不得写入隔离根"
    );

    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_confirmed(&fix.iso, &["opencode", "trae"]);
    assert_eq!(installed["executed"], true);
    let r2 = make_r2(&fix.iso, &r1, &["opencode", "trae"]);
    let recommend_output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&recommend_output, "library-recommend R2");

    let update_args = vec!["library-update".to_string(), "--json".to_string()];
    preview_json_without_writes(&update_args, &fix.iso, "library-update readonly preview");
    let pin_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let pin_preview =
        preview_json_without_writes(&pin_args, &fix.iso, "library-pin readonly preview");
    let pin_preview_id = pin_preview["previewId"]
        .as_str()
        .expect("pin previewId")
        .to_string();
    let rollback_args = vec![
        "library-rollback".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--version".to_string(),
        "1.2.0".to_string(),
        "--json".to_string(),
    ];
    preview_json_without_writes(
        &rollback_args,
        &fix.iso,
        "library-rollback readonly preview",
    );

    let pin_confirm_output =
        confirm::write(|| run_owned(&confirm_args(pin_args, &pin_preview_id), &fix.iso));
    let pin_confirmed = json_stdout(&pin_confirm_output, "library-pin confirm for unpin setup");
    assert_eq!(
        item(&pin_confirmed, "pdf-tools@trae")["result"],
        "succeeded"
    );
    let unpin_args = vec![
        "library-unpin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let unpin_preview =
        preview_json_without_writes(&unpin_args, &fix.iso, "library-unpin readonly preview");
    let unpin_preview_id = unpin_preview["previewId"]
        .as_str()
        .expect("unpin previewId")
        .to_string();

    let bad_id = format!("vp-{}", "0".repeat(32));
    let bad_id_args = vec![
        "library-update".to_string(),
        "--preview-id".to_string(),
        bad_id,
        "--json".to_string(),
    ];
    let before_bad_id = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let bad_id_output = run_owned(&bad_id_args, &fix.iso);
    assert!(!bad_id_output.status.success(), "错误预览编号应失败");
    assert!(
        String::from_utf8_lossy(&bad_id_output.stderr).contains("预览编号已失效"),
        "错误编号应说明失效：{}",
        String::from_utf8_lossy(&bad_id_output.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_bad_id,
        "错误预览编号确认不得写入"
    );

    let stale_update_preview =
        preview_json_without_writes(&update_args, &fix.iso, "library-update stale setup preview");
    let stale_update_preview_id = stale_update_preview["previewId"]
        .as_str()
        .expect("stale update previewId")
        .to_string();
    let unpin_confirm_output = confirm::write(|| {
        run_owned(
            &confirm_args(unpin_args.clone(), &unpin_preview_id),
            &fix.iso,
        )
    });
    let unpin_confirmed = json_stdout(
        &unpin_confirm_output,
        "library-unpin confirm for stale setup",
    );
    assert_eq!(
        item(&unpin_confirmed, "pdf-tools@trae")["result"],
        "succeeded"
    );
    let after_unpin = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let stale_confirm_args = confirm_args(update_args.clone(), &stale_update_preview_id);
    let stale_output = run_owned(&stale_confirm_args, &fix.iso);
    assert!(
        !stale_output.status.success(),
        "状态变化后的旧预览编号应失败"
    );
    assert!(
        String::from_utf8_lossy(&stale_output.stderr).contains("预览编号已失效"),
        "旧编号应说明失效：{}",
        String::from_utf8_lossy(&stale_output.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        after_unpin,
        "过期预览确认不得写入"
    );

    let pin_opencode_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "opencode".to_string(),
        "--json".to_string(),
    ];
    let pin_opencode_preview = preview_json_without_writes(
        &pin_opencode_args,
        &fix.iso,
        "library-pin opencode readonly preview",
    );
    let pin_opencode_preview_id = pin_opencode_preview["previewId"]
        .as_str()
        .expect("opencode pin previewId")
        .to_string();
    let before_cross_use = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let cross_use_args = confirm_args(update_args.clone(), &pin_opencode_preview_id);
    let cross_use_output = run_owned(&cross_use_args, &fix.iso);
    assert!(
        !cross_use_output.status.success(),
        "串用其他操作预览编号应失败"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_cross_use,
        "串用预览编号确认不得写入"
    );

    let cli_update_preview = preview_json_without_writes(
        &update_args,
        &fix.iso,
        "library-update MCP comparison preview",
    );
    let before_mcp = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool("preview_library_update", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_preview = mcp_result_json(&response);
    assert_eq!(
        mcp_preview,
        confirm::plain_preview(&cli_update_preview),
        "MCP preview_library_update 应与 CLI 预览相同"
    );
    let invalid_response = mcp.call_tool("preview_library_update", json!({"targets":"trae"}));
    assert_eq!(
        invalid_response["error"]["code"],
        json!(-32602),
        "非法 targets 应返回 JSON-RPC -32602：{invalid_response}"
    );
    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_mcp,
        "MCP 只读预览不得写入隔离根"
    );
}

fn install_skill_confirmed(iso: &Path, skill: &str, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), skill.to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, "library-install skill preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId");
    let confirm_output = confirm::write(|| run_owned(&confirm_args(args, preview_id), iso));
    json_stdout(&confirm_output, "library-install skill confirm")
}

fn recommend_revision(iso: &Path, skill: &str, revision: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                skill,
                "--variant",
                "general",
                "--revision",
                revision,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-recommend revision");
}

fn make_next_revision(
    iso: &Path,
    skill: &str,
    from_revision: &str,
    from_version: &str,
    to_version: &str,
    verify_targets: &[&str],
) -> String {
    let create_output = run(&["draft-create", "--from", from_revision, "--json"], iso);
    let created = json_stdout(&create_output, "draft-create next revision");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = draft_path.join("SKILL.md");
    let text = fs::read_to_string(&skill_md).unwrap().replace(
        &format!("version: \"{from_version}\""),
        &format!("version: \"{to_version}\""),
    ) + &format!("\n{skill} 下一修订\n");
    fs::write(&skill_md, text).unwrap();
    for target in verify_targets {
        let output = run(
            &[
                "draft-verify",
                &draft_id,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ],
            iso,
        );
        assert_eq!(
            json_stdout(&output, "draft-verify next revision")["status"],
            "passed"
        );
    }
    let promote_output = confirm::write(|| {
        run(
            &["draft-promote", &draft_id, "--variant", "general", "--json"],
            iso,
        )
    });
    let promoted = json_stdout(&promote_output, "draft-promote next revision");
    promoted["revision"]
        .as_str()
        .expect("next revision")
        .to_string()
}

fn install_record_for<'a>(listing: &'a Value, skill: &str, target: &str) -> &'a Value {
    listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == skill && record["target"] == target)
        .unwrap_or_else(|| panic!("缺少 {skill}@{target} 安装记录：{listing}"))
}

fn item_ids(preview: &Value) -> Vec<String> {
    preview["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["id"].as_str().expect("item id").to_string())
        .collect()
}

#[test]
fn batch_update_spans_skills_and_filters_by_skill_and_target() {
    let fix = fixture();
    write_hub_skill(
        &fix.iso,
        "md-tools",
        "---\nname: md-tools\ndescription: Markdown 工具\nversion: \"1.0.0\"\n---\n\n正文。\n",
        &[],
    );
    migrate(&fix.iso);
    let pdf_r1 = general_revision(&fix.iso, "pdf-tools");
    let md_r1 = general_revision(&fix.iso, "md-tools");
    for revision in [&pdf_r1, &md_r1] {
        for target in ["opencode", "trae"] {
            verify_revision(&fix.iso, revision, target);
        }
    }
    for skill in ["pdf-tools", "md-tools"] {
        let installed = install_skill_confirmed(&fix.iso, skill, &["opencode", "trae"]);
        assert_eq!(installed["executed"], true);
    }

    let pdf_r2 = make_next_revision(
        &fix.iso,
        "pdf-tools",
        &pdf_r1,
        "1.2.0",
        "1.3.0",
        &["opencode", "trae"],
    );
    let md_r2 = make_next_revision(
        &fix.iso,
        "md-tools",
        &md_r1,
        "1.0.0",
        "1.1.0",
        &["opencode", "trae"],
    );
    recommend_revision(&fix.iso, "pdf-tools", &pdf_r2);
    recommend_revision(&fix.iso, "md-tools", &md_r2);

    let update_output = run(&["library-update", "--json"], &fix.iso);
    let update_preview = json_stdout(&update_output, "library-update all-skills preview");
    let expected_ids = [
        "md-tools@opencode",
        "md-tools@trae",
        "pdf-tools@opencode",
        "pdf-tools@trae",
    ];
    for id in expected_ids {
        let entry = item(&update_preview, id);
        assert_eq!(entry["action"], "update", "{id}");
        assert_eq!(entry["status"], "ready", "{id}");
    }
    assert_eq!(update_preview["items"].as_array().expect("items").len(), 4);
    let groups = update_preview["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 2, "应按两个 Harness 分组：{update_preview}");
    assert_eq!(groups[0]["target"], "opencode");
    assert_eq!(groups[1]["target"], "trae");
    for group in groups {
        assert_eq!(
            group["items"].as_array().expect("group items").len(),
            2,
            "每组应有两个 Skill：{group}"
        );
    }

    let skill_output = run(
        &["library-update", "--skill", "md-tools", "--json"],
        &fix.iso,
    );
    let skill_preview = json_stdout(&skill_output, "library-update skill filter preview");
    let mut ids = item_ids(&skill_preview);
    ids.sort();
    assert_eq!(ids, vec!["md-tools@opencode", "md-tools@trae"]);

    let target_output = run(&["library-update", "--target", "trae", "--json"], &fix.iso);
    let target_preview = json_stdout(&target_output, "library-update target filter preview");
    let mut ids = item_ids(&target_preview);
    ids.sort();
    assert_eq!(ids, vec!["md-tools@trae", "pdf-tools@trae"]);

    let missing_output = run(&["library-update", "--skill", "nope", "--json"], &fix.iso);
    assert!(
        !missing_output.status.success(),
        "不存在的 Skill 过滤应失败"
    );
    assert!(
        String::from_utf8_lossy(&missing_output.stderr).contains("不存在"),
        "缺失 Skill 错误：{}",
        String::from_utf8_lossy(&missing_output.stderr)
    );

    let confirmed = confirm_json_command(
        vec![
            "library-update".to_string(),
            "--skill".to_string(),
            "md-tools".to_string(),
            "--target".to_string(),
            "trae".to_string(),
            "--json".to_string(),
        ],
        &fix.iso,
        "library-update filtered",
    );
    let updated = item(&confirmed, "md-tools@trae");
    assert_eq!(updated["result"], "succeeded");
    assert_eq!(updated["status"], "updated");

    let listing = list_installs(&fix.iso);
    assert_eq!(
        install_record_for(&listing, "md-tools", "trae")["revision"],
        json!(md_r2)
    );
    for (skill, target, revision) in [
        ("pdf-tools", "opencode", &pdf_r1),
        ("pdf-tools", "trae", &pdf_r1),
        ("md-tools", "opencode", &md_r1),
    ] {
        assert_eq!(
            install_record_for(&listing, skill, target)["revision"],
            json!(revision),
            "未选中的 {skill}@{target} 不应更新"
        );
    }
    let md_trae_path = fix.iso.join("home/.trae/skills/md-tools");
    assert_points_to_revision(&fix.iso, &md_trae_path, &md_r2);
    for (leaf, revision) in [
        ("home/.config/opencode/skills/pdf-tools", &pdf_r1),
        ("home/.trae/skills/pdf-tools", &pdf_r1),
        ("home/.config/opencode/skills/md-tools", &md_r1),
    ] {
        assert_points_to_revision(&fix.iso, &fix.iso.join(leaf), revision);
    }
}
