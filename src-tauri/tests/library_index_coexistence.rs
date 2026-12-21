//! 衔接测试：#11 变体 targets、#20 分类与 #12 推荐在同一个 library.json 中共存。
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
    fs::write(iso.join("data/state.json"), b"{\"agents\":[]}\n").unwrap();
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

fn library_json(iso: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(iso.join("data/library/library.json")).expect("library.json"),
    )
    .expect("library.json 应为 JSON")
}

fn show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn library_skill<'a>(library: &'a Value, name: &str) -> &'a Value {
    library["skills"]
        .as_array()
        .expect("library.skills")
        .iter()
        .find(|skill| skill["name"] == name)
        .unwrap_or_else(|| panic!("library.json 应有 Skill {name}"))
}

fn variant_by_name<'a>(skill: &'a Value, name: &str) -> &'a Value {
    skill["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("应有变体 {name}"))
}

fn general_revision(iso: &Path, skill: &str) -> String {
    let show = show(iso, skill);
    variant_by_name(&show, "general")["versions"]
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

fn add_category(iso: &Path, name: &str) {
    let output = confirm::write(|| run(&["library-category-add", name, "--json"], iso));
    assert_eq!(
        json_stdout(&output, "library-category-add")["status"],
        "added"
    );
}

fn set_categories(iso: &Path, categories: &[&str]) {
    let mut args = vec!["library-category-set".to_string(), "pdf-tools".to_string()];
    for category in categories {
        args.push("--category".to_string());
        args.push((*category).to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    let outcome = json_stdout(&output, "library-category-set");
    assert!(matches!(
        outcome["status"].as_str(),
        Some("updated" | "unchanged")
    ));
}

fn add_general_revision(iso: &Path, marker: &str) -> String {
    let dir = iso.join("inbox/pdf-tools-general-new");
    write_skill(
        &dir,
        &format!(
            "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.3.0\"\n---\n\n{marker}\n"
        ),
    );
    let arg = dir.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &arg, "--skill", "pdf-tools", "--json"],
            iso,
        )
    });
    let added = json_stdout(&output, "library-add general second");
    assert_eq!(added["status"], "added");
    added["revision"]
        .as_str()
        .expect("general second revision")
        .to_string()
}

fn recommend_revision(iso: &Path, revision: &str) -> Value {
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                revision,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-recommend")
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

fn verify_manual_passed(iso: &Path, draft_id: &str) {
    let args = vec![
        "draft-verify".to_string(),
        draft_id.to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let output = run_owned(&args, iso);
    assert_eq!(
        json_stdout(&output, "draft-verify manual passed")["status"],
        "passed"
    );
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

fn promote_cursor_variant(iso: &Path, from_revision: &str, marker: &str) -> String {
    let draft = create_draft(iso, from_revision);
    edit_draft(&draft, marker);
    let draft_id = draft["id"].as_str().expect("draft id").to_string();
    verify_manual_passed(iso, &draft_id);
    let promoted = promote_draft(iso, &draft_id, "cursor-only", &["cursor"]);
    assert_eq!(promoted["status"], "added");
    promoted["revision"]
        .as_str()
        .expect("cursor revision")
        .to_string()
}

fn assert_pdf_coexistence(
    library: &Value,
    categories: &[&str],
    general_revision: &str,
    general_mode: &str,
    cursor_revision: &str,
) {
    let pdf = library_skill(library, "pdf-tools");
    let expected_categories: Vec<Value> = categories
        .iter()
        .map(|name| json!({"name": name, "locked": true}))
        .collect();
    assert_eq!(pdf["categories"], json!(expected_categories));
    let variant_names: Vec<&str> = pdf["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|variant| variant["name"].as_str().expect("variant name"))
        .collect();
    assert_eq!(
        variant_names,
        ["general", "cursor-only"],
        "general 应排在前，专用变体排在后"
    );

    let general = variant_by_name(pdf, "general");
    assert_eq!(general["targets"], json!([]));
    assert_eq!(general["recommended"]["revision"], general_revision);
    assert_eq!(general["recommended"]["mode"], general_mode);
    if general_mode == "manual" {
        assert!(
            general["recommended"]["setAt"].as_str().is_some(),
            "手动推荐应有 setAt：{general}"
        );
    }

    let cursor = variant_by_name(pdf, "cursor-only");
    assert_eq!(cursor["targets"], json!(["cursor"]));
    assert_eq!(cursor["recommended"]["revision"], cursor_revision);
    assert_eq!(cursor["recommended"]["mode"], "auto");
    assert!(
        cursor["recommended"].get("setAt").is_none(),
        "自动推荐不应有 setAt：{cursor}"
    );
}

fn strip_timestamp_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("createdAt");
            map.remove("importedAt");
            for child in map.values_mut() {
                strip_timestamp_keys(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                strip_timestamp_keys(child);
            }
        }
        _ => {}
    }
}

fn prepare_xy_categories(iso: &Path) {
    add_category(iso, "X");
    add_category(iso, "Y");
}

#[test]
fn category_variant_targets_and_recommendation_coexist_across_writes() {
    let fix = fixture();
    migrate(&fix.iso);
    prepare_xy_categories(&fix.iso);
    set_categories(&fix.iso, &["X"]);

    let r0 = general_revision(&fix.iso, "pdf-tools");
    let cursor_revision = promote_cursor_variant(&fix.iso, &r0, "cursor-only 初始修订");
    let general_second = add_general_revision(&fix.iso, "general 第二修订");
    let manual = recommend_revision(&fix.iso, &general_second);
    assert_eq!(manual["status"], "changed");
    assert_eq!(manual["recommended"]["mode"], "manual");

    let library = library_json(&fix.iso);
    assert_pdf_coexistence(
        &library,
        &["X"],
        &general_second,
        "manual",
        &cursor_revision,
    );
    let variants_before = library_skill(&library, "pdf-tools")["variants"].clone();

    set_categories(&fix.iso, &["X", "Y"]);
    let library = library_json(&fix.iso);
    let pdf = library_skill(&library, "pdf-tools");
    assert_eq!(
        pdf["variants"], variants_before,
        "分类写入不得改写 variants 的任何字段"
    );
    assert_pdf_coexistence(
        &library,
        &["X", "Y"],
        &general_second,
        "manual",
        &cursor_revision,
    );
    let categories_before = pdf["categories"].clone();

    let manual_back = recommend_revision(&fix.iso, &r0);
    assert_eq!(manual_back["status"], "changed");
    let library = library_json(&fix.iso);
    let pdf = library_skill(&library, "pdf-tools");
    assert_eq!(
        pdf["categories"], categories_before,
        "推荐写入不得改写 categories"
    );

    let general_recommended_before = variant_by_name(pdf, "general")["recommended"].clone();
    let categories_before = pdf["categories"].clone();
    let second_cursor_revision =
        promote_cursor_variant(&fix.iso, &cursor_revision, "cursor-only 第二修订");
    assert_ne!(second_cursor_revision, cursor_revision);
    let library = library_json(&fix.iso);
    let pdf = library_skill(&library, "pdf-tools");
    assert_eq!(
        pdf["categories"], categories_before,
        "草稿入库不得改写 categories"
    );
    assert_eq!(
        variant_by_name(pdf, "general")["recommended"],
        general_recommended_before,
        "草稿入库不得改写 general 的推荐"
    );

    let list_output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&list_output, "library-list --json");
    let listed = library_skill(&list, "pdf-tools");
    assert_eq!(
        listed["categories"].as_array().expect("categories").len(),
        2
    );
    assert_eq!(
        variant_by_name(listed, "cursor-only")["targets"],
        json!(["cursor"])
    );
    assert!(
        variant_by_name(listed, "cursor-only")["recommended"].is_object(),
        "library-list 应同时输出 targets 与 recommended"
    );

    let show = show(&fix.iso, "pdf-tools");
    assert_eq!(show["categories"].as_array().expect("categories").len(), 2);
    assert_eq!(
        variant_by_name(&show, "cursor-only")["targets"],
        json!(["cursor"])
    );
    assert!(
        variant_by_name(&show, "cursor-only")["recommended"].is_object(),
        "library-show 应同时输出 targets 与 recommended"
    );
}

fn build_coexistent_state(iso: &Path, marker: &str) -> (String, String) {
    prepare_xy_categories(iso);
    set_categories(iso, &["X", "Y"]);
    let r0 = general_revision(iso, "pdf-tools");
    let cursor_revision = promote_cursor_variant(iso, &r0, &format!("{marker} cursor"));
    let general_second = add_general_revision(iso, &format!("{marker} general"));
    let manual = recommend_revision(iso, &general_second);
    assert_eq!(manual["status"], "changed");
    let library = library_json(iso);
    assert_pdf_coexistence(
        &library,
        &["X", "Y"],
        &general_second,
        "manual",
        &cursor_revision,
    );
    (general_second, cursor_revision)
}

#[test]
fn rollback_archive_preserves_coexisting_index_and_reconfirm_reproduces_initial_index() {
    let fix = fixture();
    migrate(&fix.iso);
    let library_path = fix.iso.join("data/library/library.json");
    let mut initial_library: Value =
        serde_json::from_slice(&fs::read(&library_path).expect("initial library.json"))
            .expect("initial library.json JSON");
    strip_timestamp_keys(&mut initial_library);

    build_coexistent_state(&fix.iso, "第一次共存");
    let before_rollback_bytes = fs::read(&library_path).expect("回退前 library.json");

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fix.iso));
    let rolled = json_stdout(&output, "migration-rollback --yes");
    assert_eq!(rolled["status"], "rolledBack");
    let replaced = PathBuf::from(rolled["replaced"].as_str().expect("replaced"));
    assert_eq!(
        fs::read(replaced.join("data/library/library.json")).expect("回退存档中的 library.json"),
        before_rollback_bytes,
        "回退存档必须逐字节保留 targets/categories/recommended 共存的 library.json"
    );

    migrate(&fix.iso);
    let mut reconfirmed: Value =
        serde_json::from_slice(&fs::read(&library_path).expect("再确认 library.json"))
            .expect("再确认 library.json JSON");
    strip_timestamp_keys(&mut reconfirmed);
    assert_eq!(
        reconfirmed, initial_library,
        "回退后再确认的新 library.json 应与第一次迁移后的初始 library.json 一致（时间戳归一化）"
    );

    build_coexistent_state(&fix.iso, "再确认后共存");
    let library = library_json(&fix.iso);
    let pdf = library_skill(&library, "pdf-tools");
    assert_eq!(pdf["categories"].as_array().expect("categories").len(), 2);
    assert_eq!(
        variant_by_name(pdf, "cursor-only")["targets"],
        json!(["cursor"])
    );
    assert_eq!(
        variant_by_name(pdf, "general")["recommended"]["mode"],
        "manual"
    );
    assert_eq!(
        variant_by_name(pdf, "cursor-only")["recommended"]["mode"],
        "auto",
        "再确认后分类、targets 与推荐仍应能写入并共存"
    );
}
