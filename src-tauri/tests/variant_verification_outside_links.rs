//! P4 #10：内容检查标出越界符号链接，且不跟随链接读取外部内容。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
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
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = iso.join("home").join(directory).join("skills");
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "cursor" => "Cursor",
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
    write_harness_state(&fix.iso, &["cursor"]);
    migrate(&fix.iso);
    let detail = show(&fix.iso, "link-skill");
    let revision = recommended_revision(&detail, "general");
    (fix, revision, absolute_target)
}

#[cfg(unix)]
#[test]
fn content_check_flags_outside_links_without_following_them() {
    let (fix, revision, absolute_target) = link_skill_fixture();
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                "cursor",
                "--manual",
                "passed",
                "--json",
            ],
            &fix.iso,
        )
    });
    let verified = json_stdout(&output, "library-verify outside links");
    assert!(verified["status"].is_string());
    assert!(verified["structure"].is_object());
    assert!(verified["load"].is_object());
    assert!(verified["content"].is_object());
    assert!(verified["content"]["previousRevision"].is_null());
    assert_eq!(
        verified["content"]["flags"],
        json!([
            {"path":"outside-abs.md","kinds":["outsideLink"],"change":"added"},
            {"path":"outside-rel.md","kinds":["outsideLink"],"change":"added"}
        ])
    );

    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                "cursor",
                "--manual",
                "passed",
            ],
            &fix.iso,
        )
    });
    assert!(
        output.status.success(),
        "人类输出 library-verify 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("  - [新增] outside-abs.md  越界符号链接"),
        "stdout: {stdout}"
    );

    let output = run(&["draft-create", "--from", &revision, "--json"], &fix.iso);
    let created = json_stdout(&output, "draft-create outside links");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    std::os::unix::fs::symlink(&absolute_target, draft_path.join("new-outside.md")).unwrap();
    let output = run(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "cursor",
            "--manual",
            "passed",
            "--json",
        ],
        &fix.iso,
    );
    let draft_verified = json_stdout(&output, "draft-verify outside links");
    assert_eq!(
        draft_verified["content"]["flags"],
        json!([{"path":"new-outside.md","kinds":["outsideLink"],"change":"added"}])
    );
}
