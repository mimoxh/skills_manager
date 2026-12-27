//! 工单 17 S1：统一分发预览按 Harness 分组，确认时只执行勾选项。

#[path = "support/harness_program.rs"]
mod harness_program;
use harness_program::find_on_path;

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const CACHE_EXCLUDES: [&str; 3] = [
    "data/catalog-index.sqlite",
    "data/catalog-index.sqlite-wal",
    "data/catalog-index.sqlite-shm",
];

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

/// 不跟随符号链接的完整快照：文件 → 字节，符号链接 → 链接目标，目录 → 标记。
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
        ("qoderCn", "Qoder CN", ".qoder-cn/skills"),
        ("trae", "Trae", ".trae/skills"),
        ("qoder", "Qoder", ".qoder/skills"),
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

fn make_r2(iso: &Path, r1: &str) -> String {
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
    for target in ["qoderCn", "trae", "qoder"] {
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

fn revision_content_snapshot(iso: &Path, revision: &str) -> BTreeMap<String, SnapEntry> {
    full_snapshot(
        &iso.join("data/library/revisions")
            .join(revision_hex(revision))
            .join("content"),
        &[],
    )
}

fn item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少项 {id}：{preview}"))
}

fn distribute_args(rm: bool) -> Vec<String> {
    let mut args = vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "qoderCn".to_string(),
        "--target".to_string(),
        "trae".to_string(),
    ];
    if rm {
        args.push("--remove".to_string());
        args.push("qoder".to_string());
    }
    args.push("--json".to_string());
    args
}

fn confirm_args(mut args: Vec<String>, preview_id: &str, extra: &[&str]) -> Vec<String> {
    let json_position = args.len() - 1;
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    for value in extra {
        args.insert(args.len() - 1, (*value).to_string());
    }
    args
}

#[test]
fn distribution_preview_groups_by_harness_and_executes_only_checked_items() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["qoderCn", "trae", "qoder"] {
        verify_revision(&fix.iso, &r1, target);
    }

    let installed = install_confirmed(&fix.iso, &["trae", "qoder"]);
    assert_eq!(installed["executed"], true);
    for target in ["trae", "qoder"] {
        let entry = item(&installed, &format!("pdf-tools@{target}"));
        assert_eq!(
            entry["result"], "succeeded",
            "{target} 初始安装：{installed}"
        );
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert_eq!(
            entry["method"], "link",
            "{target} 初始安装方式：{installed}"
        );
        #[cfg(windows)]
        assert!(
            matches!(entry["method"].as_str(), Some("link" | "junction" | "copy")),
            "{target} 初始安装方式：{installed}"
        );
    }
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.qoder/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r1),
        "qoder 初始安装后应能读取 R1 内容"
    );
    let trae_records_before = run(&["library-installs", "--json"], &fix.iso);
    let trae_records_before = json_stdout(&trae_records_before, "library-installs before");

    let r2 = make_r2(&fix.iso, &r1);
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
    for target in ["qoderCn", "trae", "qoder"] {
        verify_revision(&fix.iso, &r2, target);
    }

    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let preview_output = run_owned(&distribute_args(true), &fix.iso);
    let preview = json_stdout(&preview_output, "library-distribute preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "预览不得写入隔离根"
    );

    assert_eq!(preview["skill"], "pdf-tools");
    assert_eq!(preview["executed"], false);
    let preview_id = preview["previewId"].as_str().expect("previewId");
    assert!(preview_id.starts_with("dp-"), "previewId 应以 dp- 开头");
    let groups = preview["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 3);
    assert_eq!(groups[0]["target"], "qoderCn");
    assert_eq!(groups[0]["items"], json!(["pdf-tools@qoderCn"]));
    assert_eq!(groups[1]["target"], "trae");
    assert_eq!(groups[1]["items"], json!(["pdf-tools@trae"]));
    assert_eq!(groups[2]["target"], "qoder");
    assert_eq!(groups[2]["items"], json!(["pdf-tools@qoder"]));
    for (id, action, default_selected) in [
        ("pdf-tools@qoderCn", "install", true),
        ("pdf-tools@trae", "update", true),
        ("pdf-tools@qoder", "remove", false),
    ] {
        let entry = item(&preview, id);
        assert_eq!(entry["action"], action, "{id} action");
        assert_eq!(
            entry["defaultSelected"], default_selected,
            "{id} defaultSelected"
        );
        assert_eq!(entry["status"], "ready", "{id} status");
    }

    let first_args = confirm_args(
        distribute_args(true),
        preview_id,
        &["--deselect", "pdf-tools@trae"],
    );
    let first_output = confirm::write(|| run_owned(&first_args, &fix.iso));
    let first = json_stdout(&first_output, "library-distribute first confirm");
    assert_eq!(first["executed"], true);
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.qoder-cn/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "qoderCn 应安装 R2 内容"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.trae/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r1),
        "未勾选的 trae 应仍是 R1 内容"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.qoder/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r1),
        "默认未勾选的 qoder 应仍是 R1 内容"
    );
    let records_after_first = run(&["library-installs", "--json"], &fix.iso);
    let records_after_first = json_stdout(&records_after_first, "library-installs after first");
    let trae_record_before = trae_records_before["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("trae record before");
    let trae_record_after = records_after_first["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("trae record after");
    assert_eq!(trae_record_after, trae_record_before, "trae 记录不得变化");
    assert!(
        records_after_first["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|record| record["target"] == "qoder" && record["revision"] == r1),
        "qoder 记录应保留"
    );

    let second_output = run_owned(&distribute_args(true), &fix.iso);
    let second = json_stdout(&second_output, "library-distribute second preview");
    let second_id = second["previewId"].as_str().expect("second previewId");
    assert_ne!(second_id, preview_id, "第二次预览编号应不同");
    let second_args = confirm_args(
        distribute_args(true),
        second_id,
        &["--select", "pdf-tools@qoder"],
    );
    let second_confirm_output = confirm::write(|| run_owned(&second_args, &fix.iso));
    let confirmed = json_stdout(&second_confirm_output, "library-distribute second confirm");
    assert_eq!(confirmed["executed"], true);
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.trae/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "trae 应更新到 R2 内容"
    );
    assert!(
        !fix.iso.join("home/.qoder/skills/pdf-tools").exists(),
        "勾选的 qoder 移除项应删除目录"
    );
    let final_records_output = run(&["library-installs", "--json"], &fix.iso);
    let final_records = json_stdout(&final_records_output, "library-installs final");
    let installs = final_records["installs"].as_array().expect("installs");
    let trae = installs
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("trae final record");
    assert_eq!(trae["revision"], json!(r2));
    assert!(
        !installs.iter().any(|record| record["target"] == "qoder"),
        "qoder 安装记录应删除"
    );
}

fn prepare_r1_to_r2_scenario() -> (Fixture, String, String) {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["qoderCn", "trae", "qoder"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_confirmed(&fix.iso, &["trae", "qoder"]);
    assert_eq!(installed["executed"], true);
    let r2 = make_r2(&fix.iso, &r1);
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
    for target in ["qoderCn", "trae", "qoder"] {
        verify_revision(&fix.iso, &r2, target);
    }
    (fix, r1, r2)
}

#[test]
fn distribution_preview_includes_cause_diff_and_grouped_human_output() {
    let (fix, r1, r2) = prepare_r1_to_r2_scenario();
    let preview_output = run_owned(&distribute_args(true), &fix.iso);
    let preview = json_stdout(&preview_output, "library-distribute S2 preview");

    let install = item(&preview, "pdf-tools@qoderCn");
    assert!(
        install["cause"]
            .as_str()
            .expect("install cause")
            .starts_with('新'),
        "install cause 应以「新安装」开头：{}",
        install["cause"]
    );
    assert!(
        install.get("fromRevision").is_none(),
        "install 不应有 fromRevision"
    );
    assert_eq!(
        install["diff"]["added"],
        json!(["SKILL.md", "notes.txt"]),
        "install diff.added 应为 R2 全部文件"
    );
    assert_eq!(install["diff"]["removed"], json!([]));
    assert_eq!(install["diff"]["modified"], json!([]));

    let update = item(&preview, "pdf-tools@trae");
    assert!(
        update["cause"]
            .as_str()
            .expect("update cause")
            .starts_with("更新"),
        "update cause 应以「更新」开头：{}",
        update["cause"]
    );
    assert_eq!(update["fromRevision"], json!(r1));
    assert_eq!(update["revision"], json!(r2));
    assert_eq!(update["diff"]["added"], json!(["notes.txt"]));
    assert_eq!(update["diff"]["removed"], json!(["scripts/run.txt"]));
    assert_eq!(update["diff"]["modified"], json!(["SKILL.md"]));

    let remove = item(&preview, "pdf-tools@qoder");
    assert!(
        remove["cause"]
            .as_str()
            .expect("remove cause")
            .starts_with("移除"),
        "remove cause 应以「移除」开头：{}",
        remove["cause"]
    );
    assert_eq!(remove["fromRevision"], json!(r1));
    assert_eq!(remove["diff"]["added"], json!([]));
    assert_eq!(
        remove["diff"]["removed"],
        json!(["SKILL.md", "scripts/run.txt"]),
        "remove diff.removed 应为 R1 全部文件"
    );
    assert_eq!(remove["diff"]["modified"], json!([]));

    let mut human_args = distribute_args(true);
    assert_eq!(human_args.pop().as_deref(), Some("--json"));
    let human_output = run_owned(&human_args, &fix.iso);
    assert!(
        human_output.status.success(),
        "人类输出预览应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let stdout = String::from_utf8_lossy(&human_output.stdout);
    for expected in [
        "Qoder CN（qoderCn）",
        "Trae（trae）",
        "Qoder（qoder）",
        "[x] pdf-tools@qoderCn",
        "[x] pdf-tools@trae",
        "[ ] pdf-tools@qoder",
        "新安装",
        "更新",
        "移除",
        "原因：新安装",
        "原因：更新",
        "原因：移除",
        "状态：",
        "修订：",
        "差异：新增 2，删除 0，修改 0",
        "差异：新增 1，删除 1，修改 1",
        "差异：新增 0，删除 2，修改 0",
        "+ notes.txt",
        "- scripts/run.txt",
        "~ SKILL.md",
        "方式：link",
    ] {
        assert!(
            stdout.contains(expected),
            "人类输出缺少 {expected}：\n{stdout}"
        );
    }
    let preview_id = preview["previewId"].as_str().expect("previewId");
    assert!(
        stdout.contains(&format!("--preview-id {preview_id}")),
        "人类输出应含实际确认编号：\n{stdout}"
    );
    assert!(
        stdout.contains("--select") && stdout.contains("--deselect"),
        "人类输出应说明 select/deselect：\n{stdout}"
    );
}

fn conflict_fixture() -> Fixture {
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

    let shared = iso.join("home/.shared/skills");
    let state = json!({
        "agents": [
            {
                "id": format!("qoder:{}", shared.display()),
                "name": "Qoder",
                "type": "qoder",
                "skillsPath": shared.to_string_lossy(),
            },
            {
                "id": format!("trae:{}", shared.display()),
                "name": "Trae",
                "type": "trae",
                "skillsPath": shared.to_string_lossy(),
            }
        ],
        "skillTags": { "pdf-tools": ["文档"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    Fixture { iso, _temp: temp }
}

fn promote_trae_dedicated_revision(iso: &Path, from_revision: &str) -> (String, String) {
    let create_output = run(&["draft-create", "--from", from_revision, "--json"], iso);
    let created = json_stdout(&create_output, "draft-create trae-only");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let marker = "TRAE-DEDICATED-MARKER".to_string();
    let skill_md = draft_path.join("SKILL.md");
    let mut text = fs::read_to_string(&skill_md).unwrap();
    text.push_str("\nTRAE-DEDICATED-MARKER\n");
    fs::write(&skill_md, text).unwrap();

    let verify_output = run(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "trae",
            "--manual",
            "passed",
            "--json",
        ],
        iso,
    );
    assert_eq!(
        json_stdout(&verify_output, "draft-verify trae-only")["status"],
        "passed"
    );
    let promote_output = confirm::write(|| {
        run(
            &[
                "draft-promote",
                &draft_id,
                "--variant",
                "trae-only",
                "--target",
                "trae",
                "--json",
            ],
            iso,
        )
    });
    let promoted = json_stdout(&promote_output, "draft-promote trae-only");
    assert_eq!(promoted["status"], "added");
    (
        promoted["revision"]
            .as_str()
            .expect("trae revision")
            .to_string(),
        marker,
    )
}

fn conflict_distribute_args() -> Vec<String> {
    vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "qoder".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ]
}

#[test]
fn distribution_conflict_requires_exactly_one_selected_source() {
    let fix = conflict_fixture();
    migrate(&fix.iso);
    let general = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &general, "qoder");
    let (trae_revision, marker) = promote_trae_dedicated_revision(&fix.iso, &general);
    assert_ne!(general, trae_revision);

    let preview_output = run_owned(&conflict_distribute_args(), &fix.iso);
    let preview = json_stdout(&preview_output, "conflict preview");
    let conflicts = preview["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1, "应有一个同目录冲突：{preview}");
    assert_eq!(
        conflicts[0]["items"],
        json!(["pdf-tools@qoder", "pdf-tools@trae"])
    );
    for id in ["pdf-tools@qoder", "pdf-tools@trae"] {
        let entry = item(&preview, id);
        assert_eq!(entry["status"], "ready");
        assert_eq!(entry["selectable"], true);
        assert_eq!(entry["defaultSelected"], false, "{id} 冲突项默认不得勾选");
        assert!(
            entry["reason"]
                .as_str()
                .expect("conflict reason")
                .contains("必须选择其一"),
            "{id} reason 应说明必须选择其一"
        );
    }
    assert_eq!(item(&preview, "pdf-tools@qoder")["variant"], "general");
    assert_eq!(item(&preview, "pdf-tools@trae")["variant"], "trae-only");
    assert_eq!(
        item(&preview, "pdf-tools@trae")["revision"],
        json!(trae_revision)
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");

    for extra in [
        Vec::new(),
        vec!["--select", "pdf-tools@qoder", "--select", "pdf-tools@trae"],
    ] {
        let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
        let args = confirm_args(conflict_distribute_args(), preview_id, &extra);
        let output = run_owned(&args, &fix.iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "未选或多选冲突应退出 1：{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("必须选择其一"),
            "冲突错误应含「必须选择其一」：{stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "冲突错误时 stdout 应为空：{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(
            full_snapshot(&fix.iso, &CACHE_EXCLUDES),
            before,
            "冲突错误不得写入隔离根"
        );
    }

    let args = confirm_args(
        conflict_distribute_args(),
        preview_id,
        &["--select", "pdf-tools@trae"],
    );
    let output = confirm::write(|| run_owned(&args, &fix.iso));
    let result = json_stdout(&output, "conflict selected confirm");
    assert_eq!(result["executed"], true);
    let qoder = item(&result, "pdf-tools@qoder");
    assert_eq!(qoder["result"], "skipped");
    assert_eq!(qoder["status"], "skipped");
    let trae = item(&result, "pdf-tools@trae");
    assert_eq!(trae["result"], "succeeded");
    assert_eq!(trae["status"], "installed");
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.shared/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &trae_revision),
        "共享目录应安装 trae 专用修订"
    );
    let installed_text =
        fs::read_to_string(fix.iso.join("home/.shared/skills/pdf-tools/SKILL.md")).unwrap();
    assert!(installed_text.contains(&marker));
    let records_output = run(&["library-installs", "--json"], &fix.iso);
    let records = json_stdout(&records_output, "conflict records");
    let installs = records["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1, "只能写 trae 一条记录：{records}");
    assert_eq!(installs[0]["target"], "trae");
    assert_eq!(installs[0]["revision"], json!(trae_revision));
}

#[cfg(unix)]
struct RestorePermissions {
    path: PathBuf,
    mode: u32,
}

#[cfg(unix)]
impl Drop for RestorePermissions {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}

#[cfg(unix)]
fn make_read_only(path: &Path) -> RestorePermissions {
    use std::os::unix::fs::PermissionsExt;
    let original = fs::metadata(path).unwrap().permissions().mode();
    fs::set_permissions(path, fs::Permissions::from_mode(0o555)).unwrap();
    RestorePermissions {
        path: path.to_path_buf(),
        mode: original,
    }
}

#[cfg(unix)]
fn assert_s4_json_result() {
    let (fix, _r1, _r2) = prepare_r1_to_r2_scenario();
    let preview_output = run_owned(&distribute_args(true), &fix.iso);
    let preview = json_stdout(&preview_output, "S4 preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let qoder_skills = fix.iso.join("home/.qoder/skills");
    let _guard = make_read_only(&qoder_skills);
    let args = confirm_args(
        distribute_args(true),
        preview_id,
        &[
            "--deselect",
            "pdf-tools@trae",
            "--select",
            "pdf-tools@qoder",
        ],
    );
    let output = confirm::write(|| run_owned(&args, &fix.iso));
    let result = json_stdout(&output, "S4 confirm");
    assert_eq!(result["executed"], true);
    assert_eq!(item(&result, "pdf-tools@qoderCn")["result"], "succeeded");
    assert_eq!(item(&result, "pdf-tools@qoderCn")["status"], "installed");
    assert_eq!(item(&result, "pdf-tools@trae")["result"], "skipped");
    assert_eq!(item(&result, "pdf-tools@trae")["status"], "skipped");
    assert_eq!(item(&result, "pdf-tools@qoder")["result"], "failed");
    assert_eq!(item(&result, "pdf-tools@qoder")["status"], "failed");
    assert!(
        item(&result, "pdf-tools@qoder")["reason"]
            .as_str()
            .expect("failed reason")
            .contains("移除失败"),
        "失败项应有原因：{}",
        item(&result, "pdf-tools@qoder")
    );
    assert_eq!(result["summary"]["succeeded"], 1);
    assert_eq!(result["summary"]["skipped"], 1);
    assert_eq!(result["summary"]["failed"], 1);
}

#[cfg(unix)]
fn assert_s4_human_output() {
    let (fix, _r1, _r2) = prepare_r1_to_r2_scenario();
    let preview_output = run_owned(&distribute_args(true), &fix.iso);
    let preview = json_stdout(&preview_output, "S4 human preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let qoder_skills = fix.iso.join("home/.qoder/skills");
    let _guard = make_read_only(&qoder_skills);
    let mut args = distribute_args(true);
    assert_eq!(args.pop().as_deref(), Some("--json"));
    args.extend([
        "--preview-id".to_string(),
        preview_id.to_string(),
        "--deselect".to_string(),
        "pdf-tools@trae".to_string(),
        "--select".to_string(),
        "pdf-tools@qoder".to_string(),
    ]);
    let output = confirm::write(|| run_owned(&args, &fix.iso));
    assert!(
        output.status.success(),
        "逐项失败不应让确认命令失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for (id, label) in [
        ("pdf-tools@qoderCn", "结果：成功"),
        ("pdf-tools@trae", "结果：跳过"),
        ("pdf-tools@qoder", "结果：失败"),
    ] {
        let item_pos = stdout
            .find(format!("{id} —").as_str())
            .unwrap_or_else(|| panic!("缺少 {id}：\n{stdout}"));
        let result_pos = stdout[item_pos..]
            .find(label)
            .unwrap_or_else(|| panic!("{id} 后缺少 {label}：\n{stdout}"));
        assert!(result_pos < 500, "{label} 应随 {id} 逐项输出：\n{stdout}");
    }
    assert!(
        stdout.contains("汇总：成功 1，跳过 1，失败 1"),
        "人类输出应含逐项汇总：\n{stdout}"
    );
}

#[test]
#[cfg(unix)]
fn distribution_confirm_reports_per_item_success_skip_failure() {
    assert_s4_json_result();
    assert_s4_human_output();
}

fn install_args(targets: &[&str]) -> Vec<String> {
    let mut args = vec!["library-install".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    args
}

fn confirm_install_args(mut args: Vec<String>, preview_id: &str) -> Vec<String> {
    let json_position = args
        .iter()
        .position(|arg| arg == "--json")
        .expect("安装参数应含 --json");
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    args
}

fn install_confirmed_with_fail_point(
    iso: &Path,
    targets: &[&str],
    fail_point: Option<&str>,
) -> Value {
    let args = install_args(targets);
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, "S5 install preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = confirm_install_args(args, preview_id);
    let output = confirm::write(|| {
        if let Some(fail_point) = fail_point {
            run_owned_with_fail_point(&confirm, iso, fail_point)
        } else {
            run_owned(&confirm, iso)
        }
    });
    json_stdout(&output, "S5 install confirm")
}

fn revision_content_dir(iso: &Path, revision: &str) -> PathBuf {
    iso.join("data/library/revisions")
        .join(revision_hex(revision))
        .join("content")
}

fn install_record(iso: &Path, target: &str) -> Value {
    let output = run(&["library-installs", "--json"], iso);
    let listing = json_stdout(&output, "S5 library-installs");
    listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == target)
        .unwrap_or_else(|| panic!("缺少 {target} 安装记录：{listing}"))
        .clone()
}

#[test]
#[cfg(unix)]
fn distribution_confirm_prefers_links_and_records_verified_fingerprint() {
    let fix = fixture();
    migrate(&fix.iso);
    let revision = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &revision, "qoderCn");
    let result = install_confirmed_with_fail_point(&fix.iso, &["qoderCn"], None);
    assert_eq!(item(&result, "pdf-tools@qoderCn")["method"], "link");

    let path = fix.iso.join("home/.qoder-cn/skills/pdf-tools");
    let meta = fs::symlink_metadata(&path).expect("安装路径 metadata");
    assert!(meta.file_type().is_symlink(), "Unix 上默认应安装为符号链接");
    let content = revision_content_dir(&fix.iso, &revision);
    assert_eq!(
        fs::canonicalize(&path).expect("canonical 安装路径"),
        fs::canonicalize(&content).expect("canonical 修订内容")
    );
    let read_target = fs::read_link(&path).expect("read_link");
    let record = install_record(&fix.iso, "qoderCn");
    assert_eq!(record["method"], "link");
    assert_eq!(record["revision"], json!(revision));
    assert_eq!(record["fingerprint"], json!(revision));
    assert_eq!(
        record["linkTarget"].as_str().expect("linkTarget"),
        read_target.to_string_lossy()
    );
}

#[test]
#[cfg(unix)]
fn distribution_link_fail_point_falls_back_to_verified_copy() {
    let fix = fixture();
    migrate(&fix.iso);
    let revision = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &revision, "qoderCn");
    let result =
        install_confirmed_with_fail_point(&fix.iso, &["qoderCn"], Some("distribution:link"));
    assert_eq!(item(&result, "pdf-tools@qoderCn")["method"], "copy");

    let path = fix.iso.join("home/.qoder-cn/skills/pdf-tools");
    let meta = fs::symlink_metadata(&path).expect("安装路径 metadata");
    assert!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "link 失败注入后应回退为普通目录副本"
    );
    assert_eq!(
        full_snapshot(&path, &[]),
        revision_content_snapshot(&fix.iso, &revision),
        "副本内容应与修订逐字节一致"
    );
    let record = install_record(&fix.iso, "qoderCn");
    assert_eq!(record["method"], "copy");
    assert_eq!(record["fingerprint"], json!(revision));
    assert!(record.get("linkTarget").is_none());
}

#[test]
#[cfg(unix)]
fn distribution_update_replaces_copy_install_with_link() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &r1, "trae");
    let copied = install_confirmed_with_fail_point(&fix.iso, &["trae"], Some("distribution:link"));
    assert_eq!(item(&copied, "pdf-tools@trae")["method"], "copy");
    let path = fix.iso.join("home/.trae/skills/pdf-tools");
    assert!(
        !fs::symlink_metadata(&path)
            .expect("copy metadata")
            .file_type()
            .is_symlink(),
        "第一步应是 copy 安装"
    );

    let r2 = make_r2(&fix.iso, &r1);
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
    verify_revision(&fix.iso, &r2, "trae");

    let args = install_args(&["trae"]);
    let preview_output = run_owned(&args, &fix.iso);
    let preview = json_stdout(&preview_output, "copy update preview");
    assert_eq!(item(&preview, "pdf-tools@trae")["action"], "update");
    let confirm = confirm_install_args(args, preview["previewId"].as_str().expect("previewId"));
    let output = confirm::write(|| run_owned(&confirm, &fix.iso));
    let updated = json_stdout(&output, "copy update confirm");
    assert_eq!(item(&updated, "pdf-tools@trae")["method"], "link");
    let meta = fs::symlink_metadata(&path).expect("updated metadata");
    assert!(meta.file_type().is_symlink(), "copy 安装更新后应换成链接");
    let content = revision_content_dir(&fix.iso, &r2);
    assert_eq!(
        fs::canonicalize(&path).expect("canonical updated path"),
        fs::canonicalize(&content).expect("canonical R2 content")
    );
    let record = install_record(&fix.iso, "trae");
    assert_eq!(record["method"], "link");
    assert_eq!(record["revision"], json!(r2));
    assert_eq!(record["fingerprint"], json!(r2));
    assert_eq!(
        record["linkTarget"].as_str().expect("updated linkTarget"),
        fs::read_link(&path)
            .expect("updated read_link")
            .to_string_lossy()
    );
}

fn real_harness_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    // codex 0.180 起要求 CODEX_HOME 目录已存在，否则直接报错退出。
    fs::create_dir_all(iso.join("home/.codex")).unwrap();
    write_hub_skill(
        &iso,
        "pdf-tools",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n",
        &[("scripts/run.txt", "run-script-bytes\n")],
    );
    let codex_skills = iso.join("home/.codex/skills");
    let claude_skills = iso.join("home/.claude/skills");
    let state = json!({
        "agents": [
            {
                "id": format!("codex:{}", codex_skills.display()),
                "name": "Codex",
                "type": "codex",
                "skillsPath": codex_skills.to_string_lossy(),
            },
            {
                "id": format!("claudeCode:{}", claude_skills.display()),
                "name": "Claude Code",
                "type": "claudeCode",
                "skillsPath": claude_skills.to_string_lossy(),
            }
        ],
        "skillTags": { "pdf-tools": ["文档"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    Fixture { iso, _temp: temp }
}

struct Captured {
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn capture(mut command: Command, timeout: Duration) -> Captured {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().expect("启动隔离 Harness 失败");
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let mut timed_out = false;
    loop {
        if child.try_wait().expect("检查 Harness 进程失败").is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    Captured {
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        timed_out,
    }
}

fn assert_codex_output_references_install(stdout: &str, skills_root: &Path) {
    assert!(
        stdout.contains("<skills_instructions>"),
        "Codex stdout 应含 <skills_instructions>：{stdout}"
    );
    let items: Value = serde_json::from_str(stdout).expect("Codex stdout 应为 JSON 数组");
    let text = items
        .as_array()
        .expect("Codex stdout 应为数组")
        .iter()
        .find_map(|item| {
            item.get("content")?.as_array()?.iter().find_map(|content| {
                let text = content.get("text")?.as_str()?;
                text.contains("<skills_instructions>").then_some(text)
            })
        })
        .expect("Codex 输出应含 skills_instructions 文本");
    let mut roots = BTreeMap::new();
    let mut referenced = false;
    let expected_root = fs::canonicalize(skills_root).expect("canonical skills root");
    for line in text.lines().map(str::trim) {
        if line.starts_with("- `r") && line.contains("` = `") {
            let root = line
                .strip_prefix("- `")
                .and_then(|rest| rest.split('`').next())
                .expect("root id");
            let path = line.rsplit('`').nth(1).expect("root path");
            roots.insert(root.to_string(), path.to_string());
            continue;
        }
        let Some((_, file_part)) = line
            .strip_prefix("- ")
            .and_then(|rest| rest.split_once(": (file: "))
        else {
            continue;
        };
        let Some(file) = file_part.strip_suffix(')') else {
            continue;
        };
        let Some((root, relative)) = file.split_once('/') else {
            continue;
        };
        let same_root = roots
            .get(root)
            .and_then(|path| fs::canonicalize(path).ok())
            .is_some_and(|actual| actual == expected_root);
        if same_root && relative == "pdf-tools/SKILL.md" {
            referenced = true;
        }
    }
    #[cfg(windows)]
    {
        // Codex 0.180 在 Windows 上把共享 ~/.agents/skills 解析成当前 Windows 用户的真实目录
        // （不认 HOME/USERPROFILE，也没有可覆写该根的环境变量或配置）；CODEX_HOME 仍可隔离。
        // 因此在 Windows 上保留隔离安装、CODEX_HOME 隔离与 prompt-input 正常返回的断言，
        // 仅当共享根落到隔离目录之外时跳过该根引用断言并明确标注，绝不碰真实用户目录。
        let installed = skills_root.join("pdf-tools");
        let metadata =
            fs::symlink_metadata(&installed).expect("隔离 home/.agents/skills/pdf-tools 应存在");
        assert!(
            metadata.file_type().is_symlink(),
            "隔离 home/.agents/skills/pdf-tools 应为链接安装：{installed:?}"
        );
        let skill_md = installed.join("SKILL.md");
        assert!(
            skill_md.is_file(),
            "隔离 home/.agents/skills/pdf-tools/SKILL.md 应真实存在：{skill_md:?}"
        );
        let iso_home = expected_root
            .parent()
            .and_then(Path::parent)
            .expect("隔离用户目录");
        let codex_home = fs::canonicalize(iso_home.join(".codex")).expect("隔离 .codex 目录");
        let codex_home_isolated = roots.values().any(|path| {
            fs::canonicalize(path)
                .ok()
                .is_some_and(|actual| actual.starts_with(&codex_home))
        });
        assert!(
            codex_home_isolated,
            "Codex 的 CODEX_HOME 应指向隔离目录 {}：{roots:?}",
            codex_home.display()
        );
        if !referenced {
            let escaped: Vec<&str> = roots
                .values()
                .map(String::as_str)
                .filter(|path| {
                    !fs::canonicalize(path)
                        .ok()
                        .is_some_and(|actual| actual.starts_with(iso_home))
                })
                .collect();
            assert!(
                !escaped.is_empty(),
                "Codex 输出应引用隔离 .codex/skills 下的 pdf-tools/SKILL.md：{text}"
            );
            eprintln!(
                "跳过 Codex 共享技能根引用断言：Windows 上 Codex 0.180 把 ~/.agents/skills 解析到隔离目录之外 {escaped:?}（HOME/USERPROFILE 无法覆写）；已断言隔离安装链接、SKILL.md 真实存在且 CODEX_HOME 已隔离"
            );
            return;
        }
    }
    assert!(
        referenced,
        "Codex 输出应引用隔离 .codex/skills 下的 pdf-tools/SKILL.md：{text}"
    );
}

fn claude_init_line(line: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(line).ok()?;
    (value.get("type").and_then(Value::as_str) == Some("system")
        && value.get("subtype").and_then(Value::as_str) == Some("init"))
    .then_some(value)
}

fn capture_claude_init(mut command: Command, timeout: Duration) -> (Option<Value>, bool, String) {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().expect("启动隔离 Claude Code 失败");
    let stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let (sender, receiver) = mpsc::channel();
    let stdout_reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let mut init = None;
    let mut timed_out = false;
    loop {
        while let Ok(line) = receiver.try_recv() {
            if let Some(value) = claude_init_line(&line) {
                init = Some(value);
                break;
            }
        }
        if init.is_some() {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        if child.try_wait().expect("检查 Claude 进程失败").is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = stdout_reader.join();
    while init.is_none() {
        match receiver.try_recv() {
            Ok(line) => init = claude_init_line(&line),
            Err(_) => break,
        }
    }
    let stderr = stderr_reader.join().unwrap_or_default();
    (
        init,
        timed_out,
        String::from_utf8_lossy(&stderr).to_string(),
    )
}

#[test]
fn real_codex_and_claude_code_recognize_linked_distribution() {
    if find_on_path("codex").is_none() || find_on_path("claude").is_none() {
        eprintln!("T4 未验证：本机没有 codex/claude");
        return;
    }
    let fix = real_harness_fixture();
    migrate(&fix.iso);
    let revision = general_revision(&fix.iso, "pdf-tools");
    for target in ["codex", "claudeCode"] {
        let output = confirm::write(|| {
            run(
                &["library-verify", &revision, "--target", target, "--json"],
                &fix.iso,
            )
        });
        assert_eq!(
            json_stdout(&output, "library-verify real harness")["status"],
            "passed"
        );
    }
    let installed = install_confirmed_with_fail_point(&fix.iso, &["codex", "claudeCode"], None);
    assert_eq!(installed["executed"], true);
    for (target, path) in [
        ("shared", fix.iso.join("home/.agents/skills/pdf-tools")),
        ("claudeCode", fix.iso.join("home/.claude/skills/pdf-tools")),
    ] {
        let record = install_record(&fix.iso, target);
        // Windows 账户没有符号链接权限时改用目录联接，同样是链接安装。
        let method = record["method"].as_str().unwrap();
        assert!(
            method == "link" || (cfg!(windows) && method == "junction"),
            "T4 需要验证链接安装：{record}"
        );
        assert_eq!(
            fs::canonicalize(&path).expect("canonical linked install"),
            fs::canonicalize(revision_content_dir(&fix.iso, &revision))
                .expect("canonical revision")
        );
    }

    fs::create_dir_all(fix.iso.join("work")).unwrap();
    let codex_binary = find_on_path("codex").expect("codex binary");
    let codex_command = skill_sync_manager_lib::variant_verification::isolated_command(
        &codex_binary,
        &["debug", "prompt-input"],
        &fix.iso,
    )
    .expect("构造 Codex 隔离命令");
    let codex_capture = capture(codex_command, Duration::from_secs(90));
    assert!(
        !codex_capture.timed_out,
        "Codex 加载超时：{}",
        codex_capture.stderr
    );
    assert_codex_output_references_install(
        &codex_capture.stdout,
        &fix.iso.join("home/.agents/skills"),
    );

    let claude_binary = find_on_path("claude").expect("claude binary");
    let claude_args = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--tools",
        "",
        "--strict-mcp-config",
        "--no-session-persistence",
        "noop",
    ];
    let claude_command = skill_sync_manager_lib::variant_verification::isolated_command(
        &claude_binary,
        &claude_args,
        &fix.iso,
    )
    .expect("构造 Claude Code 隔离命令");
    let (init, timed_out, stderr) = capture_claude_init(claude_command, Duration::from_secs(90));
    assert!(!timed_out, "Claude Code 加载超时：{stderr}");
    let init = init.expect("Claude Code 应输出 system init");
    let skills = init["skills"].as_array().expect("init.skills");
    assert!(
        skills
            .iter()
            .any(|skill| skill.as_str() == Some("pdf-tools")),
        "Claude Code init.skills 应含 pdf-tools：{init}"
    );
}

fn replace_installation_with_plain_dir(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            // Windows 上目录链接（含联接）要按目录移除；其他平台的符号链接按文件移除。
            fs::remove_dir(path)
                .or_else(|_| fs::remove_file(path))
                .unwrap();
        } else {
            fs::remove_dir_all(path).unwrap();
        }
    }
    fs::create_dir_all(path).unwrap();
    fs::write(
        path.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: 手工改动\n---\n",
    )
    .unwrap();
}

#[test]
fn distribution_confirm_rejects_stale_preview_after_target_changes() {
    let (fix, _r1, _r2) = prepare_r1_to_r2_scenario();
    let preview_output = run_owned(&distribute_args(false), &fix.iso);
    let preview = json_stdout(&preview_output, "S6 preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    assert_eq!(item(&preview, "pdf-tools@qoderCn")["action"], "install");
    assert_eq!(item(&preview, "pdf-tools@trae")["action"], "update");

    replace_installation_with_plain_dir(&fix.iso.join("home/.qoder-cn/skills/pdf-tools"));
    replace_installation_with_plain_dir(&fix.iso.join("home/.trae/skills/pdf-tools"));
    let after_manual_change = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let args = confirm_args(distribute_args(false), preview_id, &[]);
    let output = run_owned(&args, &fix.iso);
    assert_eq!(output.status.code(), Some(1), "旧预览编号应被拒绝");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for expected in ["预览编号已失效", "需要重新确认", "新的预览编号"] {
        assert!(
            stderr.contains(expected),
            "stderr 缺少 {expected}：{stderr}"
        );
    }
    assert!(
        output.stdout.is_empty(),
        "预览失效错误时 stdout 应为空：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        after_manual_change,
        "预览失效确认不得写入隔离根"
    );

    let renewed_output = run_owned(&distribute_args(false), &fix.iso);
    let renewed = json_stdout(&renewed_output, "S6 renewed preview");
    let qoder_cn = item(&renewed, "pdf-tools@qoderCn");
    assert_eq!(qoder_cn["status"], "skipped");
    assert!(
        qoder_cn["reason"]
            .as_str()
            .expect("qoderCn reason")
            .contains("目标目录已存在"),
        "qoderCn reason：{qoder_cn}"
    );
    let trae = item(&renewed, "pdf-tools@trae");
    assert_eq!(trae["status"], "blocked");
    assert!(
        trae["reason"]
            .as_str()
            .expect("trae reason")
            .contains("不一致"),
        "trae reason：{trae}"
    );
}

#[cfg(unix)]
fn s7_args() -> Vec<String> {
    vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--target".to_string(),
        "qoderCn".to_string(),
        "--json".to_string(),
    ]
}

#[test]
#[cfg(unix)]
fn distribution_item_failure_preserves_that_item_and_does_not_stop_others() {
    let (fix, r1, _r2) = prepare_r1_to_r2_scenario();
    let trae_path = fix.iso.join("home/.trae/skills/pdf-tools");
    let link_before = fs::read_link(&trae_path).expect("trae 初始应为链接安装");
    let records_before_output = run(&["library-installs", "--json"], &fix.iso);
    let records_before = json_stdout(&records_before_output, "S7 records before");

    let preview_output = run_owned(&s7_args(), &fix.iso);
    let preview = json_stdout(&preview_output, "S7 preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let trae_skills = fix.iso.join("home/.trae/skills");
    let _guard = make_read_only(&trae_skills);
    let args = confirm_args(s7_args(), preview_id, &[]);
    let output = confirm::write(|| run_owned(&args, &fix.iso));
    let result = json_stdout(&output, "S7 confirm");

    let trae = item(&result, "pdf-tools@trae");
    assert_eq!(trae["result"], "failed");
    assert_eq!(trae["status"], "failed");
    assert!(
        trae["reason"]
            .as_str()
            .expect("failed reason")
            .contains("更新失败"),
        "trae failed reason：{trae}"
    );
    let qoder_cn = item(&result, "pdf-tools@qoderCn");
    assert_eq!(qoder_cn["result"], "succeeded");
    assert_eq!(qoder_cn["status"], "installed");
    assert_eq!(result["summary"]["succeeded"], 1);
    assert_eq!(result["summary"]["failed"], 1);

    assert_eq!(
        fs::read_link(&trae_path).expect("失败项链接节点应保留"),
        link_before,
        "失败项链接目标不得变化"
    );
    assert_eq!(
        full_snapshot(&trae_path, &[]),
        revision_content_snapshot(&fix.iso, &r1),
        "失败项内容应仍是 R1"
    );
    let records_after_output = run(&["library-installs", "--json"], &fix.iso);
    let records_after = json_stdout(&records_after_output, "S7 records after");
    let before_trae = records_before["installs"]
        .as_array()
        .expect("before installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("before trae record");
    let after_trae = records_after["installs"]
        .as_array()
        .expect("after installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("after trae record");
    assert_eq!(after_trae, before_trae, "失败项安装记录不得变化");
    let leftovers: Vec<String> = fs::read_dir(&trae_skills)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(".skills-manager-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "失败项目录不得残留临时项：{leftovers:?}"
    );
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
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"distribution-test","version":"0"}}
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
fn unconfirmed_previews_and_invalid_confirmation_write_nothing() {
    let fix = fixture();
    migrate(&fix.iso);
    let revision = general_revision(&fix.iso, "pdf-tools");
    for target in ["qoderCn", "trae", "qoder"] {
        verify_revision(&fix.iso, &revision, target);
    }
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let install_preview_output = run_owned(&install_args(&["qoderCn"]), &fix.iso);
    let install_preview = json_stdout(&install_preview_output, "S8 library-install preview");
    assert_eq!(install_preview["executed"], false);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "library-install 预览不得写入"
    );

    let distribute_preview_output = run_owned(&distribute_args(true), &fix.iso);
    let cli_preview = json_stdout(&distribute_preview_output, "S8 library-distribute preview");
    assert_eq!(cli_preview["executed"], false);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "library-distribute 预览不得写入"
    );

    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    assert!(
        tools["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .any(|tool| tool["name"] == "preview_distribution"),
        "tools/list 应包含 preview_distribution：{tools}"
    );
    let response = mcp.call_tool(
        "preview_distribution",
        json!({
            "name":"pdf-tools",
            "targets":["qoderCn","trae"],
            "removes":["qoder"]
        }),
    );
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_preview = mcp_result_json(&response);
    drop(mcp);
    assert_eq!(
        mcp_preview,
        confirm::plain_preview(&cli_preview),
        "MCP preview_distribution 应与 CLI library-distribute --json 完全相同"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "MCP 预览不得写入"
    );

    let mut yes_args = install_args(&["qoderCn"]);
    let json_position = yes_args
        .iter()
        .position(|arg| arg == "--json")
        .expect("--json");
    yes_args.insert(json_position, "--yes".to_string());
    let output = run_owned(&yes_args, &fix.iso);
    assert_eq!(output.status.code(), Some(1), "--yes 应退出 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--preview-id"),
        "--yes 错误应提示 --preview-id：{stderr}"
    );
    assert!(output.stdout.is_empty(), "--yes 错误 stdout 应为空");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "--yes 拒绝不得写入"
    );

    let bogus_id = format!("dp-{}", "0".repeat(32));
    let bogus_args = confirm_install_args(install_args(&["qoderCn"]), &bogus_id);
    let output = run_owned(&bogus_args, &fix.iso);
    assert_eq!(output.status.code(), Some(1), "伪造预览编号应退出 1");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("预览编号已失效"),
        "伪造编号错误：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty(), "伪造编号错误 stdout 应为空");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "伪造预览编号拒绝不得写入"
    );
}

#[test]
fn distribution_preview_and_mcp_preview_are_refused_before_migration() {
    let fix = fixture();
    let before = full_snapshot(&fix.iso, &[]);
    let args = distribute_args(false);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run(&refs, &fix.iso);
    assert_eq!(
        output.status.code(),
        Some(1),
        "迁移前 library-distribute 应退出 1"
    );
    assert!(output.stdout.is_empty(), "迁移前 stdout 应为空");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("请先完成迁移"),
        "迁移前 CLI 错误：{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool(
        "preview_distribution",
        json!({"name":"pdf-tools","targets":["qoderCn"]}),
    );
    assert_eq!(
        response["result"]["isError"],
        json!(true),
        "迁移前 MCP preview_distribution 应拒绝：{response}"
    );
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 错误文本");
    assert!(text.contains("请先完成迁移"), "迁移前 MCP 错误文本：{text}");
    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "迁移前 CLI/MCP 分发预览不得写入任何内容"
    );
}

#[cfg(unix)]
struct ReadonlyScriptsGuard {
    skills_dir: PathBuf,
    install_path: PathBuf,
    mode: u32,
}

#[cfg(unix)]
impl Drop for ReadonlyScriptsGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let restore = |path: &Path| {
            if path.is_dir() {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(self.mode));
            }
        };
        if fs::symlink_metadata(&self.install_path)
            .map(|meta| !meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            restore(&self.install_path.join("scripts"));
        }
        if let Ok(entries) = fs::read_dir(&self.skills_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(".skills-manager-old-")
                    || name.starts_with(".skills-manager-remove-")
                {
                    restore(&entry.path().join("scripts"));
                }
            }
        }
    }
}

#[cfg(unix)]
fn make_scripts_read_only_with_cleanup_guard(
    skills_dir: &Path,
    install_path: &Path,
) -> ReadonlyScriptsGuard {
    use std::os::unix::fs::PermissionsExt;
    let scripts = install_path.join("scripts");
    let mode = fs::metadata(&scripts).unwrap().permissions().mode();
    fs::set_permissions(&scripts, fs::Permissions::from_mode(0o555)).unwrap();
    ReadonlyScriptsGuard {
        skills_dir: skills_dir.to_path_buf(),
        install_path: install_path.to_path_buf(),
        mode,
    }
}

#[cfg(unix)]
fn prepare_copy_install_with_readonly_scripts(
    target: &str,
) -> (Fixture, String, PathBuf, PathBuf, ReadonlyScriptsGuard) {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &r1, target);
    let installed =
        install_confirmed_with_fail_point(&fix.iso, &[target], Some("distribution:link"));
    assert_eq!(
        item(&installed, &format!("pdf-tools@{target}"))["method"],
        "copy"
    );
    let (skills_dir, install_path) = match target {
        "trae" => (
            fix.iso.join("home/.trae/skills"),
            fix.iso.join("home/.trae/skills/pdf-tools"),
        ),
        "qoderCn" => (
            fix.iso.join("home/.qoder-cn/skills"),
            fix.iso.join("home/.qoder-cn/skills/pdf-tools"),
        ),
        other => panic!("未配置的 F1 目标 {other}"),
    };
    let guard = make_scripts_read_only_with_cleanup_guard(&skills_dir, &install_path);
    (fix, r1, skills_dir, install_path, guard)
}

#[cfg(unix)]
fn confirm_distribution_preview(fix: &Fixture, args: Vec<String>, extra: &[&str]) -> Value {
    let preview_output = run_owned(&args, &fix.iso);
    let preview = json_stdout(&preview_output, "F1 preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = confirm_args(args, preview_id, extra);
    let output = confirm::write(|| run_owned(&confirm, &fix.iso));
    json_stdout(&output, "F1 confirm")
}

#[test]
#[cfg(unix)]
fn cleanup_failure_after_update_or_remove_keeps_new_state_and_reports_leftover() {
    let (fix, r1, skills_dir, install_path, _guard) =
        prepare_copy_install_with_readonly_scripts("trae");
    let r2 = make_r2(&fix.iso, &r1);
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
    json_stdout(&recommend_output, "F1 library-recommend R2");
    verify_revision(&fix.iso, &r2, "trae");
    let result = confirm_distribution_preview(
        &fix,
        vec![
            "library-distribute".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "trae".to_string(),
            "--json".to_string(),
        ],
        &[],
    );
    let update = item(&result, "pdf-tools@trae");
    assert_eq!(update["result"], "succeeded", "更新应成功：{result}");
    assert_eq!(update["status"], "updated", "更新状态：{result}");
    let reason = update["reason"].as_str().expect("清理残留原因");
    assert!(
        reason.contains("未能清理") && reason.contains(".skills-manager-old-"),
        "原因应说明更新残留目录：{reason}"
    );
    assert!(
        fs::read_dir(&skills_dir)
            .unwrap()
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".skills-manager-old-")),
        "更新失败清理后应留下 old 目录"
    );
    let content = revision_content_dir(&fix.iso, &r2);
    assert_eq!(
        fs::canonicalize(&install_path).expect("更新后链接 canonical"),
        fs::canonicalize(content).expect("R2 canonical")
    );
    let record = install_record(&fix.iso, "trae");
    assert_eq!(record["revision"], json!(r2));
    assert_eq!(record["method"], "link");

    let (fix, _r1, skills_dir, install_path, _guard) =
        prepare_copy_install_with_readonly_scripts("trae");
    let result = confirm_distribution_preview(
        &fix,
        vec![
            "library-distribute".to_string(),
            "pdf-tools".to_string(),
            "--remove".to_string(),
            "trae".to_string(),
            "--json".to_string(),
        ],
        &["--select", "pdf-tools@trae"],
    );
    let remove = item(&result, "pdf-tools@trae");
    assert_eq!(remove["result"], "succeeded", "移除应成功：{result}");
    assert_eq!(remove["status"], "removed", "移除状态：{result}");
    let reason = remove["reason"].as_str().expect("清理残留原因");
    assert!(
        reason.contains("未能清理") && reason.contains(".skills-manager-remove-"),
        "原因应说明移除残留目录：{reason}"
    );
    assert!(
        fs::read_dir(&skills_dir)
            .unwrap()
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with(".skills-manager-remove-")),
        "移除失败清理后应留下 remove 目录"
    );
    assert!(!install_path.exists(), "移除后目标路径不应存在");
    let installs = json_stdout(
        &run(&["library-installs", "--json"], &fix.iso),
        "F1 remove installs",
    );
    assert!(
        !installs["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|record| record["target"] == "trae"),
        "移除后不应有 trae 记录：{installs}"
    );
}

#[cfg(unix)]
fn distribute_skill_args(skill: &str, targets: &[&str]) -> Vec<String> {
    let mut args = vec!["library-distribute".to_string(), skill.to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    args
}

#[cfg(unix)]
fn add_source_skill(iso: &Path, source: &Path) -> Value {
    let source = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source, "--json"], iso));
    json_stdout(&output, "library-add symlink source")
}

#[test]
#[cfg(unix)]
fn revision_with_escaping_symlinks_is_blocked_but_internal_links_distribute() {
    let fix = fixture();
    migrate(&fix.iso);

    let sources = fix.iso.join("sources");
    let link_ok = sources.join("link-ok");
    let link_escape = sources.join("link-escape");
    fs::create_dir_all(link_ok.join("docs")).unwrap();
    fs::create_dir_all(link_escape.join("scripts")).unwrap();
    fs::write(
        link_ok.join("SKILL.md"),
        "---\nname: link-ok\ndescription: 内部链接\nversion: \"1.0.0\"\n---\n\nok\n",
    )
    .unwrap();
    fs::write(link_ok.join("docs/guide.md"), "guide-content\n").unwrap();
    fs::write(
        link_escape.join("SKILL.md"),
        "---\nname: link-escape\ndescription: 越界链接\nversion: \"1.0.0\"\n---\n\nescape\n",
    )
    .unwrap();
    let outside = fix.iso.join("outside.txt");
    fs::write(&outside, "outside-content\n").unwrap();
    std::os::unix::fs::symlink("guide.md", link_ok.join("docs/alias.md")).unwrap();
    std::os::unix::fs::symlink("docs/guide.md", link_ok.join("top-alias.md")).unwrap();
    std::os::unix::fs::symlink(&outside, link_escape.join("leak-abs")).unwrap();
    std::os::unix::fs::symlink("../../outside.txt", link_escape.join("scripts/leak-rel")).unwrap();
    std::os::unix::fs::symlink("SKILL.md", link_escape.join("ok-alias.md")).unwrap();

    let escape_add = add_source_skill(&fix.iso, &link_escape);
    let ok_add = add_source_skill(&fix.iso, &link_ok);
    assert_eq!(escape_add["status"], "added");
    assert_eq!(ok_add["status"], "added");
    let escape_revision = escape_add["revision"].as_str().expect("escape revision");
    let ok_revision = ok_add["revision"].as_str().expect("ok revision");
    assert_eq!(general_revision(&fix.iso, "link-escape"), escape_revision);
    assert_eq!(general_revision(&fix.iso, "link-ok"), ok_revision);

    let escape_content = revision_content_dir(&fix.iso, escape_revision);
    assert_eq!(
        fs::read_link(escape_content.join("leak-abs")).expect("leak-abs 应保留为链接"),
        outside
    );
    assert_eq!(
        fs::read_link(escape_content.join("scripts/leak-rel")).expect("leak-rel 应保留为链接"),
        PathBuf::from("../../outside.txt")
    );
    assert_eq!(
        fs::read_link(escape_content.join("ok-alias.md")).expect("ok-alias 应保留为链接"),
        PathBuf::from("SKILL.md")
    );
    let ok_content = revision_content_dir(&fix.iso, ok_revision);
    assert_eq!(
        fs::read_link(ok_content.join("docs/alias.md")).expect("alias 应保留为链接"),
        PathBuf::from("guide.md")
    );
    assert_eq!(
        fs::read_link(ok_content.join("top-alias.md")).expect("top alias 应保留为链接"),
        PathBuf::from("docs/guide.md")
    );

    for target in ["trae", "qoder"] {
        verify_revision(&fix.iso, escape_revision, target);
    }
    verify_revision(&fix.iso, ok_revision, "trae");

    let escape_args = distribute_skill_args("link-escape", &["trae", "qoder"]);
    let preview_output = run_owned(&escape_args, &fix.iso);
    let preview = json_stdout(&preview_output, "link-escape distribute preview");
    let expected_links = json!([
        {"path": "leak-abs", "target": outside.to_string_lossy()},
        {"path": "scripts/leak-rel", "target": "../../outside.txt"},
    ]);
    for target in ["trae", "qoder"] {
        let entry = item(&preview, &format!("link-escape@{target}"));
        assert_eq!(entry["status"], "blocked", "{target} 应阻断：{entry}");
        assert_eq!(entry["selectable"], false, "{target} 不可选择");
        assert_eq!(entry["defaultSelected"], false, "{target} 默认不选");
        assert_eq!(
            entry["outsideLinks"], expected_links,
            "{target} 越界链接清单"
        );
        let reason = entry["reason"].as_str().expect("blocked reason");
        assert!(
            reason.contains("指向修订内容之外的符号链接"),
            "reason 应说明越界链接：{reason}"
        );
        assert!(
            reason.contains("leak-abs"),
            "reason 应含 leak-abs：{reason}"
        );
        assert!(
            reason.contains("scripts/leak-rel"),
            "reason 应含 scripts/leak-rel：{reason}"
        );
        assert!(
            !reason.contains("ok-alias.md"),
            "内部链接不应列入 reason：{reason}"
        );
    }

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let before_select = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let select_args = confirm_args(
        escape_args.clone(),
        preview_id,
        &["--select", "link-escape@trae"],
    );
    let select_output = run_owned(&select_args, &fix.iso);
    assert!(
        !select_output.status.success(),
        "不可执行项不应允许 --select：{}",
        String::from_utf8_lossy(&select_output.stdout)
    );
    assert!(
        select_output.stdout.is_empty(),
        "拒绝 --select 时 stdout 应为空"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_select,
        "拒绝 --select 不得写入隔离根"
    );

    let default_args = confirm_args(escape_args, preview_id, &[]);
    let default_output = confirm::write(|| run_owned(&default_args, &fix.iso));
    let default_confirm = json_stdout(&default_output, "link-escape default confirm");
    for target in ["trae", "qoder"] {
        let entry = item(&default_confirm, &format!("link-escape@{target}"));
        assert_eq!(entry["result"], "skipped", "{target} 默认确认应跳过");
    }
    assert!(
        !fix.iso.join("home/.trae/skills/link-escape").exists(),
        "trae 不应安装 link-escape"
    );
    assert!(
        !fix.iso.join("home/.qoder/skills/link-escape").exists(),
        "qoder 不应安装 link-escape"
    );
    assert!(
        !fix.iso.join("data/library-installs.json").exists(),
        "没有成功分发时不应写安装记录"
    );

    let install_output = run(
        &[
            "library-install",
            "link-escape",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let install_preview = json_stdout(&install_output, "link-escape library-install preview");
    let install_item = item(&install_preview, "link-escape@trae");
    assert_eq!(install_item["status"], "blocked");
    assert_eq!(install_item["selectable"], false);
    assert_eq!(install_item["outsideLinks"], expected_links);

    let ok_args = distribute_skill_args("link-ok", &["trae"]);
    let ok_preview_output = run_owned(&ok_args, &fix.iso);
    let ok_preview = json_stdout(&ok_preview_output, "link-ok preview");
    let ok_item = item(&ok_preview, "link-ok@trae");
    assert_eq!(ok_item["status"], "ready", "内部链接不应阻断：{ok_item}");
    assert_eq!(ok_item["selectable"], true);
    let ok_preview_id = ok_preview["previewId"].as_str().expect("ok previewId");
    let ok_confirm_args = confirm_args(ok_args, ok_preview_id, &[]);
    let ok_confirm_output = confirm::write(|| run_owned(&ok_confirm_args, &fix.iso));
    let ok_confirm = json_stdout(&ok_confirm_output, "link-ok confirm");
    let installed = item(&ok_confirm, "link-ok@trae");
    assert_eq!(
        installed["result"], "succeeded",
        "link-ok 应安装：{ok_confirm}"
    );
    assert_eq!(
        installed["method"], "link",
        "link-ok 应链接安装：{ok_confirm}"
    );
    let installed_path = fix.iso.join("home/.trae/skills/link-ok");
    assert_eq!(
        fs::read_to_string(installed_path.join("docs/alias.md")).expect("读取 docs alias"),
        "guide-content\n"
    );
    assert_eq!(
        fs::read_to_string(installed_path.join("top-alias.md")).expect("读取 top alias"),
        "guide-content\n"
    );
}
