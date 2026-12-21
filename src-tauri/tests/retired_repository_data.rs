//! 规划31：旧版的仓库目录、「不需要全覆盖」和豁免已移除。旧数据留在原处、不再使用，
//! 损坏的旧仓库索引也不能让程序打不开。只经真实程序的 CLI 与 stdio MCP 观察。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

fn command(root: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR");
    command
}

fn put(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 用过旧版的电脑：标记、自定义仓库、仓库缓存、旧索引与中枢都在。
fn old_data() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    put(&root.join(".skills-manager-isolation"), "");
    let skills = root.join("home/.cursor/skills");
    fs::create_dir_all(&skills).unwrap();
    let state = json!({
        "agents": [{
            "id": format!("cursor:{}", skills.display()), "name": "Cursor",
            "type": "cursor", "skillsPath": skills.to_string_lossy(),
        }],
        "noFullCoverageTitles": ["pdf-tools"],
        "noFullCoverageMcpTitles": ["demo"],
        "catalogSources": [{
            "id": "team", "name": "团队仓库", "url": "https://example.invalid/team.git",
            "kind": "custom", "icon": "git", "enabled": true,
        }],
    });
    put(&root.join("data/state.json"), &state.to_string());
    for (file, content) in KEPT {
        put(&root.join(file), content);
    }
    // 真实的升级过程：先预览，再确认迁移。
    let preview = json_of(&root, &["migration-preview"]);
    let id = preview["previewId"].as_str().unwrap();
    confirm::write(|| json_of(&root, &["migration-confirm", "--preview-id", id]));
    Sandbox { _temp: temp, root }
}

/// 成功且没有任何报错文字。
fn json_of(root: &Path, args: &[&str]) -> Value {
    let output = command(root)
        .args(args)
        .arg("--json")
        .entry_output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}：{errors}");
    assert_eq!(errors, "", "{args:?} 旧数据不应报错");
    serde_json::from_slice(&output.stdout).unwrap()
}

const KEPT: [(&str, &str); 3] = [
    ("data/catalog-index.sqlite", "这不是数据库\n"),
    ("data/catalog-repositories/team/README.md", "旧仓库缓存\n"),
    (
        "hub/old-skill/SKILL.md",
        "---\nname: old-skill\ndescription: 旧中枢\n---\n正文\n",
    ),
];

fn assert_kept(root: &Path) {
    for (file, content) in KEPT {
        assert_eq!(
            fs::read_to_string(root.join(file)).unwrap(),
            content,
            "{file}"
        );
    }
    let state: Value =
        serde_json::from_str(&fs::read_to_string(root.join("data/state.json")).unwrap()).unwrap();
    assert_eq!(
        state["noFullCoverageTitles"],
        json!(["pdf-tools"]),
        "{state}"
    );
    assert_eq!(state["noFullCoverageMcpTitles"], json!(["demo"]), "{state}");
    assert_eq!(state["catalogSources"][0]["name"], "团队仓库", "{state}");
    assert!(!root.join("data/state.json.corrupt").exists());
}

#[test]
fn old_marks_and_a_broken_repository_index_are_ignored_and_kept() {
    let old = old_data();
    let shown = json_of(&old.root, &["list-agents"]).to_string();
    assert!(shown.contains("Cursor"), "{shown}");
    assert_kept(&old.root);

    // 真的改写 state.json 之后，旧标记仍原样留着。
    let custom = old.root.join("home/team-tool/skills");
    let path = custom.to_string_lossy();
    let add = [
        "add-agent",
        "custom",
        "--name",
        "Team Tool",
        "--path",
        &path,
    ];
    confirm::write(|| json_of(&old.root, &add));
    let state = fs::read_to_string(old.root.join("data/state.json")).unwrap();
    assert!(state.contains("Team Tool"), "应已写入：{state}");
    assert_kept(&old.root);
}

#[test]
fn mcp_starts_with_a_broken_repository_index() {
    let old = old_data();
    let mut child = command(&old.root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "list_agents", "arguments": {}}});
    writeln!(child.stdin.take().unwrap(), "{request}").ok();
    let output = child.wait_with_output().unwrap();
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(
        shown.contains("Cursor"),
        "{shown}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_kept(&old.root);
}
