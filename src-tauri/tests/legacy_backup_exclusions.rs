//! 工单 #5（P1）：旧版备份、扫描与 legacyFingerprint 排除新版本机文件。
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

/// 新版自己产生的本机文件：可重建索引、Harness 验收记录、MCP 本机路径。
const NEW_VERSION_LOCAL_FILES: [&str; 5] = [
    "catalog-index.sqlite",
    "catalog-index.sqlite-wal",
    "catalog-index.sqlite-shm",
    "harness-verifications.json",
    "library-mcp-local.json",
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

fn write_new_version_local_files(root: &Path) {
    for name in NEW_VERSION_LOCAL_FILES {
        fs::write(root.join("data").join(name), format!("bytes of {name}\n")).unwrap();
    }
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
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

fn assert_backup_excludes_new_version_files(preview: &Value) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    for name in NEW_VERSION_LOCAL_FILES {
        assert!(
            !backup.join("data").join(name).exists(),
            "备份不得包含 {name}"
        );
    }
    let manifest_text = fs::read_to_string(&backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    let files = manifest["files"].as_array().unwrap();
    for name in NEW_VERSION_LOCAL_FILES {
        assert!(
            !files
                .iter()
                .any(|f| f["path"].as_str().unwrap() == format!("data/{name}")),
            "manifest 文件清单不得包含 data/{name}"
        );
        assert!(
            manifest["excluded"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e.as_str() == Some(name)),
            "manifest excluded 应列出 {name}"
        );
    }
}

#[test]
fn backup_reused_when_only_new_version_local_files_appear() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    let first = preview_json(root);
    let preview_id = first["previewId"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], json!(false));

    write_new_version_local_files(root);

    let second = preview_json(root);
    assert_eq!(
        second["previewId"].as_str().unwrap(),
        preview_id,
        "新版本机文件不得改变 legacyFingerprint"
    );
    assert_eq!(
        second["backup"]["reused"],
        json!(true),
        "指纹未变应沿用首次备份"
    );
    assert_backup_excludes_new_version_files(&second);
}

#[test]
fn backup_created_after_new_version_files_exist_still_excludes_them() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    write_new_version_local_files(root);
    let preview = preview_json(root);
    assert_eq!(preview["backup"]["reused"], json!(false));
    assert_backup_excludes_new_version_files(&preview);
}

fn write_verification_run_tree(root: &Path) {
    let leftover =
        root.join("data/verification/runs/0123456789ab-codex-deadbeef/home/.codex/skills/leftover");
    fs::create_dir_all(&leftover).unwrap();
    fs::write(
        leftover.join("SKILL.md"),
        "---\nname: leftover\ndescription: interrupted run\n---\n",
    )
    .unwrap();
}

fn assert_backup_excludes_verification_runs(preview: &Value) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    assert!(
        !backup.join("data/verification").exists(),
        "备份不得包含 data/verification"
    );
    let manifest_text = fs::read_to_string(&backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    let files = manifest["files"].as_array().unwrap();
    assert!(
        !files.iter().any(|f| f["path"]
            .as_str()
            .unwrap()
            .starts_with("data/verification/")),
        "manifest 文件清单不得包含 data/verification/ 下的路径"
    );
    let links = manifest["links"].as_array().unwrap();
    assert!(
        !links.iter().any(|l| l["path"]
            .as_str()
            .unwrap()
            .starts_with("data/verification/")),
        "manifest 链接清单不得包含 data/verification/ 下的路径"
    );
    assert!(
        manifest["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str() == Some("verification")),
        "manifest excluded 应列出 verification"
    );
}

#[test]
fn backup_reused_when_only_verification_run_directory_appears() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    let first = preview_json(root);
    let preview_id = first["previewId"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], json!(false));

    write_verification_run_tree(root);

    let second = preview_json(root);
    assert_eq!(
        second["previewId"].as_str().unwrap(),
        preview_id,
        "变体验证运行目录不得改变 legacyFingerprint"
    );
    assert_eq!(
        second["backup"]["reused"],
        json!(true),
        "指纹未变应沿用首次备份"
    );
    assert_backup_excludes_verification_runs(&second);
}

#[test]
fn backup_created_after_verification_run_directory_exists_still_excludes_it() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    write_verification_run_tree(root);
    let preview = preview_json(root);
    assert_eq!(preview["backup"]["reused"], json!(false));
    assert_backup_excludes_verification_runs(&preview);
}

fn write_drafts_tree(root: &Path) {
    let content = root.join("data/drafts/0123456789ab/content");
    fs::create_dir_all(&content).unwrap();
    fs::write(
        root.join("data/drafts/0123456789ab/draft.json"),
        "{\"formatVersion\":1}\n",
    )
    .unwrap();
    fs::write(
        content.join("SKILL.md"),
        "---\nname: draft-only\ndescription: draft\n---\n",
    )
    .unwrap();
}

fn assert_backup_excludes_drafts(preview: &Value) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    assert!(
        !backup.join("data/drafts").exists(),
        "备份不得包含 data/drafts"
    );
    let manifest_text = fs::read_to_string(&backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    let files = manifest["files"].as_array().unwrap();
    assert!(
        !files
            .iter()
            .any(|f| f["path"].as_str().unwrap().starts_with("data/drafts/")),
        "manifest 文件清单不得包含 data/drafts/ 下的路径"
    );
    let links = manifest["links"].as_array().unwrap();
    assert!(
        !links
            .iter()
            .any(|l| l["path"].as_str().unwrap().starts_with("data/drafts/")),
        "manifest 链接清单不得包含 data/drafts/ 下的路径"
    );
    assert!(
        manifest["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str() == Some("drafts")),
        "manifest excluded 应列出 drafts"
    );
}

#[test]
fn backup_reused_when_only_drafts_directory_appears() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    let first = preview_json(root);
    let preview_id = first["previewId"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], json!(false));

    write_drafts_tree(root);

    let second = preview_json(root);
    assert_eq!(
        second["previewId"].as_str().unwrap(),
        preview_id,
        "草稿目录不得改变 legacyFingerprint"
    );
    assert_eq!(
        second["backup"]["reused"],
        json!(true),
        "指纹未变应沿用首次备份"
    );
    assert_backup_excludes_drafts(&second);
}

#[test]
fn backup_created_after_drafts_directory_exists_still_excludes_it() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;

    write_drafts_tree(root);
    let preview = preview_json(root);
    assert_eq!(preview["backup"]["reused"], json!(false));
    assert_backup_excludes_drafts(&preview);
}
