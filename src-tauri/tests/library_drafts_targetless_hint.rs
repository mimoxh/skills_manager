//! P4 #11：--target 用在无目标变体上时，说明该变体按通用变体对待。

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
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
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

fn write_skill(dir: &Path, name: &str, version: &str, body: &str, extra: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {name} 描述\nversion: \"{version}\"\n---\n\n{body}\n"
        ),
    )
    .unwrap();
    for (relative, content) in extra {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn write_pdf_hub(iso: &Path, dir_name: &str, body: &str) {
    write_skill(
        &iso.join("hub").join(dir_name),
        "pdf-tools",
        "1.2.0",
        body,
        &[("scripts/run.txt", "run-script-bytes\n")],
    );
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

fn import_alt_variant(iso: &Path) -> String {
    let source = iso.join("inbox/pdf-tools-alt-source");
    write_skill(
        &source,
        "pdf-tools",
        "1.2.0",
        "alt 变体正文。",
        &[("notes.txt", "alt notes\n")],
    );
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &source_arg,
                "--select",
                ".",
                "--decide",
                ".=variant:alt",
                "--json",
            ],
            iso,
        )
    });
    let outcome = json_stdout(&output, "导入 alt 变体");
    assert_eq!(outcome["imported"][0]["status"], "added");
    assert_eq!(outcome["imported"][0]["variant"], "alt");
    outcome["imported"][0]["revision"]
        .as_str()
        .expect("alt 修订")
        .to_string()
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

fn create_edited_draft(iso: &Path, revision: &str, marker: &str) -> (String, PathBuf) {
    let output = run(&["draft-create", "--from", revision, "--json"], iso);
    let created = json_stdout(&output, "draft-create");
    let id = created["id"].as_str().expect("draft id").to_string();
    let path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = path.join("SKILL.md");
    let mut text = fs::read_to_string(&skill_md).unwrap();
    text.push_str(&format!("\n{marker}\n"));
    fs::write(skill_md, text).unwrap();
    (id, path)
}

#[test]
fn target_on_targetless_variant_explains_it_is_general() {
    let fix = fixture();
    write_pdf_hub(&fix.iso, "pdf-tools", "通用正文。");
    write_harness_state(&fix.iso, &["cursor"]);
    migrate(&fix.iso);
    let initial = show(&fix.iso, "pdf-tools");
    let general = recommended_revision(&initial, "general");
    assert!(!general.is_empty());
    let alt = import_alt_variant(&fix.iso);

    let (draft_id, _) = create_edited_draft(&fix.iso, &alt, "TARGETLESS-HINT-MARKER");
    verify_draft_manual(&fix.iso, &draft_id, "cursor");
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let args = vec![
        "draft-promote".to_string(),
        draft_id.clone(),
        "--variant".to_string(),
        "alt".to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--json".to_string(),
    ];
    let output = run_owned(&args, &fix.iso);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("通用变体"), "stderr: {stderr}");
    assert!(stderr.contains("新建专用变体"), "stderr: {stderr}");
    assert!(!stderr.contains("已有目标 []"), "stderr: {stderr}");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "失败的 draft-promote 不得写 data/library"
    );

    let output = confirm::write(|| run(&["draft-promote", &draft_id, "--json"], &fix.iso));
    let promoted = json_stdout(&output, "不带 target 归入无目标变体");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["variant"], "alt");
}
