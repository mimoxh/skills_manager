//! 工单 19：本机修改检测、保留、存回与目录冲突保护的公开验收测试。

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

fn run_owned_with_fail_point(args: &[String], iso: &Path, fail_point: &str) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut command = Command::new(BIN);
    command
        .args(&refs)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", fail_point)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.output().expect("启动程序失败")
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

fn install_copy_confirmed(iso: &Path, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned_with_fail_point(&args, iso, "distribution:link");
    let preview = json_stdout(&preview_output, "library-install preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    args.insert(args.len() - 1, "--preview-id".to_string());
    args.insert(args.len() - 1, preview_id);
    let confirm_output = run_owned_with_fail_point(&args, iso, "distribution:link");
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

fn recommend_revision(iso: &Path, revision: &str) {
    let output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--variant",
            "general",
            "--revision",
            revision,
            "--json",
        ],
        iso,
    );
    json_stdout(&output, "library-recommend");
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

fn distribute_args() -> Vec<String> {
    vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--json".to_string(),
    ]
}

fn confirm_args(mut args: Vec<String>, preview_id: &str, extra: &[&str]) -> Vec<String> {
    assert_eq!(args.pop().as_deref(), Some("--json"));
    args.push("--preview-id".to_string());
    args.push(preview_id.to_string());
    for value in extra {
        args.push((*value).to_string());
    }
    args.push("--json".to_string());
    args
}

fn prepare_copy_installs() -> (Fixture, String) {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_copy_confirmed(&fix.iso, &["trae", "cursor"]);
    assert_eq!(installed["executed"], true);
    let records_output = run(&["library-installs", "--json"], &fix.iso);
    let records = json_stdout(&records_output, "library-installs");
    for target in ["trae", "cursor"] {
        let record = records["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .find(|record| record["target"] == target)
            .expect("安装记录");
        assert_eq!(record["method"], json!("copy"), "{target} 应为 copy 安装");
    }
    (fix, r1)
}

fn hand_edit_trae(iso: &Path) {
    let skill_md = iso.join("home/.trae/skills/pdf-tools/SKILL.md");
    let mut text = fs::read_to_string(&skill_md).unwrap();
    text.push_str("本机手工修改\n");
    fs::write(skill_md, text).unwrap();
}

#[test]
fn locally_modified_install_is_paused_while_other_targets_update() {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    let trae_dir = fix.iso.join("home/.trae/skills/pdf-tools");
    let trae_after_edit = full_snapshot(&trae_dir, &[]);
    let records_before_output = run(&["library-installs", "--json"], &fix.iso);
    let records_before = json_stdout(&records_before_output, "library-installs before");
    let trae_record_before = records_before["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("trae 记录")
        .clone();

    let r2 = make_r2(&fix.iso, &r1);
    recommend_revision(&fix.iso, &r2);
    for target in ["trae", "cursor"] {
        verify_revision(&fix.iso, &r2, target);
    }

    let preview_output = run_owned(&distribute_args(), &fix.iso);
    let preview = json_stdout(&preview_output, "library-distribute preview");
    let trae = item(&preview, "pdf-tools@trae");
    assert_eq!(trae["status"], "blocked", "trae 应暂停：{trae}");
    assert_eq!(trae["selectable"], false);
    assert_eq!(trae["localEdit"]["state"], "localModified");
    assert_eq!(trae["localEdit"]["label"], "本机已修改");
    assert!(
        trae["reason"]
            .as_str()
            .expect("trae reason")
            .contains("本机已修改"),
        "trae reason 应说明本机已修改：{trae}"
    );
    let cursor = item(&preview, "pdf-tools@cursor");
    assert_eq!(cursor["action"], "update");
    assert_eq!(cursor["status"], "ready");

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm_output = run_owned(&confirm_args(distribute_args(), preview_id, &[]), &fix.iso);
    let confirmed = json_stdout(&confirm_output, "library-distribute confirm");
    let cursor_result = item(&confirmed, "pdf-tools@cursor");
    assert_eq!(cursor_result["result"], "succeeded");
    assert_eq!(cursor_result["status"], "updated");
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.cursor/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "cursor 应更新到 R2"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_after_edit,
        "trae 本机修改内容必须逐字节保持不变"
    );
    let records_after_output = run(&["library-installs", "--json"], &fix.iso);
    let records_after = json_stdout(&records_after_output, "library-installs after");
    let trae_record_after = records_after["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("trae 记录");
    assert_eq!(
        *trae_record_after, trae_record_before,
        "trae 安装记录不得变化"
    );
    let cursor_record = records_after["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "cursor")
        .expect("cursor 记录");
    assert_eq!(cursor_record["revision"], json!(r2));
}

#[test]
fn local_edits_lists_paused_item_with_diff_and_options() {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    fs::write(
        fix.iso.join("home/.trae/skills/pdf-tools/notes-local.txt"),
        "本机新增\n",
    )
    .unwrap();
    let before_listing = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-local-edits");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1, "只有 trae 应列入本机修改：{listing}");
    let entry = &installs[0];
    assert_eq!(entry["id"], "pdf-tools@trae");
    assert_eq!(entry["skill"], "pdf-tools");
    assert_eq!(entry["target"], "trae");
    assert_eq!(entry["state"], "localModified");
    assert_eq!(entry["label"], "本机已修改");
    assert_eq!(entry["revision"], json!(r1));
    assert!(
        entry["diff"]["modified"]
            .as_array()
            .expect("modified")
            .iter()
            .any(|path| path == "SKILL.md"),
        "diff.modified 应含 SKILL.md：{entry}"
    );
    assert!(
        entry["diff"]["added"]
            .as_array()
            .expect("added")
            .iter()
            .any(|path| path == "notes-local.txt"),
        "diff.added 应含 notes-local.txt：{entry}"
    );
    assert_eq!(entry["options"], json!(["keep", "save", "replace"]));
    assert!(
        !installs.iter().any(|entry| entry["target"] == "cursor"),
        "未修改的 cursor 不应列出：{listing}"
    );
    assert_eq!(listing["revisions"], json!([]));
    assert_eq!(listing["backups"], json!([]));

    let filtered = run(
        &["library-local-edits", "--skill", "other", "--json"],
        &fix.iso,
    );
    let filtered = json_stdout(&filtered, "library-local-edits filtered");
    assert_eq!(filtered["installs"], json!([]));

    let human = run(&["library-local-edits"], &fix.iso);
    assert!(
        human.status.success(),
        "人类输出应成功：{}",
        String::from_utf8_lossy(&human.stderr)
    );
    assert!(
        String::from_utf8_lossy(&human.stdout).contains("本机已修改"),
        "人类输出应含本机已修改：{}",
        String::from_utf8_lossy(&human.stdout)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_listing,
        "library-local-edits 必须只读，不得写入隔离根"
    );
}

fn changed_snapshot_keys(
    before: &BTreeMap<String, SnapEntry>,
    after: &BTreeMap<String, SnapEntry>,
) -> Vec<String> {
    before
        .keys()
        .chain(after.keys())
        .filter(|key| before.get(*key) != after.get(*key))
        .cloned()
        .collect()
}

fn assert_zero_writes(
    output: &Output,
    label: &str,
    iso: &Path,
    before: &BTreeMap<String, SnapEntry>,
) {
    assert_eq!(
        output.status.code(),
        Some(1),
        "{label} 应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        full_snapshot(iso, &CACHE_EXCLUDES),
        *before,
        "{label} 失败时必须零写入"
    );
}

#[test]
fn keep_turns_item_local_managed_and_distribution_never_overwrites_it() {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    let trae_dir = fix.iso.join("home/.trae/skills/pdf-tools");
    let trae_after_edit = full_snapshot(&trae_dir, &[]);
    let installs_json_before = fs::read(fix.iso.join("data/library-installs.json")).unwrap();
    let before_keep = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let keep = run(
        &[
            "library-local-keep",
            "pdf-tools",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let kept = json_stdout(&keep, "library-local-keep");
    assert_eq!(kept["status"], "kept");
    let after_keep = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let changed = changed_snapshot_keys(&before_keep, &after_keep);
    assert!(
        !changed.is_empty()
            && changed
                .iter()
                .all(|key| key == "data/local-edits" || key.starts_with("data/local-edits/")),
        "keep 只应写 data/local-edits：{changed:?}"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_after_edit,
        "keep 不得改动 Harness 目录"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/library-installs.json")).unwrap(),
        installs_json_before,
        "keep 不得改动安装记录"
    );

    let r2 = make_r2(&fix.iso, &r1);
    recommend_revision(&fix.iso, &r2);
    for target in ["trae", "cursor"] {
        verify_revision(&fix.iso, &r2, target);
    }
    let preview_output = run_owned(&distribute_args(), &fix.iso);
    let preview = json_stdout(&preview_output, "kept distribution preview");
    let trae = item(&preview, "pdf-tools@trae");
    assert_eq!(trae["action"], "keep");
    assert_eq!(trae["status"], "skipped");
    assert_eq!(trae["selectable"], false);
    assert_eq!(trae["localEdit"]["state"], "kept");
    assert_eq!(trae["localEdit"]["label"], "本机自管");
    assert!(
        trae["reason"]
            .as_str()
            .expect("trae reason")
            .contains("本机自管"),
        "trae reason 应说明本机自管：{trae}"
    );
    let cursor = item(&preview, "pdf-tools@cursor");
    assert_eq!(cursor["action"], "update");
    assert_eq!(cursor["status"], "ready");

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let before_invalid = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let invalid = run_owned(
        &confirm_args(
            distribute_args(),
            preview_id,
            &["--select", "pdf-tools@trae"],
        ),
        &fix.iso,
    );
    assert_zero_writes(&invalid, "选择本机自管项", &fix.iso, &before_invalid);

    let confirm_output = run_owned(&confirm_args(distribute_args(), preview_id, &[]), &fix.iso);
    let confirmed = json_stdout(&confirm_output, "kept distribution confirm");
    assert_eq!(item(&confirmed, "pdf-tools@cursor")["result"], "succeeded");
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.cursor/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "cursor 应正常更新"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_after_edit,
        "本机自管的 trae 不得被覆盖"
    );

    let remove_preview = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--remove",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let remove_preview = json_stdout(&remove_preview, "kept remove preview");
    let remove_item = item(&remove_preview, "pdf-tools@trae");
    assert_eq!(remove_item["status"], "blocked");
    assert_eq!(remove_item["selectable"], false);
    assert!(
        remove_item["reason"]
            .as_str()
            .expect("remove reason")
            .contains("本机自管的内容不会被移除"),
        "remove reason：{remove_item}"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "library-local-edits after keep");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1, "只有 trae 应列为本机自管：{listing}");
    assert_eq!(installs[0]["id"], "pdf-tools@trae");
    assert_eq!(installs[0]["state"], "kept");
    assert_eq!(installs[0]["label"], "本机自管");
    assert_eq!(installs[0]["options"], json!(["save", "replace"]));

    for args in [
        vec![
            "library-local-keep",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        vec![
            "library-local-keep",
            "unknown",
            "--target",
            "trae",
            "--json",
        ],
        vec![
            "library-local-keep",
            "pdf-tools",
            "--target",
            "opencode",
            "--json",
        ],
    ] {
        let before_failure = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
        let output = run(&args, &fix.iso);
        assert_zero_writes(&output, "非法 keep", &fix.iso, &before_failure);
        if args[3] == "cursor" {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("没有本机修改"),
                "未修改安装的 keep 应说明没有本机修改：{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn save_copies_local_content_into_draft_that_must_pass_verification() {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    let trae_dir = fix.iso.join("home/.trae/skills/pdf-tools");
    let trae_after_edit = full_snapshot(&trae_dir, &[]);
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let before_listing = run(&["library-local-edits", "--json"], &fix.iso);
    let before_listing = json_stdout(&before_listing, "local edits before save");
    let current_fingerprint = before_listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@trae")
        .expect("trae local edit")["currentFingerprint"]
        .as_str()
        .expect("currentFingerprint")
        .to_string();

    let save = run(
        &[
            "library-local-save",
            "pdf-tools",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let saved = json_stdout(&save, "library-local-save");
    assert_eq!(saved["status"], "saved");
    let draft_id = saved["draft"]["id"].as_str().expect("draft id").to_string();
    assert_eq!(saved["draft"]["fingerprint"], json!(current_fingerprint));
    assert_eq!(saved["draft"]["source"]["kind"], "revision");
    assert_eq!(saved["draft"]["source"]["revision"], json!(r1));
    assert_eq!(saved["draft"]["source"]["skill"], "pdf-tools");
    assert_eq!(saved["draft"]["source"]["variant"], "general");
    assert!(
        saved["draft"]["source"]["version"].as_str().is_some(),
        "draft source 应含版本：{saved}"
    );
    let draft_path = PathBuf::from(saved["draft"]["path"].as_str().expect("draft path"));
    assert_eq!(
        full_snapshot(&draft_path, &[]),
        trae_after_edit,
        "草稿内容应与 trae 本机目录一致"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_after_edit,
        "save 不得改动 Harness 目录"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "save 不得改动资源库"
    );

    let before_refused = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let refused = run(&["draft-promote", &draft_id, "--json"], &fix.iso);
    assert_zero_writes(&refused, "未验证 draft-promote", &fix.iso, &before_refused);

    let verify = run(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "trae",
            "--manual",
            "passed",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(json_stdout(&verify, "draft-verify")["status"], "passed");
    let promote = run(&["draft-promote", &draft_id, "--json"], &fix.iso);
    let promoted = json_stdout(&promote, "draft-promote");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["revision"], json!(current_fingerprint));

    let show = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show, "library-show after promote");
    let revision_entry = show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .flat_map(|variant| variant["versions"].as_array().expect("versions").iter())
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .find(|revision| revision["revision"] == current_fingerprint)
        .expect("新修订应出现在 library-show");
    assert!(
        revision_entry["origins"]
            .as_array()
            .expect("origins")
            .iter()
            .any(|origin| origin["derivedFrom"] == r1),
        "新修订 origin 应标出 derivedFrom R1：{revision_entry}"
    );

    let listing = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing, "local edits after save");
    let entry = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@trae")
        .expect("trae local edit after save");
    assert_eq!(entry["state"], "localModified");
    assert!(
        entry["savedDrafts"]
            .as_array()
            .expect("savedDrafts")
            .iter()
            .any(|id| id == &draft_id),
        "savedDrafts 应含草稿 id：{entry}"
    );

    let before_failed_save = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let failed_save = run(
        &[
            "library-local-save",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    assert_zero_writes(
        &failed_save,
        "未修改安装 save",
        &fix.iso,
        &before_failed_save,
    );
}
