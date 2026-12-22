//! P4 #16：含越界符号链接的修订不得安装；同一计划中的其他目标不受影响。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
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

fn isolated_instance(root: &Path, name: &str) -> PathBuf {
    let iso = root.join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    iso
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
                .any(|excluded| rel == *excluded || rel.starts_with(&format!("{excluded}/")))
            {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if metadata.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, exclude, out);
            } else if metadata.is_file() {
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

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

/// 安装意图统一走预览加编号确认：先取 previewId，再用同一组参数确认。
fn run_install_confirmed(args: &[&str], iso: &Path) -> Output {
    let preview_output = run(args, iso);
    let preview = json_stdout(&preview_output, "library-install preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    let mut confirmed: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let json_position = confirmed
        .iter()
        .position(|arg| arg == "--json")
        .expect("安装参数应含 --json");
    confirmed.insert(json_position, "--preview-id".to_string());
    confirmed.insert(json_position + 1, preview_id);
    let refs: Vec<&str> = confirmed.iter().map(String::as_str).collect();
    confirm::write(|| run(&refs, iso))
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    Fixture { iso, _temp: temp }
}

fn write_harness_state(iso: &Path, targets: &[&str]) {
    let agents: Vec<Value> = targets
        .iter()
        .map(|target| {
            let directory = match *target {
                "cursor" => ".cursor",
                "trae" => ".trae",
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = iso.join("home").join(directory).join("skills");
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "cursor" => "Cursor",
                    "trae" => "Trae",
                    other => other,
                },
                "type": target,
                "skillsPath": skills.to_string_lossy(),
            })
        })
        .collect();
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&json!({ "agents": agents })).unwrap(),
    )
    .unwrap();
}

fn migrate(iso: &Path) {
    let output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
    let confirm = json_stdout(&output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("缺少变体 {name}：{show}"))
}

fn recommended_revision(show: &Value, variant_name: &str) -> String {
    variant(show, variant_name)["recommended"]["revision"]
        .as_str()
        .expect("推荐修订")
        .to_string()
}

fn install_item<'a>(plan: &'a Value, target: &str) -> &'a Value {
    plan["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["target"] == target)
        .unwrap_or_else(|| panic!("安装计划缺少 {target}：{plan}"))
}

fn verify_library_manual(iso: &Path, revision: &str, target: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                revision,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ],
            iso,
        )
    });
    let outcome = json_stdout(&output, "library-verify manual");
    assert_eq!(outcome["status"], "passed");
}

fn verify_draft_manual(iso: &Path, draft_id: &str, target: &str) {
    let output = run(
        &[
            "draft-verify",
            draft_id,
            "--target",
            target,
            "--manual",
            "passed",
            "--json",
        ],
        iso,
    );
    let outcome = json_stdout(&output, "draft-verify manual");
    assert_eq!(outcome["status"], "passed");
}

fn assert_symlink(path: &Path, expected_target: &str) {
    assert!(
        fs::symlink_metadata(path)
            .expect("应为符号链接")
            .file_type()
            .is_symlink(),
        "{} 应为符号链接",
        path.display()
    );
    assert_eq!(
        fs::read_link(path).unwrap().to_string_lossy(),
        expected_target,
        "{} 的链接目标",
        path.display()
    );
}

#[cfg(unix)]
fn link_skill_fixture() -> (Fixture, String, String) {
    let fix = fixture();
    let elsewhere = fix.iso.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let secret = elsewhere.join("secret.txt");
    fs::write(&secret, "#!/bin/sh\necho outside-secret\n").unwrap();
    let skill = fix.iso.join("hub/link-skill");
    fs::create_dir_all(skill.join("docs")).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: link-skill\ndescription: 链接技能\nversion: \"1.0.0\"\n---\n\n正文。\n",
    )
    .unwrap();
    fs::write(skill.join("docs/real.md"), "real-doc\n").unwrap();
    std::os::unix::fs::symlink("real.md", skill.join("docs/alias.md")).unwrap();
    std::os::unix::fs::symlink("../SKILL.md", skill.join("docs/up-inside.md")).unwrap();
    let absolute_target = secret.to_string_lossy().to_string();
    std::os::unix::fs::symlink(&absolute_target, skill.join("outside-abs.md")).unwrap();
    std::os::unix::fs::symlink("../../elsewhere/secret.txt", skill.join("outside-rel.md")).unwrap();
    write_harness_state(&fix.iso, &["cursor", "trae"]);
    migrate(&fix.iso);
    let detail = show(&fix.iso, "link-skill");
    let revision = recommended_revision(&detail, "general");
    (fix, revision, absolute_target)
}

#[cfg(unix)]
#[test]
fn install_refuses_revision_with_outside_links_and_installs_other_items() {
    let (fix, revision, absolute_target) = link_skill_fixture();
    verify_library_manual(&fix.iso, &revision, "cursor");

    let output = run(&["draft-create", "--from", &revision, "--json"], &fix.iso);
    let created = json_stdout(&output, "draft-create link-skill");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    fs::remove_file(draft_path.join("outside-abs.md")).unwrap();
    fs::remove_file(draft_path.join("outside-rel.md")).unwrap();
    verify_draft_manual(&fix.iso, &draft_id, "trae");
    let args = vec![
        "draft-promote".to_string(),
        draft_id,
        "--variant".to_string(),
        "trae-only".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let output = confirm::write(|| run_owned(&args, &fix.iso));
    let promoted = json_stdout(&output, "draft-promote trae-only");
    assert_eq!(promoted["status"], "added");
    let trae_revision = promoted["revision"]
        .as_str()
        .expect("trae 修订")
        .to_string();

    let data_before = full_snapshot(&fix.iso.join("data"), &[]);
    let home_before = full_snapshot(&fix.iso.join("home"), &[]);
    let output = run(
        &[
            "library-install",
            "link-skill",
            "--target",
            "cursor",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let plan = json_stdout(&output, "越界链接安装计划");
    let cursor = install_item(&plan, "cursor");
    assert_eq!(cursor["status"], "blocked");
    assert_eq!(
        cursor["outsideLinks"],
        json!([
            {"path":"outside-abs.md","target":absolute_target},
            {"path":"outside-rel.md","target":"../../elsewhere/secret.txt"}
        ])
    );
    let reason = cursor["reason"].as_str().expect("cursor blocked reason");
    assert!(reason.contains("outside-abs.md"), "reason: {reason}");
    assert!(reason.contains("outside-rel.md"), "reason: {reason}");
    assert!(reason.contains("技能目录之外"), "reason: {reason}");
    let trae = install_item(&plan, "trae");
    assert_eq!(trae["status"], "ready");
    assert_eq!(trae["variant"], "trae-only");
    assert_eq!(trae["revision"], json!(trae_revision));
    assert!(
        trae.get("outsideLinks").is_none(),
        "ready 项不应有序列化的 outsideLinks 字段：{trae}"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data"), &[]),
        data_before,
        "安装计划不得写 data/"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home"), &[]),
        home_before,
        "安装计划不得写 Harness 目录"
    );

    let output = run_install_confirmed(
        &[
            "library-install",
            "link-skill",
            "--target",
            "cursor",
            "--target",
            "trae",
            "--json",
        ],
        &fix.iso,
    );
    let executed = json_stdout(&output, "执行越界链接安装计划");
    let cursor = install_item(&executed, "cursor");
    assert_eq!(cursor["status"], "blocked");
    assert_eq!(
        cursor["outsideLinks"],
        json!([
            {"path":"outside-abs.md","target":absolute_target},
            {"path":"outside-rel.md","target":"../../elsewhere/secret.txt"}
        ])
    );
    assert!(
        fs::symlink_metadata(fix.iso.join("home/.cursor/skills/link-skill")).is_err(),
        "cursor 不得安装含越界链接的修订"
    );
    let trae = install_item(&executed, "trae");
    assert_eq!(trae["status"], "installed");
    let install_dir = fix.iso.join("home/.trae/skills/link-skill");
    assert_symlink(&install_dir.join("docs/alias.md"), "real.md");
    assert_symlink(&install_dir.join("docs/up-inside.md"), "../SKILL.md");
    assert!(
        fs::symlink_metadata(install_dir.join("outside-abs.md")).is_err(),
        "outside-abs.md 不得作为文件或符号链接出现在 trae 安装目录"
    );
    assert!(
        fs::symlink_metadata(install_dir.join("outside-rel.md")).is_err(),
        "outside-rel.md 不得作为文件或符号链接出现在 trae 安装目录"
    );

    let output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-installs outside links");
    let records: Vec<&Value> = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .filter(|record| record["skill"] == "link-skill")
        .collect();
    assert_eq!(records.len(), 1, "link-skill 只应有 trae 安装记录");
    assert_eq!(records[0]["target"], "trae");
}
