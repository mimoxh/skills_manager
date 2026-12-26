//! 集成 10 S1：旧版备份与新版同步都排除本机修改状态和 MCP 分发安装记录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSMINT10S1";
const SECRET_KEY: &str = "fake-secret-sm-int10-s1-do-not-use";
const LOCAL_EDIT_MARKER: &str = "sm-int10-s1-local-edit-marker";
const LOCAL_BACKUP_MARKER: &str = "sm-int10-s1-local-backup-marker";
const MCP_RECORD_MARKER: &str = "sm-int10-s1-mcp-record-marker";

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

fn isolation_scaffold(root: &Path) {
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
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    if cfg!(windows) {
        fs::create_dir_all(root.join("home/AppData/Roaming")).unwrap();
        fs::create_dir_all(root.join("home/AppData/Local")).unwrap();
    }
}

fn legacy_sandbox() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(MARKER), "").unwrap();
    isolation_scaffold(&root);

    let skill = root.join("hub/pdf-tools");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n",
    )
    .unwrap();

    let skills = root.join("home/.codex/skills");
    fs::create_dir_all(&skills).unwrap();
    let state = json!({"agents": [{
        "id": format!("custom:{}", skills.display()),
        "name": "Codex Custom",
        "type": "custom",
        "skillsPath": skills.to_string_lossy(),
    }]});
    fs::write(
        root.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    Sandbox { _temp: temp, root }
}

fn run(root: &Path, args: &[&str]) -> Output {
    run_with_env(root, args, &[])
}

fn run_with_env(root: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SMINT10S1_AK")
        .env_remove("SMINT10S1_SK");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 应成功：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).unwrap()
}

fn preview_json(root: &Path) -> Value {
    json_stdout(
        &run(root, &["migration-preview", "--json"]),
        "migration-preview",
    )
}

fn write_local_only_files(root: &Path) {
    let state = json!({
        "formatVersion": 1,
        "kept": [],
        "saved": [],
        "imports": [],
        "backups": [],
        "marker": LOCAL_EDIT_MARKER,
    });
    let state_path = root.join("data/local-edits/state.json");
    fs::create_dir_all(state_path.parent().unwrap()).unwrap();
    fs::write(state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();

    let backup_dir = root.join("data/local-edits/backups/0123456789ab");
    fs::create_dir_all(&backup_dir).unwrap();
    fs::write(
        backup_dir.join("SKILL.md"),
        format!("---\nname: local-backup\ndescription: backup\n---\n\n{LOCAL_BACKUP_MARKER}\n"),
    )
    .unwrap();

    let records = json!({
        "formatVersion": 1,
        "installs": [{
            "server": "marker-server",
            "target": "codex",
            "agentId": "codex:test",
            "configPath": MCP_RECORD_MARKER,
            "format": "codex",
            "secretFields": [],
            "sourceFingerprint": "sha256:00",
            "entryFingerprint": "sha256:00",
            "writtenAt": "2026-01-01T00:00:00.000Z"
        }]
    });
    fs::write(
        root.join("data/library-mcp-installs.json"),
        serde_json::to_vec_pretty(&records).unwrap(),
    )
    .unwrap();

    let config_backups = root.join("data/mcp-config-backups");
    fs::create_dir_all(&config_backups).unwrap();
    fs::write(config_backups.join("20260101T000000000Z-00000000.bak"), "{}\n").unwrap();
}

fn manifest(preview: &Value) -> Value {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    serde_json::from_str(&fs::read_to_string(backup.join("manifest.json")).unwrap()).unwrap()
}

fn assert_backup_omits_local_only_files(preview: &Value) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    assert!(!backup.join("data/local-edits").exists());
    assert!(!backup.join("data/library-mcp-installs.json").exists());
    assert!(!backup.join("data/mcp-config-backups").exists());
    let manifest = manifest(preview);
    let files = manifest["files"].as_array().expect("manifest files");
    for forbidden in [
        "data/local-edits/state.json",
        "data/local-edits/backups/0123456789ab/SKILL.md",
        "data/library-mcp-installs.json",
        "data/mcp-config-backups/20260101T000000000Z-00000000.bak",
    ] {
        assert!(
            !files.iter().any(|file| file["path"] == forbidden),
            "manifest 不得包含 {forbidden}：{files:?}"
        );
    }
    let excluded = manifest["excluded"].as_array().expect("manifest excluded");
    for expected in [
        "local-edits",
        "library-mcp-installs.json",
        "mcp-config-backups",
    ] {
        assert!(
            excluded.iter().any(|entry| entry == expected),
            "excluded 应列出 {expected}：{excluded:?}"
        );
    }
    let manifest_text = manifest.to_string();
    for marker in [LOCAL_EDIT_MARKER, LOCAL_BACKUP_MARKER, MCP_RECORD_MARKER] {
        assert!(
            !manifest_text.contains(marker),
            "manifest 不得含标记 {marker}"
        );
    }
}

#[test]
fn backup_reused_when_local_edits_and_mcp_install_records_appear() {
    let sandbox = legacy_sandbox();
    let root = &sandbox.root;
    let first = preview_json(root);
    let preview_id = first["previewId"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], json!(false));

    write_local_only_files(root);
    let second = preview_json(root);
    assert_eq!(second["previewId"], json!(preview_id));
    assert_eq!(second["backup"]["reused"], json!(true));
    assert_backup_omits_local_only_files(&second);
}

#[test]
fn first_backup_omits_local_edits_and_mcp_install_records() {
    let sandbox = legacy_sandbox();
    write_local_only_files(&sandbox.root);
    let preview = preview_json(&sandbox.root);
    assert_eq!(preview["backup"]["reused"], json!(false));
    assert_backup_omits_local_only_files(&preview);
}

fn migrate(root: &Path) {
    let preview = preview_json(root);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            root,
            &["migration-confirm", "--preview-id", &preview_id, "--json"],
        )
    });
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
}

fn initialize_library(root: &Path) {
    json_stdout(&run(root, &["library-list", "--json"]), "library-list");
}

fn configure_sync_real(root: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
            root,
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                "nas-skills",
                "--access-key-id-env",
                "SMINT10S1_AK",
                "--secret-access-key-env",
                "SMINT10S1_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            &[("SMINT10S1_AK", ACCESS_KEY), ("SMINT10S1_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn sync(root: &Path, label: &str) {
    let report = json_stdout(&run(root, &["library-sync", "--json"]), label);
    assert_eq!(report["status"], "ok", "{label}: {report}");
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn bucket_corpus(prefix: &Path) -> Vec<u8> {
    let mut corpus = Vec::new();
    for path in files_under(prefix) {
        let bytes = fs::read(&path).unwrap();
        if path.extension().is_some_and(|extension| extension == "zip") {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            for index in 0..archive.len() {
                use std::io::Read as _;
                let mut file = archive.by_index(index).unwrap();
                let mut content = Vec::new();
                file.read_to_end(&mut content).unwrap();
                corpus.extend_from_slice(&content);
                corpus.push(0);
            }
        } else {
            corpus.extend_from_slice(&bytes);
            corpus.push(0);
        }
    }
    corpus
}

#[test]
fn sync_neither_uploads_nor_replicates_local_edits_and_mcp_install_records() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let sandbox = legacy_sandbox();
    let iso_a = sandbox.root.clone();
    migrate(&iso_a);
    configure_sync_real(&iso_a, &s3.endpoint);

    let iso_b = temp.path().join("iso-b");
    fs::create_dir_all(&iso_b).unwrap();
    fs::write(iso_b.join(MARKER), "").unwrap();
    isolation_scaffold(&iso_b);
    initialize_library(&iso_b);
    configure_sync_real(&iso_b, &s3.endpoint);

    write_local_only_files(&iso_a);
    sync(&iso_a, "A library-sync");
    sync(&iso_b, "B library-sync");

    let prefix = s3.bucket_dir("nas-skills").join("skills-manager-v2");
    let object_paths = files_under(&prefix)
        .into_iter()
        .map(|path| {
            path.strip_prefix(&prefix)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<Vec<_>>();
    assert!(
        object_paths
            .iter()
            .all(|path| !path.contains("local-edits") && !path.contains("library-mcp-installs")),
        "同步对象路径不得包含本机文件：{object_paths:?}"
    );
    let corpus = bucket_corpus(&prefix);
    for marker in [LOCAL_EDIT_MARKER, LOCAL_BACKUP_MARKER, MCP_RECORD_MARKER] {
        assert!(
            !corpus
                .windows(marker.len())
                .any(|window| window == marker.as_bytes()),
            "同步明文不得包含 {marker}"
        );
    }
    assert!(
        !iso_b.join("data/local-edits").exists(),
        "B 不得复制 local-edits"
    );
    assert!(
        !iso_b.join("data/library-mcp-installs.json").exists(),
        "B 不得复制 MCP 安装记录"
    );
}
