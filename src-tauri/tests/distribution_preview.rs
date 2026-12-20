//! 工单 17 S1：统一分发预览按 Harness 分组，确认时只执行勾选项。

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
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
    for target in ["opencode", "trae", "cursor"] {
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
        "opencode".to_string(),
        "--target".to_string(),
        "trae".to_string(),
    ];
    if rm {
        args.push("--remove".to_string());
        args.push("cursor".to_string());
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
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }

    let installed = install_confirmed(&fix.iso, &["trae", "cursor"]);
    assert_eq!(installed["executed"], true);
    let trae_records_before = run(&["library-installs", "--json"], &fix.iso);
    let trae_records_before = json_stdout(&trae_records_before, "library-installs before");

    let r2 = make_r2(&fix.iso, &r1);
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
    for target in ["opencode", "trae", "cursor"] {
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
    assert_eq!(groups[0]["target"], "opencode");
    assert_eq!(groups[0]["items"], json!(["pdf-tools@opencode"]));
    assert_eq!(groups[1]["target"], "trae");
    assert_eq!(groups[1]["items"], json!(["pdf-tools@trae"]));
    assert_eq!(groups[2]["target"], "cursor");
    assert_eq!(groups[2]["items"], json!(["pdf-tools@cursor"]));
    for (id, action, default_selected) in [
        ("pdf-tools@opencode", "install", true),
        ("pdf-tools@trae", "update", true),
        ("pdf-tools@cursor", "remove", false),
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
        &[
            "--deselect",
            "pdf-tools@trae",
            "--select",
            "pdf-tools@cursor",
        ],
    );
    let first_output = run_owned(&first_args, &fix.iso);
    let first = json_stdout(&first_output, "library-distribute first confirm");
    assert_eq!(first["executed"], true);
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.config/opencode/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "opencode 应安装 R2 内容"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.trae/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r1),
        "未勾选的 trae 应仍是 R1 内容"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.cursor/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r1),
        "默认未勾选的 cursor 应仍是 R1 内容"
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
            .any(|record| record["target"] == "cursor" && record["revision"] == r1),
        "cursor 记录应保留"
    );

    let second_output = run_owned(&distribute_args(true), &fix.iso);
    let second = json_stdout(&second_output, "library-distribute second preview");
    let second_id = second["previewId"].as_str().expect("second previewId");
    assert_ne!(second_id, preview_id, "第二次预览编号应不同");
    let second_args = confirm_args(
        distribute_args(true),
        second_id,
        &["--select", "pdf-tools@cursor"],
    );
    let second_confirm_output = run_owned(&second_args, &fix.iso);
    let confirmed = json_stdout(&second_confirm_output, "library-distribute second confirm");
    assert_eq!(confirmed["executed"], true);
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.trae/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "trae 应更新到 R2 内容"
    );
    assert!(
        !fix.iso.join("home/.cursor/skills/pdf-tools").exists(),
        "勾选的 cursor 移除项应删除目录"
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
        !installs.iter().any(|record| record["target"] == "cursor"),
        "cursor 安装记录应删除"
    );
}

fn prepare_r1_to_r2_scenario() -> (Fixture, String, String) {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_confirmed(&fix.iso, &["trae", "cursor"]);
    assert_eq!(installed["executed"], true);
    let r2 = make_r2(&fix.iso, &r1);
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
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r2, target);
    }
    (fix, r1, r2)
}

#[test]
fn distribution_preview_includes_cause_diff_and_grouped_human_output() {
    let (fix, r1, r2) = prepare_r1_to_r2_scenario();
    let preview_output = run_owned(&distribute_args(true), &fix.iso);
    let preview = json_stdout(&preview_output, "library-distribute S2 preview");

    let install = item(&preview, "pdf-tools@opencode");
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

    let remove = item(&preview, "pdf-tools@cursor");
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
        "OpenCode（opencode）",
        "Trae（trae）",
        "Cursor（cursor）",
        "[x] pdf-tools@opencode",
        "[x] pdf-tools@trae",
        "[ ] pdf-tools@cursor",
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
                "id": format!("cursor:{}", shared.display()),
                "name": "Cursor",
                "type": "cursor",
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
    let promote_output = run(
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
    );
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
        "cursor".to_string(),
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
    verify_revision(&fix.iso, &general, "cursor");
    let (trae_revision, marker) = promote_trae_dedicated_revision(&fix.iso, &general);
    assert_ne!(general, trae_revision);

    let preview_output = run_owned(&conflict_distribute_args(), &fix.iso);
    let preview = json_stdout(&preview_output, "conflict preview");
    let conflicts = preview["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1, "应有一个同目录冲突：{preview}");
    assert_eq!(
        conflicts[0]["items"],
        json!(["pdf-tools@cursor", "pdf-tools@trae"])
    );
    for id in ["pdf-tools@cursor", "pdf-tools@trae"] {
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
    assert_eq!(item(&preview, "pdf-tools@cursor")["variant"], "general");
    assert_eq!(item(&preview, "pdf-tools@trae")["variant"], "trae-only");
    assert_eq!(
        item(&preview, "pdf-tools@trae")["revision"],
        json!(trae_revision)
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");

    for extra in [
        Vec::new(),
        vec!["--select", "pdf-tools@cursor", "--select", "pdf-tools@trae"],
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
    let output = run_owned(&args, &fix.iso);
    let result = json_stdout(&output, "conflict selected confirm");
    assert_eq!(result["executed"], true);
    let cursor = item(&result, "pdf-tools@cursor");
    assert_eq!(cursor["result"], "skipped");
    assert_eq!(cursor["status"], "skipped");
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
    let cursor_skills = fix.iso.join("home/.cursor/skills");
    let _guard = make_read_only(&cursor_skills);
    let args = confirm_args(
        distribute_args(true),
        preview_id,
        &[
            "--deselect",
            "pdf-tools@trae",
            "--select",
            "pdf-tools@cursor",
        ],
    );
    let output = run_owned(&args, &fix.iso);
    let result = json_stdout(&output, "S4 confirm");
    assert_eq!(result["executed"], true);
    assert_eq!(item(&result, "pdf-tools@opencode")["result"], "succeeded");
    assert_eq!(item(&result, "pdf-tools@opencode")["status"], "installed");
    assert_eq!(item(&result, "pdf-tools@trae")["result"], "skipped");
    assert_eq!(item(&result, "pdf-tools@trae")["status"], "skipped");
    assert_eq!(item(&result, "pdf-tools@cursor")["result"], "failed");
    assert_eq!(item(&result, "pdf-tools@cursor")["status"], "failed");
    assert!(
        item(&result, "pdf-tools@cursor")["reason"]
            .as_str()
            .expect("failed reason")
            .contains("移除失败"),
        "失败项应有原因：{}",
        item(&result, "pdf-tools@cursor")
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
    let cursor_skills = fix.iso.join("home/.cursor/skills");
    let _guard = make_read_only(&cursor_skills);
    let mut args = distribute_args(true);
    assert_eq!(args.pop().as_deref(), Some("--json"));
    args.extend([
        "--preview-id".to_string(),
        preview_id.to_string(),
        "--deselect".to_string(),
        "pdf-tools@trae".to_string(),
        "--select".to_string(),
        "pdf-tools@cursor".to_string(),
    ]);
    let output = run_owned(&args, &fix.iso);
    assert!(
        output.status.success(),
        "逐项失败不应让确认命令失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for (id, label) in [
        ("pdf-tools@opencode", "结果：成功"),
        ("pdf-tools@trae", "结果：跳过"),
        ("pdf-tools@cursor", "结果：失败"),
    ] {
        let item_pos = stdout
            .find(id)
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
