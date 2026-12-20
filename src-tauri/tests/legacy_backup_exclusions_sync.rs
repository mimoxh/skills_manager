//! 工单 #15/#26/#28（P1）：旧版备份、扫描与 legacyFingerprint 排除接管登记和新版同步本机文件。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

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

const SYNC_AND_TAKEOVER_LOCAL_FILES: [&str; 4] = [
    "harness-takeovers.json",
    "library-sync.json",
    "library-sync.lock",
    "library-sync-queue.json",
];

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

fn legacy_sandbox() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(MARKER), "").unwrap();

    let pdf = root.join("hub/pdf-tools");
    fs::create_dir_all(&pdf).unwrap();
    fs::write(pdf.join("SKILL.md"), PDF_SKILL_MD).unwrap();

    let codex_skills = root.join("home/.codex/skills");
    fs::create_dir_all(&codex_skills).unwrap();
    let agent_id = format!("custom:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": agent_id,
            "name": "Codex Custom",
            "type": "custom",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": {},
        "agentTags": {},
    });
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(
        root.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    Sandbox { _temp: temp, root }
}

fn write_sync_and_takeover_local_files(root: &Path) {
    for name in SYNC_AND_TAKEOVER_LOCAL_FILES {
        fs::write(
            root.join("data").join(name),
            format!("int06 unique marker for {name}\n"),
        )
        .unwrap();
    }
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .output()
        .expect("启动程序失败")
}

fn preview_json(root: &Path) -> Value {
    let output = run(root, &["migration-preview", "--json"]);
    assert!(
        output.status.success(),
        "migration-preview 失败：\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim()).unwrap()
}

fn backup_file_list(preview: &Value) -> Vec<String> {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    let manifest_text = fs::read_to_string(backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    manifest["files"]
        .as_array()
        .expect("manifest files 应为数组")
        .iter()
        .map(|file| file["path"].as_str().expect("file path").to_string())
        .collect()
}

fn assert_backup_omits_sync_and_takeover_files(preview: &Value) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    let files = backup_file_list(preview);
    for name in SYNC_AND_TAKEOVER_LOCAL_FILES {
        assert!(
            !backup.join("data").join(name).exists(),
            "备份不得包含 {name}"
        );
        assert!(
            !files.iter().any(|path| path == &format!("data/{name}")),
            "manifest 文件清单不得包含 data/{name}：{files:?}"
        );
    }
}

fn assert_excluded_lists_sync_and_takeover_files(preview: &Value) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    let manifest_text = fs::read_to_string(backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    let excluded = manifest["excluded"]
        .as_array()
        .expect("manifest excluded 应为数组");
    for name in SYNC_AND_TAKEOVER_LOCAL_FILES {
        assert!(
            excluded.iter().any(|entry| entry.as_str() == Some(name)),
            "manifest excluded 应列出 {name}"
        );
    }
}

#[test]
fn backup_reused_when_only_sync_and_takeover_local_files_appear() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    let first = preview_json(root);
    let preview_id = first["previewId"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], json!(false));

    write_sync_and_takeover_local_files(root);

    let second = preview_json(root);
    assert_eq!(
        second["previewId"].as_str().unwrap(),
        preview_id,
        "接管登记与新版同步本机文件不得改变 legacyFingerprint"
    );
    assert_eq!(
        second["backup"]["reused"],
        json!(true),
        "指纹未变应沿用首次备份"
    );
    assert_backup_omits_sync_and_takeover_files(&second);
}

#[test]
fn backup_created_after_sync_and_takeover_local_files_exist_still_excludes_them() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    write_sync_and_takeover_local_files(root);
    let preview = preview_json(root);
    assert_eq!(preview["backup"]["reused"], json!(false));
    assert_backup_omits_sync_and_takeover_files(&preview);
    assert_excluded_lists_sync_and_takeover_files(&preview);
}
