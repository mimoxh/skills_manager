//! 工单 11/10/16：分发预览标明变体选择与验证门槛为不可执行并写明原因。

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

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_skill(
        &iso.join("hub/pdf-tools"),
        "pdf-tools",
        "1.2.0",
        "通用正文。",
        &[("scripts/run.txt", "run-script-bytes\n")],
    );
    let agents: Vec<Value> = ["cursor", "trae"]
        .iter()
        .map(|target| {
            let directory = match *target {
                "cursor" => ".cursor",
                _ => ".trae",
            };
            let skills = iso.join("home").join(directory).join("skills");
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "cursor" => "Cursor",
                    _ => "Trae",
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
    Fixture { iso, _temp: temp }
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
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
}

fn show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn recommended_revision(show: &Value, variant_name: &str) -> String {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == variant_name)
        .unwrap_or_else(|| panic!("缺少变体 {variant_name}"))["recommended"]["revision"]
        .as_str()
        .expect("推荐修订")
        .to_string()
}

fn verify_library_manual(iso: &Path, revision: &str, target: &str, result: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                revision,
                "--target",
                target,
                "--manual",
                result,
                "--json",
            ],
            iso,
        )
    });
    let outcome = json_stdout(&output, "library-verify manual");
    assert_eq!(outcome["status"], json!(result));
}

fn item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少项 {id}：{preview}"))
}

fn distribute_args(target: &str, choice: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "library-distribute".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        target.to_string(),
    ];
    if let Some(choice) = choice {
        args.push("--variant".to_string());
        args.push(format!("{target}={choice}"));
    }
    args.push("--json".to_string());
    args
}

fn confirm_args(mut args: Vec<String>, preview_id: &str) -> Vec<String> {
    let json_position = args.len() - 1;
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    args
}

fn distribute_preview(iso: &Path, target: &str, choice: Option<&str>, label: &str) -> Value {
    let output = run_owned(&distribute_args(target, choice), iso);
    json_stdout(&output, label)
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
    outcome["imported"][0]["revision"]
        .as_str()
        .expect("alt 修订")
        .to_string()
}

fn create_edited_draft(iso: &Path, revision: &str, marker: &str, version: &str) -> String {
    let output = run(&["draft-create", "--from", revision, "--json"], iso);
    let created = json_stdout(&output, "draft-create");
    let id = created["id"].as_str().expect("draft id").to_string();
    let path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = path.join("SKILL.md");
    let text = fs::read_to_string(&skill_md)
        .unwrap()
        .replace("version: \"1.2.0\"", &format!("version: \"{version}\""));
    fs::write(&skill_md, format!("{text}\n{marker}\n")).unwrap();
    id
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
    assert_eq!(
        json_stdout(&output, "draft-verify manual")["status"],
        "passed"
    );
}

fn promote_draft(iso: &Path, draft_id: &str, variant: &str, target: Option<&str>) -> String {
    let mut args = vec![
        "draft-promote".to_string(),
        draft_id.to_string(),
        "--variant".to_string(),
        variant.to_string(),
    ];
    if let Some(target) = target {
        args.push("--target".to_string());
        args.push(target.to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    let outcome = json_stdout(&output, "draft-promote");
    assert_eq!(outcome["status"], "added", "draft-promote：{outcome}");
    outcome["revision"]
        .as_str()
        .expect("promote 修订")
        .to_string()
}

#[test]
fn preview_marks_variant_and_verification_gates_with_reasons() {
    let fix = fixture();
    migrate(&fix.iso);
    let initial = show(&fix.iso, "pdf-tools");
    let rev1 = recommended_revision(&initial, "general");
    verify_library_manual(&fix.iso, &rev1, "cursor", "passed");

    import_alt_variant(&fix.iso);
    let preview = distribute_preview(&fix.iso, "cursor", None, "needsChoice 预览");
    let entry = item(&preview, "pdf-tools@cursor");
    assert_eq!(
        entry["status"], "needsChoice",
        "两个通用变体应需选择：{entry}"
    );
    assert_eq!(entry["selectable"], false, "needsChoice 不可执行：{entry}");
    assert_eq!(
        entry["candidates"],
        json!(["alt", "general"]),
        "候选应列两个通用变体：{entry}"
    );
    assert!(
        entry["reason"]
            .as_str()
            .expect("needsChoice reason")
            .contains("多个通用变体"),
        "reason 应说明多个通用变体：{entry}"
    );

    let preview = distribute_preview(&fix.iso, "cursor", Some("general"), "chosen 预览");
    let entry = item(&preview, "pdf-tools@cursor");
    assert_eq!(
        entry["status"], "ready",
        "显式选择已验证 general 应 ready：{entry}"
    );
    assert_eq!(entry["selectable"], true, "ready 可选择：{entry}");
    assert_eq!(entry["selection"], "chosen", "显式选择应为 chosen：{entry}");

    let draft = create_edited_draft(&fix.iso, &rev1, "TRAEPRO", "1.2.0");
    verify_draft_manual(&fix.iso, &draft, "trae");
    let traepre_rev = promote_draft(&fix.iso, &draft, "trae-pro", Some("trae"));
    assert_ne!(traepre_rev, rev1);
    let preview = distribute_preview(&fix.iso, "cursor", Some("trae-pro"), "trial 预览");
    let entry = item(&preview, "pdf-tools@cursor");
    assert_eq!(entry["status"], "blocked", "试用未验证应阻断：{entry}");
    assert_eq!(entry["selectable"], false, "阻断不可执行：{entry}");
    assert_eq!(
        entry["selection"], "trial",
        "跨目标专用变体应为 trial：{entry}"
    );
    assert!(
        entry["reason"]
            .as_str()
            .expect("trial reason")
            .contains("试用前必须先"),
        "reason 应说明试用前必须先验证：{entry}"
    );

    let args = distribute_args("cursor", Some("general"));
    let preview_output = run_owned(&args.clone(), &fix.iso);
    let preview = json_stdout(&preview_output, "安装 v1 预览");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirm = json_stdout(
        &confirm::write(|| run_owned(&confirm_args(args, &preview_id), &fix.iso)),
        "安装 v1 确认",
    );
    assert_eq!(
        item(&confirm, "pdf-tools@cursor")["result"],
        "succeeded",
        "v1 应安装到 cursor：{confirm}"
    );

    let draft = create_edited_draft(&fix.iso, &rev1, "R2", "1.3.0");
    verify_draft_manual(&fix.iso, &draft, "trae");
    let rev2 = promote_draft(&fix.iso, &draft, "general", None);
    assert_ne!(rev2, rev1);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--variant",
                "general",
                "--revision",
                &rev2,
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-recommend rev2");
    let preview = distribute_preview(&fix.iso, "cursor", None, "update gate 预览");
    let entry = item(&preview, "pdf-tools@cursor");
    assert_eq!(entry["action"], "update", "follow 应为更新项：{entry}");
    assert_eq!(entry["status"], "blocked", "未验证的更新应阻断：{entry}");
    assert_eq!(entry["selectable"], false, "阻断不可执行：{entry}");
    assert!(
        entry["reason"]
            .as_str()
            .expect("update gate reason")
            .contains("未通过"),
        "reason 应说明未通过验证：{entry}"
    );

    verify_library_manual(&fix.iso, &rev2, "trae", "failed");
    let preview = distribute_preview(&fix.iso, "trae", Some("general"), "failed gate 预览");
    let entry = item(&preview, "pdf-tools@trae");
    assert_eq!(entry["status"], "blocked", "验证失败应阻断：{entry}");
    assert_eq!(entry["selectable"], false, "阻断不可执行：{entry}");
    assert!(
        entry["reason"]
            .as_str()
            .expect("failed gate reason")
            .contains("未通过"),
        "reason 应说明未通过验证：{entry}"
    );
}
