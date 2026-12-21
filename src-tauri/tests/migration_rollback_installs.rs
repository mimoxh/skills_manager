//! P8 第 3 项：回退前列出新版装到 Harness 的技能与 MCP 写入并提醒先卸载；回退本身不改动 Harness。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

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
const CODEX_CONFIG: &str = "# 用户手写\nmodel = \"o3\"\n";

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .entry_output()
        .expect("启动程序失败")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn run_json(args: &[&str], iso: &Path) -> Value {
    let output = run(args, iso);
    assert!(
        output.status.success(),
        "{args:?} 应成功：{}",
        text(&output.stderr)
    );
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?}：{error}\n{}", text(&output.stdout)))
}

/// 先预览，再用同一组参数加预览编号确认。
fn confirmed(args: &[&str], iso: &Path) -> Value {
    let preview = run_json(args, iso);
    let id = preview["previewId"].as_str().expect("previewId");
    let mut all = args.to_vec();
    all.extend(["--preview-id", id]);
    confirm::write(|| run_json(&all, iso))
}

/// 目录下全部内容（跟随链接读取），用来证明 Harness 逐字节不变。
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    out
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

/// 旧版数据迁移完成，Harness 上还没有新版安装。
fn migrated() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    let skill = iso.join("hub/pdf-tools");
    for dir in ["data", "home/.cursor/skills", "home/.codex"] {
        fs::create_dir_all(iso.join(dir)).unwrap();
    }
    fs::create_dir_all(&skill).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    fs::write(iso.join("home/.codex/config.toml"), CODEX_CONFIG).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: 合成\nversion: \"1.2.0\"\n---\n\n正文。\n",
    )
    .unwrap();
    let skills: PathBuf = iso.join("home/.cursor/skills").components().collect();
    fs::write(
        iso.join("data/state.json"),
        json!({"agents": [{
            "id": format!("cursor:{}", skills.display()),
            "name": "Cursor",
            "type": "cursor",
            "skillsPath": skills.to_string_lossy(),
        }]})
        .to_string(),
    )
    .unwrap();
    let preview = run_json(&["migration-preview", "--json"], &iso);
    let id = preview["previewId"].as_str().unwrap();
    confirm::write(|| run_json(&["migration-confirm", "--preview-id", id, "--json"], &iso));
    Fixture { _temp: temp, iso }
}

/// 迁移后用新版入口装一个技能、写一个 MCP 服务。
fn migrated_with_installs() -> Fixture {
    let fix = migrated();
    let detail = run_json(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let revision = detail["variants"][0]["recommended"]["revision"]
        .as_str()
        .expect("推荐修订");
    confirm::write(|| {
        run_json(
            &[
                "library-verify",
                revision,
                "--target",
                "cursor",
                "--manual",
                "passed",
                "--json",
            ],
            &fix.iso,
        )
    });
    let installed = confirmed(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    let config = json!({"name": "notes", "transport": "stdio", "command": "notes-mcp"});
    confirm::write(|| {
        run_json(
            &["add-library-mcp", "--config", &config.to_string(), "--json"],
            &fix.iso,
        )
    });
    confirmed(
        &[
            "library-mcp-distribute",
            "--target",
            "notes=codex",
            "--json",
        ],
        &fix.iso,
    );
    assert!(
        fix.iso
            .join("home/.cursor/skills/pdf-tools/SKILL.md")
            .is_file(),
        "{installed}"
    );
    assert!(fs::read_to_string(fix.iso.join("home/.codex/config.toml"))
        .unwrap()
        .contains("notes-mcp"));
    fix
}

fn assert_lists_left_behind(value: &Value) {
    let installs = value["harnessInstalls"]
        .as_array()
        .expect("harnessInstalls");
    assert_eq!(installs.len(), 1, "{value}");
    assert_eq!(installs[0]["skill"], "pdf-tools");
    assert_eq!(installs[0]["target"], "cursor");
    assert_eq!(installs[0]["targetName"], "Cursor");
    assert!(installs[0]["path"].as_str().unwrap().contains("pdf-tools"));
    assert_eq!(
        installs[0]["next"],
        "library-distribute pdf-tools --remove cursor"
    );
    let writes = value["mcpWrites"].as_array().expect("mcpWrites");
    assert_eq!(writes.len(), 1, "{value}");
    assert_eq!(writes[0]["server"], "notes");
    assert_eq!(writes[0]["target"], "codex");
    assert!(writes[0]["configPath"]
        .as_str()
        .unwrap()
        .ends_with("config.toml"));
    assert_eq!(
        writes[0]["next"],
        "library-mcp-distribute --remove notes=codex"
    );
}

#[test]
fn rollback_plan_lists_installs_and_mcp_writes_and_rollback_leaves_harness_alone() {
    let fix = migrated_with_installs();
    let home = snapshot(&fix.iso.join("home"));

    let planned = run_json(&["migration-rollback", "--json"], &fix.iso);
    assert_eq!(planned["status"], "planned");
    assert_lists_left_behind(&planned);

    let human = run(&["migration-rollback"], &fix.iso);
    let human = text(&human.stdout);
    for expected in [
        "先卸载",
        "pdf-tools",
        "library-distribute pdf-tools --remove cursor",
        "notes",
        "library-mcp-distribute --remove notes=codex",
        "不会改动 Harness",
        "--yes",
    ] {
        assert!(human.contains(expected), "计划应包含 {expected}：{human}");
    }
    assert_eq!(snapshot(&fix.iso.join("home")), home, "计划必须只读");

    // 提醒不是门槛：用户仍可直接回退，但结果要再次列出留下的内容。
    let rolled = confirm::write(|| run_json(&["migration-rollback", "--yes", "--json"], &fix.iso));
    assert_eq!(rolled["status"], "rolledBack");
    assert_lists_left_behind(&rolled);
    let config = fs::read_to_string(fix.iso.join("home/.codex/config.toml")).unwrap();
    assert_eq!(
        config.as_bytes(),
        home[&fix.iso.join("home/.codex/config.toml")]
    );
    assert!(
        fs::symlink_metadata(fix.iso.join("home/.cursor/skills/pdf-tools")).is_ok(),
        "回退不得移除 Harness 里的安装"
    );
}

#[test]
fn suggested_commands_uninstall_everything_and_clear_the_reminder() {
    let fix = migrated_with_installs();
    let planned = run_json(&["migration-rollback", "--json"], &fix.iso);
    for list in ["harnessInstalls", "mcpWrites"] {
        let next = planned[list][0]["next"].as_str().unwrap().to_string();
        let mut args: Vec<&str> = next.split(' ').collect();
        args.push("--json");
        let preview = run_json(&args, &fix.iso);
        // 移除项默认不勾选，要明确选中才执行。
        let item = preview["items"][0]["id"].as_str().unwrap();
        let id = preview["previewId"].as_str().unwrap();
        args.extend(["--preview-id", id, "--select", item]);
        confirm::write(|| run_json(&args, &fix.iso));
    }
    assert!(!fix.iso.join("home/.cursor/skills/pdf-tools").exists());
    assert_eq!(
        fs::read_to_string(fix.iso.join("home/.codex/config.toml")).unwrap(),
        CODEX_CONFIG
    );

    let planned = run_json(&["migration-rollback", "--json"], &fix.iso);
    assert_eq!(planned["harnessInstalls"], json!([]));
    assert_eq!(planned["mcpWrites"], json!([]));
    let human = text(&run(&["migration-rollback"], &fix.iso).stdout);
    assert!(!human.contains("先卸载"), "没有安装时不应提醒：{human}");
    let rolled = confirm::write(|| run_json(&["migration-rollback", "--yes", "--json"], &fix.iso));
    assert_eq!(rolled["status"], "rolledBack");
}

#[test]
fn unreadable_records_are_reported_instead_of_claiming_nothing_is_installed() {
    let fix = migrated_with_installs();
    fs::write(fix.iso.join("data/library-installs.json"), "{损坏").unwrap();
    fs::write(fix.iso.join("data/library-mcp-installs.json"), "{损坏").unwrap();

    let planned = run_json(&["migration-rollback", "--json"], &fix.iso);
    let unreadable = planned["unreadableRecords"]
        .as_array()
        .expect("unreadableRecords");
    assert_eq!(unreadable.len(), 2, "{planned}");
    let human = text(&run(&["migration-rollback"], &fix.iso).stdout);
    assert!(
        human.contains("library-installs.json")
            && human.contains("library-mcp-installs.json")
            && human.contains("自行检查"),
        "{human}"
    );
    let rolled = confirm::write(|| run_json(&["migration-rollback", "--yes", "--json"], &fix.iso));
    assert_eq!(rolled["status"], "rolledBack", "记录损坏不应挡住回退");
}
