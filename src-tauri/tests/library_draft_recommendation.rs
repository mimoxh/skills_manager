//! 衔接测试：#11 草稿入库必须遵守 #12 推荐版本规则。
//!
//! 只通过真实程序 CLI 调用；子进程只设置隔离根目录。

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

fn show_skill(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn library_json(iso: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(iso.join("data/library/library.json")).expect("library.json"),
    )
    .expect("library.json 应为 JSON")
}

fn write_library_json(iso: &Path, value: &Value) {
    fs::write(
        iso.join("data/library/library.json"),
        serde_json::to_vec_pretty(value).unwrap(),
    )
    .unwrap();
}

fn variant_by_name<'a>(skill: &'a Value, name: &str) -> &'a Value {
    skill["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("应有变体 {name}"))
}

fn show_variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    variant_by_name(show, name)
}

fn library_skill<'a>(library: &'a Value, name: &str) -> &'a Value {
    library["skills"]
        .as_array()
        .expect("library.skills")
        .iter()
        .find(|skill| skill["name"] == name)
        .unwrap_or_else(|| panic!("library.json 应有 Skill {name}"))
}

fn general_revision(iso: &Path, skill: &str) -> String {
    let show = show_skill(iso, skill);
    show_variant(&show, "general")["versions"]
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

fn create_draft(iso: &Path, revision: &str) -> Value {
    let output = run(&["draft-create", "--from", revision, "--json"], iso);
    json_stdout(&output, "draft-create")
}

fn edit_draft(draft: &Value, marker: &str) {
    let path = PathBuf::from(draft["path"].as_str().expect("draft path"));
    let skill_md = path.join("SKILL.md");
    let mut text = fs::read_to_string(&skill_md).expect("draft SKILL.md");
    text.push_str(&format!("\n{marker}\n"));
    fs::write(skill_md, text).unwrap();
}

fn verify_manual_passed(iso: &Path, draft_id: &str, target: &str) {
    let args = vec![
        "draft-verify".to_string(),
        draft_id.to_string(),
        "--target".to_string(),
        target.to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let output = run_owned(&args, iso);
    let verified = json_stdout(&output, "draft-verify manual passed");
    assert_eq!(verified["status"], "passed");
}

fn promote_draft(iso: &Path, draft_id: &str, variant: &str, targets: &[&str]) -> Value {
    let mut args = vec![
        "draft-promote".to_string(),
        draft_id.to_string(),
        "--variant".to_string(),
        variant.to_string(),
    ];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    json_stdout(&output, "draft-promote")
}

fn create_verify_promote(
    iso: &Path,
    from_revision: &str,
    marker: &str,
    variant: &str,
    targets: &[&str],
) -> Value {
    let draft = create_draft(iso, from_revision);
    edit_draft(&draft, marker);
    let draft_id = draft["id"].as_str().expect("draft id").to_string();
    verify_manual_passed(iso, &draft_id, "cursor");
    promote_draft(iso, &draft_id, variant, targets)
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

fn assert_recommended(variant: &Value, revision: &str, mode: &str) {
    let recommended = &variant["recommended"];
    assert_eq!(
        recommended["revision"], revision,
        "recommended：{recommended}"
    );
    assert_eq!(recommended["mode"], mode, "recommended：{recommended}");
}

#[test]
fn draft_promotion_initializes_new_variant_but_never_moves_existing_recommendation() {
    let fix = fixture();
    migrate(&fix.iso);
    let r0 = general_revision(&fix.iso, "pdf-tools");
    let initial_show = show_skill(&fix.iso, "pdf-tools");
    assert_recommended(show_variant(&initial_show, "general"), &r0, "auto");

    let first = create_verify_promote(
        &fix.iso,
        &r0,
        "cursor-only 第一修订",
        "cursor-only",
        &["cursor"],
    );
    assert_eq!(first["status"], "added");
    assert_eq!(first["newVariant"], true);
    let first_revision = first["revision"].as_str().expect("first revision");

    let show = show_skill(&fix.iso, "pdf-tools");
    assert_recommended(show_variant(&show, "cursor-only"), first_revision, "auto");
    assert_recommended(show_variant(&show, "general"), &r0, "auto");
    assert_eq!(
        show_variant(&show, "cursor-only")["targets"],
        json!(["cursor"])
    );

    let library = library_json(&fix.iso);
    let stored =
        &variant_by_name(library_skill(&library, "pdf-tools"), "cursor-only")["recommended"];
    assert_eq!(stored["revision"], first_revision);
    assert_eq!(stored["mode"], "auto");
    assert!(
        stored.get("setAt").is_none(),
        "自动推荐不应写入 setAt：{stored}"
    );

    let history_output = run(
        &[
            "library-history",
            "pdf-tools",
            "--variant",
            "cursor-only",
            "--json",
        ],
        &fix.iso,
    );
    let cursor_history = json_stdout(&history_output, "library-history cursor-only");
    let history_recommended = &cursor_history["variants"][0]["recommended"];
    assert_eq!(history_recommended["revision"], first_revision);
    assert_eq!(history_recommended["mode"], "auto");
    assert_eq!(
        history_entry(&cursor_history, first_revision)["recommended"],
        true
    );

    let second = create_verify_promote(
        &fix.iso,
        first_revision,
        "cursor-only 第二修订",
        "cursor-only",
        &["cursor"],
    );
    assert_eq!(second["status"], "added");
    assert_eq!(second["newVariant"], false);
    let second_revision = second["revision"].as_str().expect("second revision");

    let show = show_skill(&fix.iso, "pdf-tools");
    assert_recommended(show_variant(&show, "cursor-only"), first_revision, "auto");
    let history_output = run(
        &[
            "library-history",
            "pdf-tools",
            "--variant",
            "cursor-only",
            "--json",
        ],
        &fix.iso,
    );
    let cursor_history = json_stdout(&history_output, "library-history second");
    let history_recommended = &cursor_history["variants"][0]["recommended"];
    assert_eq!(history_recommended["revision"], first_revision);
    assert_eq!(history_recommended["mode"], "auto");
    assert_eq!(
        history_entry(&cursor_history, first_revision)["recommended"],
        true
    );
    assert_eq!(
        history_entry(&cursor_history, second_revision)["recommended"],
        false,
        "已有变体的新修订不得自动变成推荐"
    );

    let general_add = create_verify_promote(&fix.iso, &r0, "general 新修订", "general", &[]);
    assert_eq!(general_add["status"], "added");
    let show = show_skill(&fix.iso, "pdf-tools");
    assert_recommended(show_variant(&show, "general"), &r0, "auto");

    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--variant",
                "cursor-only",
                "--revision",
                second_revision,
                "--json",
            ],
            &fix.iso,
        )
    });
    let manual = json_stdout(&output, "library-recommend cursor-only second");
    assert_eq!(manual["status"], "changed");
    assert_eq!(manual["recommended"]["revision"], second_revision);
    assert_eq!(manual["recommended"]["mode"], "manual");
    let set_at = manual["recommended"]["setAt"]
        .as_str()
        .expect("手动推荐应有 setAt")
        .to_string();

    let third = create_verify_promote(
        &fix.iso,
        second_revision,
        "cursor-only 第三修订",
        "cursor-only",
        &["cursor"],
    );
    assert_eq!(third["status"], "added");

    let show = show_skill(&fix.iso, "pdf-tools");
    let recommended = &show_variant(&show, "cursor-only")["recommended"];
    assert_eq!(recommended["revision"], second_revision);
    assert_eq!(recommended["mode"], "manual");
    assert_eq!(
        recommended["setAt"].as_str().expect("setAt"),
        set_at,
        "再次入库不得改写手动手动改选的 setAt"
    );
}

#[test]
fn legacy_missing_recommendation_is_frozen_to_initial_revision_on_draft_promote() {
    let fix = fixture();
    migrate(&fix.iso);
    let r0 = general_revision(&fix.iso, "pdf-tools");

    let mut library = library_json(&fix.iso);
    let skills = library["skills"].as_array_mut().expect("skills");
    let pdf = skills
        .iter_mut()
        .find(|skill| skill["name"] == "pdf-tools")
        .expect("pdf-tools");
    let variants = pdf["variants"].as_array_mut().expect("variants");
    let general = variants
        .iter_mut()
        .find(|variant| variant["name"] == "general")
        .expect("general");
    general
        .as_object_mut()
        .expect("general object")
        .remove("recommended");
    write_library_json(&fix.iso, &library);

    let promoted = create_verify_promote(&fix.iso, &r0, "旧格式 general 新修订", "general", &[]);
    assert_eq!(promoted["status"], "added");
    let new_revision = promoted["revision"].as_str().expect("new revision");
    assert_ne!(new_revision, r0);

    let library = library_json(&fix.iso);
    let stored = &variant_by_name(library_skill(&library, "pdf-tools"), "general")["recommended"];
    assert_eq!(
        stored["revision"], r0,
        "缺失 recommended 应按初始规则冻结到 R0，而不是新修订：{stored}"
    );
    assert_eq!(stored["mode"], "auto");
    assert!(
        stored.get("setAt").is_none(),
        "自动推荐不应有 setAt：{stored}"
    );
}
