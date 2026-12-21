//! 工单 19：本机修改检测、保留、存回与目录冲突保护的公开验收测试。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/native_path.rs"]
mod native_path;
#[path = "support/revision_guard.rs"]
mod revision_guard;

use native_path::{is_link_install, native, COPY_ONLY};
use revision_guard::allow_tampering;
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
    command.entry_output().expect("启动程序失败")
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
        let skills = native(iso.join("home").join(leaf));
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

fn install_copy_confirmed(iso: &Path, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned_with_fail_point(&args, iso, COPY_ONLY);
    let preview = json_stdout(&preview_output, "library-install preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    args.insert(args.len() - 1, "--preview-id".to_string());
    args.insert(args.len() - 1, preview_id);
    let confirm_output = confirm::write(|| run_owned_with_fail_point(&args, iso, COPY_ONLY));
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

fn recommend_revision(iso: &Path, revision: &str) {
    let output = confirm::write(|| {
        run(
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
        )
    });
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
    let skill_md = native(iso.join("home/.trae/skills/pdf-tools/SKILL.md"));
    let mut text = fs::read_to_string(&skill_md).unwrap();
    text.push_str("本机手工修改\n");
    fs::write(skill_md, text).unwrap();
}

#[test]
fn locally_modified_install_is_paused_while_other_targets_update() {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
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
    let confirm_output =
        confirm::write(|| run_owned(&confirm_args(distribute_args(), preview_id, &[]), &fix.iso));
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
    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
    let trae_after_edit = full_snapshot(&trae_dir, &[]);
    let installs_json_before = fs::read(fix.iso.join("data/library-installs.json")).unwrap();
    let before_keep = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "pdf-tools",
                "--target",
                "trae",
                "--json",
            ],
            &fix.iso,
        )
    });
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

    let confirm_output =
        confirm::write(|| run_owned(&confirm_args(distribute_args(), preview_id, &[]), &fix.iso));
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
    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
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
    let promote = confirm::write(|| run(&["draft-promote", &draft_id, "--json"], &fix.iso));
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

fn install_link_confirmed(iso: &Path, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, "library-install link preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    args.insert(args.len() - 1, "--preview-id".to_string());
    args.insert(args.len() - 1, preview_id);
    let confirm_output = confirm::write(|| run_owned(&args, iso));
    json_stdout(&confirm_output, "library-install link confirm")
}

#[test]
fn guarded_states_expose_actionable_reasons_and_correct_labels() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    assert_eq!(
        install_link_confirmed(&fix.iso, &["cursor"])["executed"],
        true
    );
    assert_eq!(
        install_copy_confirmed(&fix.iso, &["opencode", "trae"])["executed"],
        true
    );
    let opencode_skill = fix
        .iso
        .join("home/.config/opencode/skills/pdf-tools/SKILL.md");
    let mut text = fs::read_to_string(&opencode_skill).unwrap();
    text.push_str("本机手工修改\n");
    fs::write(opencode_skill, text).unwrap();
    fs::remove_dir_all(fix.iso.join("home/.trae/skills/pdf-tools")).unwrap();
    let revision_skill = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&r1))
        .join("content/SKILL.md");
    let mut revision_text = fs::read_to_string(&revision_skill).unwrap();
    revision_text.push_str("直接改资源库\n");
    allow_tampering(&fix.iso, &revision_skill);
    fs::write(revision_skill, revision_text).unwrap();

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "corrections listing");
    let installs = listing["installs"].as_array().expect("installs");
    let missing = installs
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@trae")
        .expect("missing entry");
    assert_eq!(missing["state"], "missing");
    assert_eq!(missing["options"], json!([]));
    let library = installs
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@cursor")
        .expect("libraryModified entry");
    assert_eq!(library["state"], "libraryModified");
    assert_eq!(library["label"], "资源库内容被直接修改");
    let local = installs
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@opencode")
        .expect("localModified entry");
    let reason = local["reason"].as_str().expect("local reason");
    for expected in [
        "library-local-keep pdf-tools --target opencode",
        "library-local-save pdf-tools --target opencode",
        "library-distribute pdf-tools --replace opencode",
    ] {
        assert!(
            reason.contains(expected),
            "reason 缺少 {expected}：{reason}"
        );
    }

    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "pdf-tools",
                "--target",
                "opencode",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&keep, "correction keep")["status"], "kept");
    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "corrections kept listing");
    let kept = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@opencode")
        .expect("kept entry");
    assert!(
        kept["reason"]
            .as_str()
            .expect("kept reason")
            .contains("library-distribute pdf-tools --replace opencode"),
        "kept reason 应含具体替换命令：{kept}"
    );
}

fn replace_args(target: &str) -> Vec<String> {
    vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--replace".to_string(),
        target.to_string(),
        "--json".to_string(),
    ]
}

fn prepare_replace_scenario() -> (Fixture, String, String, BTreeMap<String, SnapEntry>, String) {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    fs::write(
        fix.iso.join("home/.trae/skills/pdf-tools/notes-local.txt"),
        "本机新增\n",
    )
    .unwrap();
    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "local edits before replace");
    let local_fingerprint = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@trae")
        .expect("trae local edit")["currentFingerprint"]
        .as_str()
        .expect("currentFingerprint")
        .to_string();
    let r2 = make_r2(&fix.iso, &r1);
    recommend_revision(&fix.iso, &r2);
    for target in ["trae", "cursor"] {
        verify_revision(&fix.iso, &r2, target);
    }
    let trae_snapshot = full_snapshot(&fix.iso.join("home/.trae/skills/pdf-tools"), &[]);
    (fix, r1, r2, trae_snapshot, local_fingerprint)
}

#[test]
fn replace_shows_diff_backs_up_local_content_and_restores_tracking() {
    let (fix, _r1, r2, trae_before, local_fingerprint) = prepare_replace_scenario();
    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
    let cursor_before = full_snapshot(&fix.iso.join("home/.cursor/skills/pdf-tools"), &[]);
    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let preview_output = run_owned(&replace_args("trae"), &fix.iso);
    let preview = json_stdout(&preview_output, "replace preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "replace 预览必须零写入"
    );
    let replace = item(&preview, "pdf-tools@trae");
    assert_eq!(replace["action"], "replace");
    assert_eq!(replace["status"], "ready");
    assert_eq!(replace["selectable"], true);
    assert_eq!(replace["defaultSelected"], false);
    assert_eq!(replace["revision"], json!(r2));
    assert_eq!(replace["localEdit"]["state"], "localModified");
    assert!(
        replace["cause"]
            .as_str()
            .expect("replace cause")
            .contains("备份"),
        "replace cause 应说明备份：{replace}"
    );
    for expected in ["notes.txt"] {
        assert!(
            replace["diff"]["added"]
                .as_array()
                .expect("added")
                .iter()
                .any(|path| path == expected),
            "diff.added 应含 {expected}：{replace}"
        );
    }
    for expected in ["notes-local.txt", "scripts/run.txt"] {
        assert!(
            replace["diff"]["removed"]
                .as_array()
                .expect("removed")
                .iter()
                .any(|path| path == expected),
            "diff.removed 应含 {expected}：{replace}"
        );
    }
    assert!(
        replace["diff"]["modified"]
            .as_array()
            .expect("modified")
            .iter()
            .any(|path| path == "SKILL.md"),
        "diff.modified 应含 SKILL.md：{replace}"
    );
    let keep_local = item(&preview, "pdf-tools@trae#local");
    assert_eq!(keep_local["action"], "keepLocal");
    assert_eq!(keep_local["status"], "ready");
    assert_eq!(keep_local["selectable"], true);
    assert_eq!(keep_local["defaultSelected"], false);
    let conflicts = preview["conflicts"].as_array().expect("conflicts");
    assert_eq!(
        conflicts.len(),
        1,
        "replace 与 keepLocal 应组成唯一冲突组：{preview}"
    );
    assert_eq!(
        conflicts[0]["path"],
        json!(trae_dir.to_string_lossy().to_string())
    );
    assert_eq!(
        conflicts[0]["items"],
        json!(["pdf-tools@trae", "pdf-tools@trae#local"])
    );

    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let before_rejected = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let rejected = run_owned(
        &confirm_args(replace_args("trae"), &preview_id, &[]),
        &fix.iso,
    );
    assert_eq!(
        rejected.status.code(),
        Some(1),
        "未二选一应拒绝：{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("必须选择其一"),
        "stderr 应说明必须选择其一：{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_rejected,
        "被拒绝的确认必须零写入"
    );

    let entry_output = confirm::write(|| {
        run_owned(
            &confirm_args(
                replace_args("trae"),
                &preview_id,
                &["--select", "pdf-tools@trae"],
            ),
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&entry_output, "replace confirm");
    let replaced = item(&confirmed, "pdf-tools@trae");
    assert_eq!(replaced["result"], "succeeded");
    assert_eq!(replaced["status"], "replaced");
    let backup_path = PathBuf::from(replaced["backup"]["path"].as_str().expect("backup.path"));
    assert!(
        backup_path.exists(),
        "backup.path 应存在：{}",
        backup_path.display()
    );
    assert_eq!(
        full_snapshot(&backup_path, &[]),
        trae_before,
        "备份内容必须等于替换前本机目录"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        revision_content_snapshot(&fix.iso, &r2),
        "trae 替换后应能读取 R2"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.cursor/skills/pdf-tools"), &[]),
        cursor_before,
        "replace trae 不得触碰 cursor"
    );
    let records_output = run(&["library-installs", "--json"], &fix.iso);
    let records = json_stdout(&records_output, "library-installs after replace");
    let trae_record = records["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "trae")
        .expect("trae record");
    assert_eq!(trae_record["revision"], json!(r2));
    assert_eq!(trae_record["fingerprint"], json!(r2));
    assert!(
        is_link_install(trae_record["method"].as_str()),
        "应恢复为链接安装：{trae_record}"
    );
    assert!(
        Path::new(trae_record["linkTarget"].as_str().expect("linkTarget"))
            .ends_with(Path::new(revision_hex(&r2)).join("content")),
        "linkTarget 应指向 R2 content：{trae_record}"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "local edits after replace");
    assert!(
        !listing["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|entry| entry["id"] == "pdf-tools@trae"),
        "替换恢复跟踪后 trae 不应再列出：{listing}"
    );
    let backups = listing["backups"].as_array().expect("backups");
    assert_eq!(backups.len(), 1, "应有一条备份：{listing}");
    assert_eq!(backups[0]["kind"], "install");
    assert_eq!(backups[0]["skill"], "pdf-tools");
    assert_eq!(backups[0]["target"], "trae");
    assert_eq!(backups[0]["fingerprint"], json!(local_fingerprint));
    assert_eq!(
        backups[0]["path"],
        json!(backup_path.to_string_lossy().to_string())
    );

    let next_output = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let next = json_stdout(&next_output, "target preview after replace");
    let next_item = item(&next, "pdf-tools@trae");
    assert_eq!(next_item["action"], "keep");
    assert!(
        next_item.get("localEdit").is_none(),
        "跟踪恢复后不应再有 localEdit：{next_item}"
    );

    let unmodified_output = run_owned(&replace_args("cursor"), &fix.iso);
    let unmodified = json_stdout(&unmodified_output, "replace unmodified cursor");
    let cursor_item = item(&unmodified, "pdf-tools@cursor");
    assert_eq!(cursor_item["status"], "skipped");
    assert_eq!(cursor_item["selectable"], false);
    assert!(
        cursor_item["reason"]
            .as_str()
            .expect("cursor reason")
            .contains("没有本机修改"),
        "cursor reason：{cursor_item}"
    );
    assert!(
        unmodified["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|entry| entry["id"] != "pdf-tools@cursor#local"),
        "一致安装不应有 keepLocal 伴随项：{unmodified}"
    );
    assert_eq!(unmodified["conflicts"], json!([]));

    let before_bad_args = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let bad_args = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--replace",
            "trae",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(bad_args.status.code(), Some(1));
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_bad_args,
        "--replace 与 --target 同目标错误必须零写入"
    );
}

#[test]
fn replace_without_backup_never_touches_local_content() {
    let (fix, r1) = prepare_copy_installs();
    hand_edit_trae(&fix.iso);
    fs::write(
        fix.iso.join("home/.trae/skills/pdf-tools/notes-local.txt"),
        "local only\n",
    )
    .unwrap();
    let r2 = make_r2(&fix.iso, &r1);
    recommend_revision(&fix.iso, &r2);
    for target in ["trae", "cursor"] {
        verify_revision(&fix.iso, &r2, target);
    }
    let harness_root = fix.iso.join("home");
    let harness_before = full_snapshot(&harness_root, &[]);

    let listing = run(&["library-local-edits", "--json"], &fix.iso);
    assert!(
        listing.status.success(),
        "列表应成功：{}",
        String::from_utf8_lossy(&listing.stderr)
    );
    assert_eq!(
        full_snapshot(&harness_root, &[]),
        harness_before,
        "library-local-edits 不得写 Harness"
    );

    let preview_output = run_owned(&replace_args("trae"), &fix.iso);
    let preview = json_stdout(&preview_output, "backup failure preview");
    assert_eq!(
        full_snapshot(&harness_root, &[]),
        harness_before,
        "--replace 预览不得写 Harness"
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();

    let mut rejected = replace_args("trae");
    rejected.insert(2, preview_id.clone());
    rejected.insert(2, "--preview-id".to_string());
    let before_rejected = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let rejected_output = run_owned(&rejected, &fix.iso);
    assert_zero_writes(
        &rejected_output,
        "未解决冲突的替换确认",
        &fix.iso,
        &before_rejected,
    );
    assert_eq!(
        full_snapshot(&harness_root, &[]),
        harness_before,
        "被拒绝的替换确认不得写 Harness"
    );

    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
    let trae_before = full_snapshot(&trae_dir, &[]);
    let installs_before = fs::read(fix.iso.join("data/library-installs.json")).unwrap();
    let mut confirm = replace_args("trae");
    confirm.insert(2, preview_id);
    confirm.insert(2, "--preview-id".to_string());
    confirm.push("--select".to_string());
    confirm.push("pdf-tools@trae".to_string());
    let output =
        confirm::write(|| run_owned_with_fail_point(&confirm, &fix.iso, "local-edit:backup"));
    assert!(
        output.status.success(),
        "备份失败的确认应整体退出 0：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result = json_stdout(&output, "backup failure confirm");
    let trae = item(&result, "pdf-tools@trae");
    assert_eq!(trae["result"], "failed");
    assert!(
        trae["reason"]
            .as_str()
            .expect("failure reason")
            .contains("备份"),
        "失败原因应说明备份：{trae}"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_before,
        "备份失败时本机目录必须逐字节不变"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/library-installs.json")).unwrap(),
        installs_before,
        "备份失败时安装记录必须逐字节不变"
    );
    let backups_dir = native(fix.iso.join("data/local-edits/backups"));
    let backup_entries = fs::read_dir(&backups_dir)
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(backup_entries, 0, "备份失败不得留下备份目录");
    let state_path = native(fix.iso.join("data/local-edits/state.json"));
    if let Ok(text) = fs::read_to_string(state_path) {
        let state: Value = serde_json::from_str(&text).expect("state json");
        assert_eq!(state["backups"], json!([]), "备份失败不得登记 backups");
    }
}

fn install_records_json(iso: &Path) -> Value {
    match fs::read(iso.join("data/library-installs.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).expect("install records json"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            json!({ "installs": [] })
        }
        Err(error) => panic!("install records 不可读：{error}"),
    }
}

#[test]
fn occupied_directory_requires_choosing_local_or_library_source() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &r1, "cursor");
    let cursor_dir = native(fix.iso.join("home/.cursor/skills/pdf-tools"));
    fs::create_dir_all(&cursor_dir).unwrap();
    fs::write(
        cursor_dir.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: foreign\n---\n\n外来实现。\n",
    )
    .unwrap();
    fs::write(cursor_dir.join("foreign.txt"), "foreign\n").unwrap();
    let foreign_snapshot = full_snapshot(&cursor_dir, &[]);

    let default_preview = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    let default_json = json_stdout(&default_preview, "occupied default preview");
    let default_item = item(&default_json, "pdf-tools@cursor");
    assert_eq!(default_item["status"], "skipped");
    assert!(
        default_item["reason"]
            .as_str()
            .expect("default reason")
            .contains("已存在"),
        "默认预览应保持旧的已存在行为：{default_item}"
    );

    let before_replace_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let replace_output = run_owned(&replace_args("cursor"), &fix.iso);
    let replace = json_stdout(&replace_output, "occupied replace preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_replace_preview,
        "occupied 替换预览必须零写入"
    );
    let replace_item = item(&replace, "pdf-tools@cursor");
    assert_eq!(replace_item["action"], "replace");
    assert_eq!(replace_item["status"], "ready");
    assert_eq!(replace_item["defaultSelected"], false);
    assert_eq!(replace_item["localEdit"]["state"], "occupied");
    assert_eq!(replace_item["localEdit"]["label"], "目录已被其他来源占用");
    let local_item = item(&replace, "pdf-tools@cursor#local");
    assert_eq!(local_item["action"], "keepLocal");
    assert_eq!(local_item["status"], "ready");
    let conflicts = replace["conflicts"].as_array().expect("conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(
        conflicts[0]["path"],
        cursor_dir.to_string_lossy().to_string()
    );
    assert_eq!(
        conflicts[0]["items"],
        json!(["pdf-tools@cursor", "pdf-tools@cursor#local"])
    );

    let preview_id = replace["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    for extra in [
        vec![],
        vec![
            "--select",
            "pdf-tools@cursor",
            "--select",
            "pdf-tools@cursor#local",
        ],
    ] {
        let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
        let mut args = replace_args("cursor");
        args.insert(2, preview_id.clone());
        args.insert(2, "--preview-id".to_string());
        args.extend(extra.iter().map(|value| (*value).to_string()));
        let output = run_owned(&args, &fix.iso);
        assert_zero_writes(&output, "occupied 冲突数量错误", &fix.iso, &before);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("必须选择其一"),
            "stderr 应说明必须选择其一：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let before_keep = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let mut keep_args = replace_args("cursor");
    keep_args.insert(2, preview_id.clone());
    keep_args.insert(2, "--preview-id".to_string());
    keep_args.push("--select".to_string());
    keep_args.push("pdf-tools@cursor#local".to_string());
    let keep_output = confirm::write(|| run_owned(&keep_args, &fix.iso));
    let kept_result = json_stdout(&keep_output, "occupied keepLocal confirm");
    assert_eq!(
        item(&kept_result, "pdf-tools@cursor#local")["status"],
        "kept"
    );
    assert_eq!(full_snapshot(&cursor_dir, &[]), foreign_snapshot);
    let changed = changed_snapshot_keys(&before_keep, &full_snapshot(&fix.iso, &CACHE_EXCLUDES));
    assert!(
        !changed.is_empty()
            && changed
                .iter()
                .all(|key| key == "data/local-edits" || key.starts_with("data/local-edits/")),
        "keepLocal 只应写 data/local-edits：{changed:?}"
    );
    let records = install_records_json(&fix.iso);
    assert!(
        !records["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|record| record["target"] == "cursor"),
        "keepLocal 不得创建 cursor 安装记录"
    );

    let default_after = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    let default_after = json_stdout(&default_after, "occupied default after keep");
    let guarded = item(&default_after, "pdf-tools@cursor");
    assert_eq!(guarded["status"], "skipped");
    assert_eq!(guarded["localEdit"]["state"], "kept");
    let reason = guarded["reason"].as_str().expect("kept default reason");
    assert!(reason.contains("本机自管"), "reason 缺少本机自管：{reason}");
    assert!(reason.contains("已存在"), "reason 缺少已存在：{reason}");

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "occupied listing");
    let entry = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@cursor")
        .expect("kept unmanaged entry");
    assert_eq!(entry["state"], "kept");
    assert_eq!(entry["method"], "unmanaged");
    assert!(
        entry.get("revision").is_none(),
        "无记录自管项不应有 revision：{entry}"
    );
    assert_eq!(entry["options"], json!(["replace"]));

    let second_output = run_owned(&replace_args("cursor"), &fix.iso);
    let second = json_stdout(&second_output, "occupied second replace preview");
    let second_item = item(&second, "pdf-tools@cursor");
    assert_eq!(second_item["status"], "ready");
    assert_eq!(second_item["localEdit"]["state"], "kept");
    assert!(
        !second["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|entry| entry["id"] == "pdf-tools@cursor#local"),
        "kept 后不应再出现 keepLocal 竞争项"
    );
    assert_eq!(second["conflicts"], json!([]));

    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let mut confirm = replace_args("cursor");
    confirm.insert(2, second_id);
    confirm.insert(2, "--preview-id".to_string());
    confirm.push("--select".to_string());
    confirm.push("pdf-tools@cursor".to_string());
    let confirm_output = confirm::write(|| run_owned(&confirm, &fix.iso));
    let confirmed = json_stdout(&confirm_output, "occupied replace confirm");
    let replaced = item(&confirmed, "pdf-tools@cursor");
    assert_eq!(replaced["status"], "replaced");
    let backup_path = replaced["backup"]["path"]
        .as_str()
        .expect("backup path")
        .to_string();
    assert_eq!(
        full_snapshot(Path::new(&backup_path), &[]),
        foreign_snapshot,
        "替换备份必须等于外来目录原内容"
    );
    let revision_content = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&r1))
        .join("content");
    assert_eq!(
        fs::read_link(&cursor_dir).unwrap(),
        revision_content,
        "替换后 cursor 应链接到 R1"
    );
    let records = install_records_json(&fix.iso);
    let record = records["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["target"] == "cursor")
        .expect("replace 后应有 cursor 安装记录");
    assert_eq!(record["revision"], json!(r1));
    assert!(
        is_link_install(record["method"].as_str()),
        "应为链接安装：{record}"
    );
    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "occupied final listing");
    assert!(
        !listing["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|entry| entry["id"] == "pdf-tools@cursor"),
        "替换后 cursor 不应再列入本机修改"
    );
}

fn add_other_skill(iso: &Path) -> String {
    let folder = native(iso.join("tmp/other-skill"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: other-skill\ndescription: other\nversion: \"1.0.0\"\n---\n\nother\n",
    )
    .unwrap();
    let output = confirm::write(|| run(&["library-add", folder.to_str().unwrap(), "--json"], iso));
    let added = json_stdout(&output, "library-add other-skill");
    assert_eq!(added["status"], "added");
    general_revision(iso, "other-skill")
}

#[test]
fn library_modified_through_link_pauses_distribution_and_offers_import_only_without_source() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_link_confirmed(&fix.iso, &["trae", "cursor"]);
    assert_eq!(installed["executed"], true);
    let records = install_records_json(&fix.iso);
    for target in ["trae", "cursor"] {
        let record = records["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .find(|record| record["target"] == target)
            .expect("install record");
        assert!(
            matches!(record["method"].as_str(), Some("link" | "junction")),
            "默认安装应为 link/junction：{record}"
        );
    }
    let other_revision = add_other_skill(&fix.iso);
    verify_revision(&fix.iso, &other_revision, "cursor");
    let original_revision_snapshot = revision_content_snapshot(&fix.iso, &r1);

    let linked_file = native(fix.iso.join("home/.trae/skills/pdf-tools/SKILL.md"));
    let mut text = fs::read_to_string(&linked_file).unwrap();
    text.push_str("经链接修改资源库\n");
    allow_tampering(&fix.iso, &linked_file);
    fs::write(&linked_file, text).unwrap();
    let modified_revision_snapshot = revision_content_snapshot(&fix.iso, &r1);
    assert_ne!(original_revision_snapshot, modified_revision_snapshot);

    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let preview_output = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "trae",
            "--target",
            "cursor",
            "--target",
            "opencode",
            "--json",
        ],
        &fix.iso,
    );
    let preview = json_stdout(&preview_output, "libraryModified distribution preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "libraryModified 预览必须零写入"
    );
    for target in ["trae", "cursor"] {
        let entry = item(&preview, &format!("pdf-tools@{target}"));
        assert_eq!(entry["status"], "blocked");
        assert_eq!(entry["selectable"], false);
        assert_eq!(entry["localEdit"]["state"], "libraryModified");
        assert_eq!(entry["localEdit"]["label"], "资源库内容被直接修改");
        assert_eq!(entry["localEdit"]["revision"], json!(r1));
        let reason = entry["reason"].as_str().expect("reason");
        assert!(reason.contains("资源库内容被直接修改"), "{reason}");
        assert!(reason.contains("library-revision-import"), "{reason}");
    }
    let opencode = item(&preview, "pdf-tools@opencode");
    assert_eq!(opencode["status"], "blocked");
    assert_eq!(opencode["localEdit"]["state"], "libraryModified");
    assert!(
        opencode["reason"]
            .as_str()
            .expect("opencode reason")
            .starts_with("资源库内容被直接修改："),
        "opencode reason 应以资源库修改说明开头：{opencode}"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "libraryModified listing");
    let revisions = listing["revisions"].as_array().expect("revisions");
    assert_eq!(revisions.len(), 1, "只应列出一个被修改修订：{listing}");
    let entry = &revisions[0];
    assert_eq!(entry["revision"], json!(r1));
    assert_eq!(entry["skill"], "pdf-tools");
    assert_eq!(entry["variant"], "general");
    assert_eq!(entry["version"], "1.2.0");
    assert_eq!(entry["state"], "libraryModified");
    let current_fingerprint = entry["currentFingerprint"]
        .as_str()
        .expect("currentFingerprint")
        .to_string();
    assert_ne!(current_fingerprint, r1);
    assert!(
        entry["diff"]["modified"]
            .as_array()
            .expect("modified")
            .iter()
            .any(|path| path == "SKILL.md"),
        "diff 应含 SKILL.md：{entry}"
    );
    assert_eq!(
        entry["affectedInstalls"],
        json!(["pdf-tools@cursor", "pdf-tools@trae"])
    );
    assert_eq!(entry["restoreSources"], json!([]));
    assert_eq!(entry["restorable"], false);
    let reason = entry["reason"].as_str().expect("revision reason");
    assert!(reason.contains("没有可靠来源"), "{reason}");
    assert!(reason.contains("library-revision-import"), "{reason}");
    assert_eq!(entry["options"], json!(["import"]));
    assert_eq!(entry["importedDrafts"], json!([]));
    for target in ["trae", "cursor"] {
        let install_entry = listing["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .find(|value| value["id"] == format!("pdf-tools@{target}"))
            .expect("install entry");
        assert_eq!(install_entry["state"], "libraryModified");
        assert_eq!(install_entry["options"], json!(["import"]));
    }

    let before_restore_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let restore_preview_output = run(&["library-revision-restore", &r1, "--json"], &fix.iso);
    let restore_preview = json_stdout(&restore_preview_output, "restore preview");
    assert_eq!(restore_preview["executed"], false);
    assert_eq!(restore_preview["restorable"], false);
    let restore_preview_id = restore_preview["previewId"]
        .as_str()
        .expect("restore previewId")
        .to_string();
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_restore_preview,
        "restore 预览必须零写入"
    );
    let before_restore_confirm = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let restore_confirm = run(
        &[
            "library-revision-restore",
            &r1,
            "--preview-id",
            &restore_preview_id,
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(restore_confirm.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&restore_confirm.stderr).contains("没有可靠来源"),
        "stderr 应说明没有可靠来源：{}",
        String::from_utf8_lossy(&restore_confirm.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_restore_confirm,
        "不可恢复确认必须零写入"
    );

    let revision_dir = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&r1))
        .join("content");
    let harness_before = full_snapshot(&fix.iso.join("home"), &[]);
    let import_output = run(&["library-revision-import", &r1, "--json"], &fix.iso);
    let imported = json_stdout(&import_output, "revision import");
    assert_eq!(imported["status"], "imported");
    assert_eq!(imported["draft"]["source"]["kind"], "revision");
    assert_eq!(imported["draft"]["source"]["revision"], json!(r1));
    assert_eq!(imported["draft"]["source"]["skill"], "pdf-tools");
    assert_eq!(imported["draft"]["source"]["variant"], "general");
    assert_eq!(imported["draft"]["fingerprint"], json!(current_fingerprint));
    let draft_path = PathBuf::from(imported["draft"]["path"].as_str().expect("draft path"));
    assert_eq!(full_snapshot(&draft_path, &[]), modified_revision_snapshot);
    assert_eq!(
        revision_content_snapshot(&fix.iso, &r1),
        modified_revision_snapshot
    );
    assert_eq!(full_snapshot(&fix.iso.join("home"), &[]), harness_before);
    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "listing after import");
    let draft_id = imported["draft"]["id"].as_str().expect("draft id");
    assert!(
        listing["revisions"][0]["importedDrafts"]
            .as_array()
            .expect("importedDrafts")
            .iter()
            .any(|id| id == draft_id),
        "导入后应记录草稿：{listing}"
    );

    for (revision, expected) in [
        (other_revision.as_str(), "未被修改"),
        (
            "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "修订不存在",
        ),
    ] {
        let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
        let output = run(&["library-revision-import", revision, "--json"], &fix.iso);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "stderr 应含 {expected}：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(full_snapshot(&fix.iso, &CACHE_EXCLUDES), before);
    }
    let _ = revision_dir;

    let other_preview_output = run(
        &[
            "library-distribute",
            "other-skill",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    let other_preview = json_stdout(&other_preview_output, "other-skill preview");
    assert_eq!(
        item(&other_preview, "other-skill@cursor")["status"],
        "ready"
    );
    let preview_id = other_preview["previewId"].as_str().expect("previewId");
    let confirm = confirm::write(|| {
        run(
            &[
                "library-distribute",
                "other-skill",
                "--target",
                "cursor",
                "--preview-id",
                preview_id,
                "--json",
            ],
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&confirm, "other-skill confirm");
    assert_eq!(
        item(&confirmed, "other-skill@cursor")["status"],
        "installed"
    );
}

#[test]
fn library_modified_revision_restores_from_intact_copy_install() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    assert_eq!(
        install_link_confirmed(&fix.iso, &["trae"])["executed"],
        true
    );
    assert_eq!(
        install_copy_confirmed(&fix.iso, &["cursor"])["executed"],
        true
    );
    let cursor_dir = native(fix.iso.join("home/.cursor/skills/pdf-tools"));
    let cursor_before = full_snapshot(&cursor_dir, &[]);
    let original_revision_snapshot = revision_content_snapshot(&fix.iso, &r1);

    let linked_file = native(fix.iso.join("home/.trae/skills/pdf-tools/SKILL.md"));
    let mut text = fs::read_to_string(&linked_file).unwrap();
    text.push_str("经 trae 链接修改\n");
    allow_tampering(&fix.iso, &linked_file);
    fs::write(&linked_file, text).unwrap();
    let modified_revision_snapshot = revision_content_snapshot(&fix.iso, &r1);
    assert_ne!(original_revision_snapshot, modified_revision_snapshot);

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "copy restore listing");
    let entry = &listing["revisions"][0];
    assert_eq!(
        entry["restoreSources"],
        json!([{
            "kind": "install",
            "id": "pdf-tools@cursor",
            "path": cursor_dir.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(entry["restorable"], true);
    assert_eq!(entry["options"], json!(["import", "restore"]));
    let old_current_fingerprint = entry["currentFingerprint"]
        .as_str()
        .expect("currentFingerprint")
        .to_string();

    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let preview_output = run(&["library-revision-restore", &r1, "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "copy restore preview");
    assert_eq!(preview["source"]["kind"], "install");
    assert!(
        preview["affected"]
            .as_array()
            .expect("affected")
            .iter()
            .any(|item| item["id"] == "pdf-tools@trae"),
        "affected 应包含链接安装：{preview}"
    );
    assert!(
        !preview["affected"]
            .as_array()
            .expect("affected")
            .iter()
            .any(|item| item["id"] == "pdf-tools@cursor"),
        "copy 来源不应列为受影响链接安装：{preview}"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "copy restore 预览必须零写入"
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();

    let before_failed = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let mut args = vec![
        "library-revision-restore".to_string(),
        r1.clone(),
        "--preview-id".to_string(),
        preview_id.clone(),
        "--json".to_string(),
    ];
    let first = run_owned_with_fail_point(&args, &fix.iso, "local-edit:backup");
    args.extend(["--confirm-code".to_string(), confirm::code_of(&first)]);
    let failed = run_owned_with_fail_point(&args, &fix.iso, "local-edit:backup");
    assert_eq!(failed.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("备份"),
        "失败应说明备份：{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_failed,
        "备份失败的恢复必须零写入"
    );
    assert_eq!(
        revision_content_snapshot(&fix.iso, &r1),
        modified_revision_snapshot,
        "备份失败时修订内容不得变化"
    );
    let backups_dir = native(fix.iso.join("data/local-edits/backups"));
    assert_eq!(
        fs::read_dir(&backups_dir)
            .map(|entries| entries.count())
            .unwrap_or(0),
        0
    );

    let confirm = confirm::write(|| {
        run(
            &[
                "library-revision-restore",
                &r1,
                "--preview-id",
                &preview_id,
                "--json",
            ],
            &fix.iso,
        )
    });
    let restored = json_stdout(&confirm, "copy restore confirm");
    assert_eq!(restored["status"], "restored");
    let backup_path = restored["backup"]["path"]
        .as_str()
        .expect("backup path")
        .to_string();
    assert_eq!(
        full_snapshot(Path::new(&backup_path), &[]),
        modified_revision_snapshot,
        "备份必须等于恢复前被修改的修订内容"
    );
    assert_eq!(
        revision_content_snapshot(&fix.iso, &r1),
        original_revision_snapshot,
        "恢复后修订内容必须回到原状"
    );
    assert_eq!(full_snapshot(&cursor_dir, &[]), cursor_before);

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "listing after copy restore");
    assert_eq!(listing["revisions"], json!([]));
    let backups = listing["backups"].as_array().expect("backups");
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0]["kind"], "revision");
    assert_eq!(backups[0]["revision"], json!(r1));
    assert_eq!(backups[0]["fingerprint"], json!(old_current_fingerprint));
    assert_eq!(backups[0]["path"], json!(backup_path));

    let distribution_output = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let distribution = json_stdout(&distribution_output, "distribution after restore");
    let trae = item(&distribution, "pdf-tools@trae");
    assert_eq!(trae["action"], "keep");
    assert!(
        trae.get("localEdit").is_none(),
        "恢复后不应再有 localEdit：{trae}"
    );
    assert_eq!(full_snapshot(&cursor_dir, &[]), cursor_before);
}

const S9_ACCESS_KEY: &str = "FAKEAKIDSM23TEST";
const S9_SECRET_KEY: &str = "fake-secret-sm23-do-not-use";

fn run_with_envs(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn configure_library_sync(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_envs(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                "nas-skills",
                "--access-key-id-env",
                "SM23_AK",
                "--secret-access-key-env",
                "SM23_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("SM23_AK", S9_ACCESS_KEY), ("SM23_SK", S9_SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn revision_remote_object(bucket: &Path, revision: &str) -> PathBuf {
    bucket
        .join("skills-manager-v2/revisions")
        .join(format!("{}.zip", revision_hex(revision)))
}

#[test]
fn library_modified_revision_pauses_sync_and_restores_from_remote() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = local_s3::LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(S9_ACCESS_KEY, S9_SECRET_KEY)],
        local_s3::Policy::default(),
    );
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &r1, "trae");
    assert_eq!(
        install_link_confirmed(&fix.iso, &["trae"])["executed"],
        true
    );
    configure_library_sync(&fix.iso, &s3.endpoint);
    let first_sync = run(&["library-sync", "--json"], &fix.iso);
    let first_sync = json_stdout(&first_sync, "initial library-sync");
    assert!(
        first_sync["uploaded"]
            .as_array()
            .expect("uploaded")
            .iter()
            .any(|item| item["revision"] == r1),
        "初次同步应上传 R1：{first_sync}"
    );
    let original_revision_snapshot = revision_content_snapshot(&fix.iso, &r1);

    let linked_file = native(fix.iso.join("home/.trae/skills/pdf-tools/SKILL.md"));
    let mut text = fs::read_to_string(&linked_file).unwrap();
    text.push_str("经链接修改后同步应暂停\n");
    allow_tampering(&fix.iso, &linked_file);
    fs::write(&linked_file, text).unwrap();
    let modified_revision_snapshot = revision_content_snapshot(&fix.iso, &r1);
    let other_revision = add_other_skill(&fix.iso);
    let object = revision_remote_object(&s3.bucket_dir("nas-skills"), &r1);
    let remote_bytes_before = fs::read(&object).expect("远端 R1 对象");

    let second_sync = run(&["library-sync", "--json"], &fix.iso);
    let second_sync = json_stdout(&second_sync, "modified library-sync");
    assert!(
        second_sync["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .any(|item| item["revision"] == r1 && item["reason"] == "integrity"),
        "R1 应因 integrity 跳过：{second_sync}"
    );
    assert!(
        second_sync["uploaded"]
            .as_array()
            .expect("uploaded")
            .iter()
            .any(|item| item["revision"] == other_revision),
        "其他 Skill 应继续上传：{second_sync}"
    );
    assert_eq!(
        fs::read(&object).expect("远端 R1 对象"),
        remote_bytes_before,
        "同步不得覆盖远端 R1 对象"
    );
    assert_eq!(
        revision_content_snapshot(&fix.iso, &r1),
        modified_revision_snapshot,
        "同步不得覆盖本机被修改修订"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "remote restore listing");
    let entry = &listing["revisions"][0];
    assert_eq!(entry["restoreSources"], json!([{ "kind": "remote" }]));
    assert_eq!(entry["restorable"], true);

    let preview_output = run(&["library-revision-restore", &r1, "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "remote restore preview");
    assert_eq!(preview["source"]["kind"], "remote");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirm = confirm::write(|| {
        run(
            &[
                "library-revision-restore",
                &r1,
                "--preview-id",
                &preview_id,
                "--json",
            ],
            &fix.iso,
        )
    });
    let restored = json_stdout(&confirm, "remote restore confirm");
    assert_eq!(restored["status"], "restored");
    let backup_path = restored["backup"]["path"]
        .as_str()
        .expect("backup path")
        .to_string();
    assert_eq!(
        full_snapshot(Path::new(&backup_path), &[]),
        modified_revision_snapshot,
        "远端恢复前必须备份被修改内容"
    );
    assert_eq!(
        revision_content_snapshot(&fix.iso, &r1),
        original_revision_snapshot,
        "远端恢复后 R1 必须回到原内容"
    );
    assert_eq!(
        fs::read_to_string(&linked_file).unwrap(),
        fs::read_to_string(
            fix.iso
                .join("data/library/revisions")
                .join(revision_hex(&r1))
                .join("content/SKILL.md")
        )
        .unwrap(),
        "trae 链接安装应读到恢复后的原文"
    );

    let third_sync = run(&["library-sync", "--json"], &fix.iso);
    let third_sync = json_stdout(&third_sync, "post-restore library-sync");
    assert!(
        !third_sync["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .any(|item| item["revision"] == r1),
        "恢复后 R1 不应再跳过：{third_sync}"
    );
}

fn add_structured_skill(iso: &Path, skill: &str) -> String {
    let folder = iso.join("tmp").join(skill);
    fs::create_dir_all(folder.join("scripts")).unwrap();
    fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {skill}\ndescription: {skill}\nversion: \"1.2.0\"\n---\n\n{skill}\n"),
    )
    .unwrap();
    fs::write(folder.join("scripts/run.txt"), format!("{skill}-run\n")).unwrap();
    let output = confirm::write(|| run(&["library-add", folder.to_str().unwrap(), "--json"], iso));
    let added = json_stdout(&output, "library-add structured skill");
    assert_eq!(added["status"], "added");
    general_revision(iso, skill)
}

fn set_category(iso: &Path, skill: &str, category: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                skill,
                "--category",
                category,
                "--json",
            ],
            iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "library-category-set")["status"],
        "updated"
    );
}

fn link_distribution_args(preview_id: Option<&str>) -> Vec<String> {
    let mut args = vec!["library-link-distribute".to_string()];
    if let Some(preview_id) = preview_id {
        args.push("--preview-id".to_string());
        args.push(preview_id.to_string());
    }
    args.push("--json".to_string());
    args
}

#[test]
fn paused_skill_does_not_block_link_distribution_of_other_skills() {
    let fix = fixture();
    migrate(&fix.iso);
    let alpha_r1 = add_structured_skill(&fix.iso, "alpha-skill");
    let beta_r1 = add_structured_skill(&fix.iso, "beta-skill");
    set_category(&fix.iso, "alpha-skill", "开发");
    set_category(&fix.iso, "beta-skill", "开发");
    verify_revision(&fix.iso, &alpha_r1, "opencode");
    verify_revision(&fix.iso, &beta_r1, "opencode");
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");

    let preview = json_stdout(
        &run(&["library-link-distribute", "--json"], &fix.iso),
        "initial library-link-distribute preview",
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = json_stdout(
        &confirm::write(|| {
            run_owned_with_fail_point(
                &link_distribution_args(Some(preview_id)),
                &fix.iso,
                COPY_ONLY,
            )
        }),
        "initial copy library-link-distribute confirm",
    );
    for skill in ["alpha-skill", "beta-skill"] {
        let item = confirm["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["skill"] == skill)
            .unwrap_or_else(|| panic!("缺少 {skill}：{confirm}"));
        assert_eq!(item["result"], "succeeded");
    }

    let alpha_dir = native(fix.iso.join("home/.config/opencode/skills/alpha-skill"));
    let alpha_before_edit = full_snapshot(&alpha_dir, &[]);
    let mut alpha_text = fs::read_to_string(alpha_dir.join("SKILL.md")).unwrap();
    alpha_text.push_str("alpha 本机修改\n");
    fs::write(alpha_dir.join("SKILL.md"), alpha_text).unwrap();
    let alpha_after_edit = full_snapshot(&alpha_dir, &[]);
    let beta_r2 = make_r2(&fix.iso, &beta_r1);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "beta-skill",
                "--variant",
                "general",
                "--revision",
                &beta_r2,
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "beta library-recommend R2");
    verify_revision(&fix.iso, &beta_r2, "opencode");
    let alpha_record_before = install_records_json(&fix.iso)["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "alpha-skill")
        .expect("alpha install record")
        .clone();

    let preview_output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "paused library-link-distribute preview");
    let items = preview["items"].as_array().expect("items");
    let alpha = items
        .iter()
        .find(|item| item["skill"] == "alpha-skill")
        .expect("alpha item");
    assert_eq!(alpha["status"], "blocked");
    assert_eq!(alpha["selectable"], false);
    assert_eq!(alpha["localEdit"]["state"], "localModified");
    let beta = items
        .iter()
        .find(|item| item["skill"] == "beta-skill")
        .expect("beta item");
    assert_eq!(beta["action"], "update");
    assert_eq!(beta["status"], "ready");
    assert_eq!(beta["revision"], beta_r2);

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = json_stdout(
        &confirm::write(|| {
            run_owned_with_fail_point(
                &link_distribution_args(Some(preview_id)),
                &fix.iso,
                COPY_ONLY,
            )
        }),
        "paused library-link-distribute confirm",
    );
    let beta = confirm["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["skill"] == "beta-skill")
        .expect("beta result");
    assert_eq!(beta["result"], "succeeded");
    assert_eq!(beta["status"], "updated");
    assert_eq!(
        full_snapshot(&alpha_dir, &[]),
        alpha_after_edit,
        "本机已修改 alpha 目录必须逐字节保持"
    );
    assert_ne!(
        full_snapshot(&alpha_dir, &[]),
        alpha_before_edit,
        "测试前置修改应真实存在"
    );
    let alpha_record_after = install_records_json(&fix.iso)["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "alpha-skill")
        .expect("alpha install record")
        .clone();
    assert_eq!(
        alpha_record_after, alpha_record_before,
        "alpha 安装记录不得变化"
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
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"local-edit-test","version":"0"}}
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
fn mcp_lists_local_edits_read_only_and_exposes_no_mutation_tools() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    verify_revision(&fix.iso, &r1, "trae");
    let installed = install_copy_confirmed(&fix.iso, &["trae"]);
    assert_eq!(installed["executed"], true);
    let mut text =
        fs::read_to_string(fix.iso.join("home/.trae/skills/pdf-tools/SKILL.md")).unwrap();
    text.push_str("MCP 只读列表测试修改\n");
    fs::write(fix.iso.join("home/.trae/skills/pdf-tools/SKILL.md"), text).unwrap();

    let cli_output = run(&["library-local-edits", "--json"], &fix.iso);
    let cli = json_stdout(&cli_output, "library-local-edits all");
    let filtered_output = run(
        &["library-local-edits", "--skill", "pdf-tools", "--json"],
        &fix.iso,
    );
    let filtered = json_stdout(&filtered_output, "library-local-edits filtered");
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);

    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        names.contains(&"list_local_edits"),
        "tools/list 应包含 list_local_edits：{names:?}"
    );
    let response = mcp.call_tool("list_local_edits", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    assert_eq!(mcp_result_json(&response), cli, "MCP 全量列表应等于 CLI");
    let response = mcp.call_tool("list_local_edits", json!({"skill":"pdf-tools"}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    assert_eq!(
        mcp_result_json(&response),
        filtered,
        "MCP Skill 过滤列表应等于 CLI"
    );
    for name in [
        "keep_local_edit",
        "save_local_edit",
        "replace_local_edit",
        "import_modified_revision",
        "restore_revision",
    ] {
        let response = mcp.call_tool(name, json!({}));
        assert_eq!(
            response["error"]["code"],
            json!(-32601),
            "{name} 不得作为 MCP 工具存在：{response}"
        );
    }
    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "MCP 只读列表与不存在工具调用不得写入"
    );
}

#[test]
fn local_edit_commands_and_mcp_refused_before_migration() {
    let fix = fixture();
    let before = full_snapshot(&fix.iso, &[]);
    let zero_revision = format!("sha256:{}", "0".repeat(64));
    let commands: Vec<Vec<&str>> = vec![
        vec!["library-local-edits", "--json"],
        vec![
            "library-local-keep",
            "pdf-tools",
            "--target",
            "trae",
            "--json",
        ],
        vec![
            "library-local-save",
            "pdf-tools",
            "--target",
            "trae",
            "--json",
        ],
        vec!["library-revision-import", &zero_revision, "--json"],
        vec!["library-revision-restore", &zero_revision, "--json"],
        vec![
            "library-distribute",
            "pdf-tools",
            "--replace",
            "trae",
            "--json",
        ],
    ];
    for args in commands {
        let output = run(&args, &fix.iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "迁移前 {args:?} 应退出 1：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("请先完成迁移"),
            "迁移前 {args:?} 错误：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool("list_local_edits", json!({}));
    assert_eq!(
        response["result"]["isError"],
        json!(true),
        "迁移前 MCP list_local_edits 应拒绝：{response}"
    );
    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "迁移前 CLI/MCP 本机修改命令不得写入"
    );
}

#[test]
fn replace_on_occupied_path_with_unverified_revision_explains_verification() {
    let fix = fixture();
    migrate(&fix.iso);
    let _r1 = general_revision(&fix.iso, "pdf-tools");
    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
    fs::create_dir_all(&trae_dir).unwrap();
    fs::write(
        trae_dir.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: foreign\n---\n\n未验证目标上的外来实现。\n",
    )
    .unwrap();

    let output = run_owned(&replace_args("trae"), &fix.iso);
    let preview = json_stdout(&output, "unverified occupied replace preview");
    let replace_item = item(&preview, "pdf-tools@trae");
    assert_eq!(replace_item["action"], "replace");
    assert_eq!(replace_item["status"], "blocked");
    assert_eq!(replace_item["selectable"], false);
    assert_eq!(replace_item["localEdit"]["state"], "occupied");
    let reason = replace_item["reason"].as_str().expect("reason");
    assert!(reason.contains("验证"), "reason 应说明验证门槛：{reason}");
    assert!(
        !reason.contains("替换目标不存在"),
        "occupied 路径存在时不得误报替换目标不存在：{reason}"
    );
    assert!(
        !preview["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|entry| entry["id"] == "pdf-tools@trae#local"),
        "不可替换时不应出现 keepLocal 竞争项：{preview}"
    );
}

#[test]
fn deleted_skill_uninstall_suggestions_preserve_modified_and_kept_installs() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_copy_confirmed(&fix.iso, &["opencode", "trae", "cursor"]);
    assert_eq!(installed["executed"], true);

    let modified_opencode = fix
        .iso
        .join("home/.config/opencode/skills/pdf-tools/SKILL.md");
    let mut opencode_text = fs::read_to_string(&modified_opencode).unwrap();
    opencode_text.push_str("X 本机修改\n");
    fs::write(&modified_opencode, opencode_text).unwrap();

    let modified_cursor = native(fix.iso.join("home/.cursor/skills/pdf-tools/SKILL.md"));
    let mut cursor_text = fs::read_to_string(&modified_cursor).unwrap();
    cursor_text.push_str("Z 本机修改\n");
    fs::write(&modified_cursor, cursor_text).unwrap();
    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "pdf-tools",
                "--target",
                "cursor",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&keep, "library-local-keep")["status"], "kept");

    let opencode_dir = native(fix.iso.join("home/.config/opencode/skills/pdf-tools"));
    let trae_dir = native(fix.iso.join("home/.trae/skills/pdf-tools"));
    let cursor_dir = native(fix.iso.join("home/.cursor/skills/pdf-tools"));
    let opencode_before = full_snapshot(&opencode_dir, &[]);
    let cursor_before = full_snapshot(&cursor_dir, &[]);

    let delete = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &fix.iso));
    json_stdout(&delete, "library-delete");

    let args = vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--json".to_string(),
    ];
    let preview_output = run_owned(&args, &fix.iso);
    let preview = json_stdout(&preview_output, "deleted distribution preview");

    let opencode = item(&preview, "pdf-tools@opencode");
    assert_eq!(opencode["action"], "remove", "{opencode}");
    assert_eq!(opencode["status"], "blocked", "{opencode}");
    assert_eq!(opencode["selectable"], false, "{opencode}");
    assert_eq!(opencode["defaultSelected"], false, "{opencode}");
    assert!(
        opencode["reason"]
            .as_str()
            .expect("opencode reason")
            .contains("本机已修改"),
        "opencode reason 应说明本机已修改：{opencode}"
    );

    let cursor = item(&preview, "pdf-tools@cursor");
    assert_eq!(cursor["action"], "keep", "{cursor}");
    assert_eq!(cursor["status"], "blocked", "{cursor}");
    assert_eq!(cursor["selectable"], false, "{cursor}");
    assert_eq!(cursor["defaultSelected"], false, "{cursor}");
    assert!(
        cursor["reason"]
            .as_str()
            .expect("cursor reason")
            .contains("本机自管的内容不会被移除"),
        "cursor reason 应说明本机自管不会被移除：{cursor}"
    );

    let trae = item(&preview, "pdf-tools@trae");
    assert_eq!(trae["action"], "remove", "{trae}");
    assert_eq!(trae["status"], "ready", "{trae}");
    assert_eq!(trae["selectable"], true, "{trae}");
    assert_eq!(trae["defaultSelected"], false, "{trae}");
    assert!(
        trae["cause"]
            .as_str()
            .expect("trae cause")
            .contains("卸载建议"),
        "trae cause 应说明卸载建议：{trae}"
    );

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let before_reject = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let rejected = run_owned(
        &confirm_args(
            args.clone(),
            preview_id,
            &["--select", "pdf-tools@opencode"],
        ),
        &fix.iso,
    );
    assert!(
        !rejected.status.success(),
        "选择被保护项应失败：{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("不可执行"),
        "stderr 应说明不可执行：{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_reject,
        "拒绝选择被保护项必须零写入"
    );

    let second_preview_output = run_owned(&args, &fix.iso);
    let second_preview = json_stdout(
        &second_preview_output,
        "second deleted distribution preview",
    );
    let second_preview_id = second_preview["previewId"].as_str().expect("previewId");
    let entry_output = confirm::write(|| {
        run_owned(
            &confirm_args(args, second_preview_id, &["--select", "pdf-tools@trae"]),
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&entry_output, "deleted distribution confirm");
    assert_eq!(
        item(&confirmed, "pdf-tools@trae")["result"],
        "succeeded",
        "{confirmed}"
    );
    assert!(!trae_dir.exists(), "勾选的 trae 卸载建议应移除目录");
    assert_eq!(
        full_snapshot(&opencode_dir, &[]),
        opencode_before,
        "本机修改的 opencode 目录必须逐字节不变"
    );
    assert_eq!(
        full_snapshot(&cursor_dir, &[]),
        cursor_before,
        "本机自管的 cursor 目录必须逐字节不变"
    );
}

#[test]
fn deleted_skill_modified_install_offers_only_keep_or_save_not_replace() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_copy_confirmed(&fix.iso, &["opencode", "trae"]);
    assert_eq!(installed["executed"], true);

    let modified_opencode = fix
        .iso
        .join("home/.config/opencode/skills/pdf-tools/SKILL.md");
    let mut opencode_text = fs::read_to_string(&modified_opencode).unwrap();
    opencode_text.push_str("X 本机修改\n");
    fs::write(&modified_opencode, opencode_text).unwrap();

    let delete = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &fix.iso));
    json_stdout(&delete, "library-delete");

    let preview_output = run(&["library-distribute", "pdf-tools", "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "deleted distribution preview");
    let opencode = item(&preview, "pdf-tools@opencode");
    assert_eq!(opencode["action"], "remove", "{opencode}");
    assert_eq!(opencode["status"], "blocked", "{opencode}");
    let reason = opencode["reason"].as_str().expect("opencode reason");
    assert!(
        reason.contains("本机已修改"),
        "reason 应说明本机已修改：{reason}"
    );
    assert!(
        !reason.contains("--replace"),
        "已删除技能的卸载建议不得提供 --replace：{reason}"
    );
    assert!(
        !reason.contains("替换（"),
        "已删除技能的卸载建议不得提供替换选项：{reason}"
    );
    for expected in [
        "library-local-keep pdf-tools --target opencode",
        "library-local-save pdf-tools --target opencode",
    ] {
        assert!(
            reason.contains(expected),
            "reason 缺少 {expected}：{reason}"
        );
    }
    assert_eq!(
        opencode["localEdit"]["options"],
        json!(["keep", "save"]),
        "已删除技能的本机修改项只应提供 keep/save：{opencode}"
    );

    let save = run(
        &[
            "library-local-save",
            "pdf-tools",
            "--target",
            "opencode",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(
        json_stdout(&save, "library-local-save")["status"],
        "saved",
        "deleted skill 的 save 选项应可执行"
    );
    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "pdf-tools",
                "--target",
                "opencode",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(
        json_stdout(&keep, "library-local-keep")["status"],
        "kept",
        "deleted skill 的 keep 选项应可执行"
    );
}

#[test]
fn replace_with_other_items_write_failure_keeps_local_managed_mark_and_reports_backup() {
    let (fix, _r1, _r2, trae_before, _fp) = prepare_replace_scenario();
    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "pdf-tools",
                "--target",
                "trae",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&keep, "library-local-keep")["status"], "kept");

    let trae_dir = fix.iso.join("home/.trae/skills/pdf-tools");
    let cursor_dir = fix.iso.join("home/.cursor/skills/pdf-tools");
    let cursor_before = full_snapshot(&cursor_dir, &[]);
    let records_before_output = run(&["library-installs", "--json"], &fix.iso);
    let records_before = json_stdout(&records_before_output, "library-installs before");
    let installs_before = records_before["installs"].clone();

    let mut args = replace_args("trae");
    assert_eq!(args.pop().as_deref(), Some("--json"));
    args.push("--target".to_string());
    args.push("cursor".to_string());
    args.push("--json".to_string());

    let preview_output = run_owned(&args, &fix.iso);
    let preview = json_stdout(&preview_output, "replace+update preview");
    let trae_item = item(&preview, "pdf-tools@trae");
    assert_eq!(trae_item["action"], "replace", "{trae_item}");
    assert_eq!(trae_item["status"], "ready", "{trae_item}");
    let cursor_item = item(&preview, "pdf-tools@cursor");
    assert_eq!(cursor_item["action"], "update", "{cursor_item}");
    assert_eq!(cursor_item["status"], "ready", "{cursor_item}");

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = confirm_args(
        args,
        preview_id,
        &["--select", "pdf-tools@trae", "--select", "pdf-tools@cursor"],
    );
    let confirm_output =
        confirm::write(|| run_owned_with_fail_point(&confirm, &fix.iso, "library-installs:write"));
    let confirmed = json_stdout(&confirm_output, "replace+update write-failure confirm");

    let trae_result = item(&confirmed, "pdf-tools@trae");
    assert_eq!(trae_result["result"], "failed", "{trae_result}");
    let trae_reason = trae_result["reason"].as_str().expect("trae reason");
    assert!(
        trae_reason.contains("已恢复"),
        "trae reason 应说明已恢复：{trae_reason}"
    );
    let backup_path_str = trae_result["backup"]["path"]
        .as_str()
        .expect("backup.path 应存在")
        .to_string();
    assert!(
        trae_reason.contains(&backup_path_str),
        "trae reason 应逐字包含备份路径 {backup_path_str}：{trae_reason}"
    );
    let backup_path = PathBuf::from(&backup_path_str);
    assert!(
        backup_path.exists(),
        "备份目录应存在：{}",
        backup_path.display()
    );
    assert_eq!(
        full_snapshot(&backup_path, &[]),
        trae_before,
        "备份内容必须等于替换前本机目录"
    );

    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_before,
        "写入失败后 trae 目录必须逐字节恢复"
    );
    assert_eq!(
        full_snapshot(&cursor_dir, &[]),
        cursor_before,
        "写入失败后 cursor 目录必须逐字节不变"
    );
    let cursor_result = item(&confirmed, "pdf-tools@cursor");
    assert_eq!(cursor_result["result"], "failed", "{cursor_result}");

    let records_after_output = run(&["library-installs", "--json"], &fix.iso);
    let records_after = json_stdout(&records_after_output, "library-installs after");
    assert_eq!(
        records_after["installs"], installs_before,
        "写入失败后安装记录不得变化"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "local edits after failed write");
    let trae_entry = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@trae")
        .expect("trae 本机修改条目应仍在");
    assert_eq!(
        trae_entry["state"], "kept",
        "写入失败后本机自管标记必须保留：{trae_entry}"
    );
    let backups = listing["backups"].as_array().expect("backups");
    assert!(
        backups
            .iter()
            .any(|entry| entry["path"] == json!(backup_path_str)),
        "backups 应包含本次备份路径 {backup_path_str}：{listing}"
    );
}

#[test]
fn pin_and_rollback_of_locally_modified_install_reuse_local_edit_reason() {
    let (fix, r1) = prepare_copy_installs();
    let _r2 = make_r2(&fix.iso, &r1);

    let mut pin_cursor_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--version".to_string(),
        "1.3.0".to_string(),
        "--json".to_string(),
    ];
    let pin_preview_output = run_owned_with_fail_point(&pin_cursor_args, &fix.iso, COPY_ONLY);
    let pin_preview = json_stdout(&pin_preview_output, "library-pin preview");
    let pin_preview_id = pin_preview["previewId"]
        .as_str()
        .expect("pin previewId")
        .to_string();
    pin_cursor_args.insert(pin_cursor_args.len() - 1, "--preview-id".to_string());
    pin_cursor_args.insert(pin_cursor_args.len() - 1, pin_preview_id);
    let pin_confirm_output =
        confirm::write(|| run_owned_with_fail_point(&pin_cursor_args, &fix.iso, COPY_ONLY));
    let pin_confirmed = json_stdout(&pin_confirm_output, "library-pin confirm");
    assert_eq!(
        item(&pin_confirmed, "pdf-tools@cursor")["result"],
        "succeeded",
        "{pin_confirmed}"
    );

    let cursor_skill = fix.iso.join("home/.cursor/skills/pdf-tools/SKILL.md");
    let mut cursor_text = fs::read_to_string(&cursor_skill).unwrap();
    cursor_text.push_str("本机手工修改\n");
    fs::write(&cursor_skill, cursor_text).unwrap();

    let rollback_args = vec![
        "library-rollback".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--version".to_string(),
        "1.2.0".to_string(),
        "--json".to_string(),
    ];
    let before_rollback_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let rollback_output = run_owned(&rollback_args, &fix.iso);
    let rollback_preview = json_stdout(&rollback_output, "library-rollback preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_rollback_preview,
        "rollback 预览必须零写入"
    );
    let rollback_item = item(&rollback_preview, "pdf-tools@cursor");
    assert_eq!(rollback_item["status"], "blocked", "{rollback_item}");
    assert_eq!(rollback_item["selectable"], false, "{rollback_item}");
    let rollback_reason = rollback_item["reason"].as_str().expect("rollback reason");
    for expected in [
        "本机已修改",
        "library-local-keep pdf-tools --target cursor",
        "library-local-save pdf-tools --target cursor",
        "library-distribute pdf-tools --replace cursor",
        "暂不回退",
    ] {
        assert!(
            rollback_reason.contains(expected),
            "rollback reason 缺少 {expected}：{rollback_reason}"
        );
    }

    hand_edit_trae(&fix.iso);
    let pin_trae_args = vec![
        "library-pin".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--version".to_string(),
        "1.3.0".to_string(),
        "--json".to_string(),
    ];
    let before_pin_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let pin_output = run_owned(&pin_trae_args, &fix.iso);
    let pin_blocked = json_stdout(&pin_output, "library-pin blocked preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_pin_preview,
        "pin 预览必须零写入"
    );
    let pin_item = item(&pin_blocked, "pdf-tools@trae");
    assert_eq!(pin_item["status"], "blocked", "{pin_item}");
    assert_eq!(pin_item["selectable"], false, "{pin_item}");
    let pin_reason = pin_item["reason"].as_str().expect("pin reason");
    for expected in [
        "本机已修改",
        "library-local-keep pdf-tools --target trae",
        "library-local-save pdf-tools --target trae",
        "library-distribute pdf-tools --replace trae",
        "暂不固定",
    ] {
        assert!(
            pin_reason.contains(expected),
            "pin reason 缺少 {expected}：{pin_reason}"
        );
    }
}

#[test]
fn deleted_skill_kept_items_and_local_edits_listing_offer_no_replace() {
    let fix = fixture();
    migrate(&fix.iso);
    let r1 = general_revision(&fix.iso, "pdf-tools");
    for target in ["opencode", "trae", "cursor"] {
        verify_revision(&fix.iso, &r1, target);
    }
    let installed = install_copy_confirmed(&fix.iso, &["opencode", "cursor"]);
    assert_eq!(installed["executed"], true);

    let modified_opencode = fix
        .iso
        .join("home/.config/opencode/skills/pdf-tools/SKILL.md");
    let mut opencode_text = fs::read_to_string(&modified_opencode).unwrap();
    opencode_text.push_str("X 本机修改\n");
    fs::write(&modified_opencode, opencode_text).unwrap();

    let modified_cursor = fix.iso.join("home/.cursor/skills/pdf-tools/SKILL.md");
    let mut cursor_text = fs::read_to_string(&modified_cursor).unwrap();
    cursor_text.push_str("Z 本机修改\n");
    fs::write(&modified_cursor, cursor_text).unwrap();
    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "pdf-tools",
                "--target",
                "cursor",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&keep, "library-local-keep")["status"], "kept");

    let trae_dir = fix.iso.join("home/.trae/skills/pdf-tools");
    fs::create_dir_all(&trae_dir).unwrap();
    fs::write(
        trae_dir.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: foreign\n---\n\n外来实现。\n",
    )
    .unwrap();
    let replace_output = run_owned(&replace_args("trae"), &fix.iso);
    let replace = json_stdout(&replace_output, "occupied trae replace preview");
    let preview_id = replace["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirm_output = confirm::write(|| {
        run_owned(
            &confirm_args(
                replace_args("trae"),
                &preview_id,
                &["--select", "pdf-tools@trae#local"],
            ),
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&confirm_output, "occupied trae keepLocal confirm");
    assert_eq!(
        item(&confirmed, "pdf-tools@trae#local")["result"],
        "succeeded",
        "{confirmed}"
    );

    let delete = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &fix.iso));
    json_stdout(&delete, "library-delete");

    let preview_output = run(&["library-distribute", "pdf-tools", "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "deleted distribution preview");
    let cursor = item(&preview, "pdf-tools@cursor");
    assert_eq!(cursor["status"], "blocked", "{cursor}");
    let cursor_reason = cursor["reason"].as_str().expect("cursor reason");
    assert!(
        cursor_reason.contains("本机自管的内容不会被移除"),
        "cursor reason 应说明本机自管不会被移除：{cursor_reason}"
    );
    assert!(
        cursor_reason.contains("library-local-save pdf-tools --target cursor"),
        "cursor reason 应提供存回命令：{cursor_reason}"
    );
    assert!(
        !cursor_reason.contains("--replace"),
        "已删除技能的本机自管项不得提供 --replace：{cursor_reason}"
    );
    assert_eq!(
        cursor["localEdit"]["options"],
        json!(["save"]),
        "已删除技能的本机自管项只应提供 save：{cursor}"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "local edits after delete");
    let installs = listing["installs"].as_array().expect("installs");
    for entry in installs {
        let reason = entry["reason"].as_str().expect("entry reason");
        assert!(
            !reason.contains("--replace"),
            "已删除技能的条目不得提供 --replace：{entry}"
        );
        assert!(
            !entry["options"]
                .as_array()
                .expect("options")
                .iter()
                .any(|option| option == "replace"),
            "已删除技能的条目不得含 replace 选项：{entry}"
        );
    }
    let opencode = installs
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@opencode")
        .expect("opencode entry");
    assert_eq!(opencode["state"], "localModified", "{opencode}");
    assert_eq!(opencode["options"], json!(["keep", "save"]), "{opencode}");
    let opencode_reason = opencode["reason"].as_str().expect("opencode reason");
    for expected in [
        "library-local-keep pdf-tools --target opencode",
        "library-local-save pdf-tools --target opencode",
    ] {
        assert!(
            opencode_reason.contains(expected),
            "opencode reason 缺少 {expected}：{opencode_reason}"
        );
    }
    let cursor_entry = installs
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@cursor")
        .expect("cursor entry");
    assert_eq!(cursor_entry["state"], "kept", "{cursor_entry}");
    assert_eq!(cursor_entry["options"], json!(["save"]), "{cursor_entry}");
    assert!(
        cursor_entry["reason"]
            .as_str()
            .expect("cursor entry reason")
            .contains("library-local-save pdf-tools --target cursor"),
        "cursor entry reason 应提供存回命令：{cursor_entry}"
    );
    let trae_entry = installs
        .iter()
        .find(|entry| entry["id"] == "pdf-tools@trae")
        .expect("trae entry");
    assert_eq!(trae_entry["state"], "kept", "{trae_entry}");
    assert_eq!(trae_entry["options"], json!([]), "{trae_entry}");
    assert!(
        trae_entry["reason"]
            .as_str()
            .expect("trae entry reason")
            .contains("自行删除"),
        "trae entry reason 应提示自行删除：{trae_entry}"
    );

    let save = run(
        &[
            "library-local-save",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(
        json_stdout(&save, "library-local-save")["status"],
        "saved",
        "已删除技能本机自管项的 save 选项应可执行"
    );
}

#[test]
fn replace_placement_failure_reports_kept_backup_location() {
    let (fix, _r1, _r2, trae_before, _fp) = prepare_replace_scenario();
    let trae_dir = fix.iso.join("home/.trae/skills/pdf-tools");

    let preview_output = run_owned(&replace_args("trae"), &fix.iso);
    let preview = json_stdout(&preview_output, "replace preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirm_output = confirm::write(|| {
        run_owned_with_fail_point(
            &confirm_args(
                replace_args("trae"),
                &preview_id,
                &["--select", "pdf-tools@trae"],
            ),
            &fix.iso,
            "distribution:update-swap",
        )
    });
    let confirmed = json_stdout(&confirm_output, "replace swap-failure confirm");

    let trae_result = item(&confirmed, "pdf-tools@trae");
    assert_eq!(trae_result["result"], "failed", "{trae_result}");
    let reason = trae_result["reason"].as_str().expect("trae reason");
    assert!(
        reason.contains("替换失败"),
        "reason 应说明替换失败：{reason}"
    );
    let backup_path = trae_result["backup"]["path"]
        .as_str()
        .expect("backup.path 应存在")
        .to_string();
    let backup_id = trae_result["backup"]["id"]
        .as_str()
        .expect("backup.id 应存在")
        .to_string();
    assert!(
        reason.contains(&backup_path),
        "reason 应逐字包含备份路径 {backup_path}：{reason}"
    );
    assert!(
        reason.contains(&backup_id),
        "reason 应逐字包含备份编号 {backup_id}：{reason}"
    );
    let backup_dir = PathBuf::from(&backup_path);
    assert!(
        backup_dir.exists(),
        "备份目录应存在：{}",
        backup_dir.display()
    );
    assert_eq!(
        full_snapshot(&backup_dir, &[]),
        trae_before,
        "备份内容必须等于替换前本机目录"
    );
    assert_eq!(
        full_snapshot(&trae_dir, &[]),
        trae_before,
        "放置失败后 trae 目录必须逐字节不变"
    );

    let listing_output = run(&["library-local-edits", "--json"], &fix.iso);
    let listing = json_stdout(&listing_output, "local edits after swap failure");
    let backups = listing["backups"].as_array().expect("backups");
    assert!(
        backups.iter().any(|entry| {
            entry["path"] == json!(backup_path) && entry["id"] == json!(backup_id)
        }),
        "backups 应含本次备份 {backup_path} / {backup_id}：{listing}"
    );
}
