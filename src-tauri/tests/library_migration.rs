//! 工单 06：migration-confirm 按预览初始化新版资源库，重复启动绝不重复迁移。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

use native_path::native;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
const PDF_RUN_TXT: &str = "run-script-bytes\n";
const NOTE_SKILL_MD: &str = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 预先创建隔离入场每次启动都会创建的空目录，使快照只反映被测行为本身。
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

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Symlink(String),
}

/// 不跟随符号链接的完整快照：文件 → 字节，符号链接 → 链接目标，目录 → 标记。
fn full_snapshot(root: &Path, exclude: &[&str]) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, exclude: &[&str], out: &mut BTreeMap<String, SnapEntry>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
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
                .any(|ex| rel == *ex || rel.starts_with(&format!("{ex}/")))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if meta.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, exclude, out);
            } else if meta.is_file() {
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

fn write_hub_skill(iso: &Path, dir_name: &str, skill_md: &str, extra: &[(&str, &str)]) {
    let dir = iso.join("hub").join(dir_name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), skill_md).unwrap();
    for (rel, content) in extra {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .entry_output()
        .expect("启动程序失败")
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

/// 按 DESIGN.md 规格直接计算预期修订指纹（不调用产品代码）。
fn spec_fingerprint(entries: &[(&str, &[u8])]) -> String {
    let mut sorted: Vec<(&str, &[u8])> = entries.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut hasher = Sha256::new();
    for (rel, content) in sorted {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(content);
        hasher.update(b"\0");
    }
    format!("sha256:{:x}", hasher.finalize())
}

/// 收集目录下普通文件的 `/` 相对路径与字节；夹具不含符号链接。
fn files_under(root: &Path) -> Vec<(String, Vec<u8>)> {
    full_snapshot(root, &[])
        .into_iter()
        .filter_map(|(rel, entry)| match entry {
            SnapEntry::File(bytes) => Some((rel, bytes)),
            _ => None,
        })
        .collect()
}

struct C1Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn c1_fixture() -> C1Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    write_hub_skill(
        &iso,
        "pdf-tools",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    write_hub_skill(
        &iso,
        "pdf-tools-copy",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);

    let harness = native(iso.join("home/.codex"));
    let harness_skill = native(harness.join("skills/pdf-tools"));
    fs::create_dir_all(harness_skill.join("scripts")).unwrap();
    fs::write(harness_skill.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    fs::write(harness_skill.join("scripts/run.txt"), PDF_RUN_TXT).unwrap();
    fs::write(
        harness.join("config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();

    let codex_skills = harness.join("skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": codex_id,
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": { "pdf-tools": ["文档"] },
        "agentTags": { codex_id.clone(): ["工作"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    C1Fixture { iso, _temp: temp }
}

#[test]
fn confirm_creates_library_matching_preview_and_never_migrates_twice() {
    let fix = c1_fixture();

    // 1. 预览编号绑定到备份目录名与 manifest 中的旧版数据指纹。
    let preview_output = run(&["migration-preview", "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let backup_path = PathBuf::from(preview["backup"]["path"].as_str().expect("backup.path"));
    let backup_name = backup_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(backup_path.join("manifest.json")).expect("manifest.json"),
    )
    .unwrap();
    let fingerprint = manifest["legacyFingerprint"].as_str().unwrap();
    let hex = fingerprint.strip_prefix("sha256:").expect("sha256 前缀");
    assert_eq!(hex.len(), 64);
    let preview_id = preview["previewId"].as_str().expect("previewId");
    assert_eq!(preview_id, format!("{backup_name}:{hex}"));

    // 2. 确认迁移：成功并只初始化资源库，不写 Harness。
    let home_before = full_snapshot(&fix.iso.join("home"), &[]);
    let confirm_output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            &fix.iso,
        )
    });
    let confirm = json_stdout(&confirm_output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
    let library_path = native(fix.iso.join("data/library"));
    assert_eq!(
        confirm["library"],
        json!(library_path.to_string_lossy().to_string())
    );
    assert_eq!(confirm["skills"], 2);
    assert_eq!(confirm["revisions"], 2);

    // 3. library.json 的结构、顺序与迁移记录。
    let library: Value = serde_json::from_str(
        &fs::read_to_string(library_path.join("library.json")).expect("library.json"),
    )
    .unwrap();
    assert_eq!(library["formatVersion"], 1);
    assert_eq!(library["migration"]["backup"], json!(backup_name));
    assert_eq!(library["migration"]["previewId"], json!(preview_id));
    let names: Vec<&str> = library["skills"]
        .as_array()
        .expect("library.skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["note-taker", "pdf-tools"]);
    let pdf = library["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["name"] == "pdf-tools")
        .unwrap();
    assert_eq!(pdf["variants"].as_array().unwrap().len(), 1);
    assert_eq!(pdf["variants"][0]["name"], "general");
    assert_eq!(pdf["variants"][0]["targets"], json!([]));
    assert_eq!(pdf["variants"][0]["versions"].as_array().unwrap().len(), 1);
    assert_eq!(pdf["variants"][0]["versions"][0]["version"], "1.2.0");
    assert_eq!(pdf["variants"][0]["versions"][0]["versionInferred"], false);
    assert_eq!(
        pdf["variants"][0]["versions"][0]["revisions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let preview_pdf = preview["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["legacyDir"] == "pdf-tools")
        .unwrap();
    let pdf_revision = preview_pdf["revision"].as_str().unwrap().to_string();
    assert_eq!(
        pdf["variants"][0]["versions"][0]["revisions"][0]["revision"],
        json!(pdf_revision)
    );
    let legacy_dirs: Vec<&str> = pdf["variants"][0]["versions"][0]["revisions"][0]["origins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|origin| origin["legacyDir"].as_str().unwrap())
        .collect();
    assert_eq!(legacy_dirs, ["pdf-tools", "pdf-tools-copy"]);
    let note = library["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["name"] == "note-taker")
        .unwrap();
    assert_eq!(note["variants"][0]["versions"][0]["version"], "1.0.0");
    assert_eq!(note["variants"][0]["versions"][0]["versionInferred"], true);

    // 4. 每个修订内容与中枢逐字节一致；测试独立按规格重算指纹；revision.json 逐项列 sha256。
    let mut expected_sources: BTreeMap<String, String> = BTreeMap::new();
    for item in preview["skills"].as_array().unwrap() {
        let revision = item["revision"].as_str().unwrap().to_string();
        expected_sources
            .entry(revision)
            .or_insert_with(|| item["legacyDir"].as_str().unwrap().to_string());
    }
    let revisions_root = library_path.join("revisions");
    let revision_dirs: Vec<PathBuf> = fs::read_dir(&revisions_root)
        .expect("revisions 目录")
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(
        revision_dirs.len(),
        2,
        "应恰好两个修订目录：{revision_dirs:?}"
    );
    for revision_dir in &revision_dirs {
        let hex_name = revision_dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let revision = format!("sha256:{hex_name}");
        let legacy_dir = expected_sources
            .get(&revision)
            .unwrap_or_else(|| panic!("未知修订目录：{revision}"));
        assert_eq!(
            full_snapshot(&revision_dir.join("content"), &[]),
            full_snapshot(&fix.iso.join("hub").join(legacy_dir), &[]),
            "{revision} content 应与 hub/{legacy_dir} 逐字节一致"
        );
        let content_files = files_under(&revision_dir.join("content"));
        let owned: Vec<(String, Vec<u8>)> = content_files.clone();
        let refs: Vec<(&str, &[u8])> = owned
            .iter()
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect();
        assert_eq!(spec_fingerprint(&refs), revision, "{revision} 独立指纹");
        let revision_json: Value = serde_json::from_str(
            &fs::read_to_string(revision_dir.join("revision.json")).expect("revision.json"),
        )
        .unwrap();
        assert_eq!(revision_json["formatVersion"], 1);
        assert_eq!(revision_json["revision"], json!(revision));
        let listed: Vec<(&str, &str)> = revision_json["files"]
            .as_array()
            .expect("revision.json files")
            .iter()
            .map(|file| {
                (
                    file["path"].as_str().unwrap(),
                    file["sha256"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(listed.len(), content_files.len());
        for (path, bytes) in content_files {
            let (_, expected_sha) = listed
                .iter()
                .find(|(listed_path, _)| *listed_path == path)
                .unwrap_or_else(|| panic!("revision.json 缺少 {path}"));
            assert_eq!(*expected_sha, sha256_hex(&bytes), "{path} sha256");
        }
    }

    // 5. Harness 完全未改动。
    assert_eq!(
        full_snapshot(&fix.iso.join("home"), &[]),
        home_before,
        "确认迁移不得改动 Harness"
    );

    // 6. 再次确认与再次启动都不重复迁移，资源库逐字节不变。
    let library_before = full_snapshot(&library_path, &[]);
    let second_output = run(
        &["migration-confirm", "--preview-id", preview_id, "--json"],
        &fix.iso,
    );
    let second = json_stdout(&second_output, "第二次 migration-confirm");
    assert_eq!(second["status"], "alreadyInitialized");

    let agents_output = run(&["list-agents"], &fix.iso);
    assert!(
        agents_output.status.success(),
        "list-agents 应成功：{}",
        String::from_utf8_lossy(&agents_output.stderr)
    );

    let status_output = run(&["migration-status", "--json"], &fix.iso);
    let status = json_stdout(&status_output, "migration-status");
    assert_eq!(status["libraryInitialized"], true);
    assert_eq!(status["needsPreview"], false);
    assert_eq!(status["library"]["backup"], json!(backup_name));
    assert_eq!(
        full_snapshot(&library_path, &[]),
        library_before,
        "重复确认/启动不得改写资源库"
    );
    assert_eq!(
        fs::read_dir(&revisions_root).unwrap().count(),
        2,
        "仍应恰好两个修订目录"
    );
}

#[test]
fn confirm_requires_the_shown_preview_and_refuses_after_legacy_data_changes() {
    let fix = c1_fixture();
    // C2 只验证预览编号绑定，不引入同名待决定组：去掉相同副本，
    // 否则只改 pdf-tools 会使两个副本变成不同修订而要求额外的 --decide。
    fs::remove_dir_all(fix.iso.join("hub/pdf-tools-copy")).unwrap();

    // (a) 缺少 --preview-id：第一次写入前拒绝，零写入。
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(&["migration-confirm", "--json"], &fix.iso);
    assert!(!output.status.success(), "(a) 应非零退出");
    assert!(
        output.stdout.is_empty(),
        "(a) stdout 应为空：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("缺少 --preview-id"), "(a) stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before, "(a) 全隔离树不应变化");
    assert!(!fix.iso.join("data/library").exists(), "(a) 不应创建资源库");

    // (b) 无法解析的编号：同样零写入。
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &["migration-confirm", "--preview-id", "garbage", "--json"],
        &fix.iso,
    );
    assert!(!output.status.success(), "(b) 应非零退出");
    assert_eq!(full_snapshot(&fix.iso, &[]), before, "(b) 全隔离树不应变化");
    assert!(!fix.iso.join("data/library").exists(), "(b) 不应创建资源库");

    // (c) 预览之后改动旧版数据：旧编号失效，拒绝且零写入。
    let preview_output = run(&["migration-preview", "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let old_preview_id = preview["previewId"].as_str().unwrap().to_string();
    fs::write(
        fix.iso.join("hub/pdf-tools/SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.1\"\n---\n\n已变化\n",
    )
    .unwrap();
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "migration-confirm",
            "--preview-id",
            &old_preview_id,
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "(c) 应非零退出");
    assert!(
        output.stdout.is_empty(),
        "(c) stdout 应为空：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("预览编号已失效"), "(c) stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before, "(c) 全隔离树不应变化");
    assert!(!fix.iso.join("data/library").exists(), "(c) 不应创建资源库");

    // (d) 重新预览得到新编号后可以确认。
    let fresh_output = run(&["migration-preview", "--json"], &fix.iso);
    let fresh = json_stdout(&fresh_output, "重新 migration-preview");
    let fresh_id = fresh["previewId"].as_str().unwrap().to_string();
    assert_ne!(fresh_id, old_preview_id, "旧版数据变化后预览编号应变化");
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", &fresh_id, "--json"],
            &fix.iso,
        )
    });
    let confirm = json_stdout(&output, "新编号 migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

// ---------- C3：同名待决定组的选择与资源库结构 ----------

struct C3Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn c3_fixture() -> C3Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(
        &iso,
        "pdf-tools",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文 A\n",
        &[],
    );
    write_hub_skill(
        &iso,
        "pdf-tools-alt",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n不同的正文\n",
        &[],
    );
    write_hub_skill(
        &iso,
        "pdf-tools-v2",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"2.0.0\"\n---\n\n第二版\n",
        &[],
    );
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);
    let state = json!({
        "skillTags": { "pdf-tools": ["文档"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    C3Fixture { iso, _temp: temp }
}

fn preview_for(iso: &Path) -> Value {
    let output = run(&["migration-preview", "--json"], iso);
    json_stdout(&output, "migration-preview")
}

fn revision_of(preview: &Value, legacy_dir: &str) -> String {
    preview["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["legacyDir"] == legacy_dir)
        .unwrap_or_else(|| panic!("应有 {legacy_dir}"))["revision"]
        .as_str()
        .unwrap()
        .to_string()
}

fn library_json(iso: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(iso.join("data/library/library.json")).expect("library.json"),
    )
    .unwrap()
}

fn revision_list(version: &Value) -> Vec<String> {
    version["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|revision| revision["revision"].as_str().unwrap().to_string())
        .collect()
}

fn skill_by_name<'a>(library: &'a Value, name: &str) -> &'a Value {
    library["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["name"] == name)
        .unwrap_or_else(|| panic!("library 应有 Skill {name}"))
}

fn version_by_number<'a>(skill: &'a Value, version: &str) -> &'a Value {
    skill["variants"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|variant| variant["versions"].as_array().unwrap().iter())
        .find(|entry| entry["version"] == version)
        .unwrap_or_else(|| panic!("应有版本 {version}"))
}

fn variant_by_name<'a>(skill: &'a Value, name: &str) -> &'a Value {
    skill["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("应有变体 {name}"))
}

#[test]
fn each_non_anchor_member_is_decided_individually() {
    let fix = c3_fixture();
    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let r_p = revision_of(&preview, "pdf-tools");
    let r_a = revision_of(&preview, "pdf-tools-alt");
    let r_v = revision_of(&preview, "pdf-tools-v2");

    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "migration-confirm",
            "--preview-id",
            &preview_id,
            "--decide",
            "pdf-tools=history",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "旧的按组写法应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("按份选择"), "stderr：{stderr}");
    assert!(stderr.contains("--decide <旧目录名>="), "stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before);
    assert!(!fix.iso.join("data/library").exists());

    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "migration-confirm",
            "--preview-id",
            &preview_id,
            "--decide",
            "pdf-tools-alt=history",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "缺一份选择时应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("还有同名待决定的技能组未选择"),
        "stderr：{stderr}"
    );
    assert!(stderr.contains("1 份"), "stderr：{stderr}");
    assert!(stderr.contains("pdf-tools-v2"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before);
    assert!(!fix.iso.join("data/library").exists());

    let output = confirm::write(|| {
        run(
            &[
                "migration-confirm",
                "--preview-id",
                &preview_id,
                "--decide",
                "pdf-tools-alt=history",
                "--decide",
                "pdf-tools-v2=separate",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "混合 A 确认")["status"], "migrated");
    let library = library_json(&fix.iso);
    assert_eq!(
        library["migration"]["decisions"],
        json!({ "pdf-tools-alt": "history", "pdf-tools-v2": "separate" })
    );
    let names: Vec<&str> = library["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["note-taker", "pdf-tools", "pdf-tools-v2"]);
    let pdf = skill_by_name(&library, "pdf-tools");
    let variant_names: Vec<&str> = pdf["variants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| variant["name"].as_str().unwrap())
        .collect();
    assert_eq!(variant_names, ["general"]);
    let mut expected12 = vec![r_p.clone(), r_a.clone()];
    expected12.sort();
    assert_eq!(revision_list(version_by_number(pdf, "1.2.0")), expected12);
    assert!(
        pdf["variants"][0]["versions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|version| version["version"] != "2.0.0"),
        "pdf-tools 不应有 2.0.0"
    );
    assert_eq!(
        pdf["categories"],
        json!([{ "name": "文档", "locked": true }])
    );
    let pdf_v2 = skill_by_name(&library, "pdf-tools-v2");
    let variant_names: Vec<&str> = pdf_v2["variants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| variant["name"].as_str().unwrap())
        .collect();
    assert_eq!(variant_names, ["general"]);
    assert_eq!(
        revision_list(version_by_number(pdf_v2, "2.0.0")),
        [r_v.clone()]
    );
    assert_eq!(
        pdf_v2["categories"],
        json!([{ "name": "文档", "locked": true }])
    );

    let fix = c3_fixture();
    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let r_p = revision_of(&preview, "pdf-tools");
    let r_a = revision_of(&preview, "pdf-tools-alt");
    let r_v = revision_of(&preview, "pdf-tools-v2");
    let mixed_b_args = [
        "migration-confirm",
        "--preview-id",
        preview_id.as_str(),
        "--decide",
        "pdf-tools-alt=variant",
        "--decide",
        "pdf-tools-v2=history",
        "--json",
    ];
    let output = confirm::write(|| run(&mixed_b_args, &fix.iso));
    assert_eq!(json_stdout(&output, "混合 B 确认")["status"], "migrated");
    let library_path = native(fix.iso.join("data/library/library.json"));
    let mut library1: Value = serde_json::from_slice(&fs::read(&library_path).unwrap()).unwrap();
    strip_timestamp_keys(&mut library1);
    let revisions1 = full_snapshot(&fix.iso.join("data/library/revisions"), &[]);

    let library = library_json(&fix.iso);
    let names: Vec<&str> = library["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["note-taker", "pdf-tools"]);
    let pdf = skill_by_name(&library, "pdf-tools");
    let variant_names: Vec<&str> = pdf["variants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| variant["name"].as_str().unwrap())
        .collect();
    assert_eq!(variant_names, ["general", "pdf-tools-alt"]);
    let general = variant_by_name(pdf, "general");
    assert_eq!(
        revision_list(
            general["versions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|version| version["version"] == "1.2.0")
                .expect("general 1.2.0")
        ),
        [r_p.clone()]
    );
    assert_eq!(
        revision_list(
            general["versions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|version| version["version"] == "2.0.0")
                .expect("general 2.0.0")
        ),
        [r_v.clone()]
    );
    let alt_version = variant_by_name(pdf, "pdf-tools-alt")["versions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|version| version["version"] == "1.2.0")
        .expect("pdf-tools-alt 1.2.0");
    assert_eq!(revision_list(alt_version), [r_a.clone()]);

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fix.iso));
    assert_eq!(json_stdout(&output, "混合 B 回退")["status"], "rolledBack");
    let preview2 = preview_for(&fix.iso);
    assert_eq!(
        preview2["previewId"].as_str().unwrap(),
        preview_id,
        "回退后再预览编号应相同"
    );
    let output = confirm::write(|| run(&mixed_b_args, &fix.iso));
    assert_eq!(json_stdout(&output, "混合 B 再确认")["status"], "migrated");
    let mut library2: Value = serde_json::from_slice(&fs::read(&library_path).unwrap()).unwrap();
    strip_timestamp_keys(&mut library2);
    assert_eq!(library2, library1, "回退再确认后 library.json 应一致");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library/revisions"), &[]),
        revisions1,
        "回退再确认后 revisions 应逐字节一致"
    );
}

#[test]
fn undecided_groups_block_confirm_and_each_choice_builds_the_expected_structure() {
    // (a) 未选择、未知组与非法选择都在第一次写入前拒绝。
    let fix = c3_fixture();
    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();

    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &["migration-confirm", "--preview-id", &preview_id],
        &fix.iso,
    );
    assert!(!output.status.success(), "未选择时应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("还有同名待决定的技能组未选择"),
        "stderr：{stderr}"
    );
    assert!(stderr.contains("pdf-tools"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before);
    assert!(!fix.iso.join("data/library").exists());

    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "migration-confirm",
            "--preview-id",
            &preview_id,
            "--decide",
            "unknown=history",
            "--decide",
            "pdf-tools-alt=history",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "未知组时应非零退出");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("未知的同名组"),
        "stderr：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(full_snapshot(&fix.iso, &[]), before);
    assert!(!fix.iso.join("data/library").exists());

    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "migration-confirm",
            "--preview-id",
            &preview_id,
            "--decide",
            "pdf-tools=merge",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "非法选择时应非零退出");
    assert_eq!(full_snapshot(&fix.iso, &[]), before);
    assert!(!fix.iso.join("data/library").exists());

    // (b) 三种选择各自产生预期资源库结构。
    for choice in ["history", "variant", "separate"] {
        let fix = c3_fixture();
        let preview = preview_for(&fix.iso);
        let preview_id = preview["previewId"].as_str().unwrap().to_string();
        let r_p = revision_of(&preview, "pdf-tools");
        let r_a = revision_of(&preview, "pdf-tools-alt");
        let r_v = revision_of(&preview, "pdf-tools-v2");
        let decide_alt = format!("pdf-tools-alt={choice}");
        let decide_v2 = format!("pdf-tools-v2={choice}");
        let output = confirm::write(|| {
            run(
                &[
                    "migration-confirm",
                    "--preview-id",
                    &preview_id,
                    "--decide",
                    &decide_alt,
                    "--decide",
                    &decide_v2,
                    "--json",
                ],
                &fix.iso,
            )
        });
        let confirm = json_stdout(&output, "migration-confirm");
        assert_eq!(confirm["status"], "migrated", "{choice}");
        let library = library_json(&fix.iso);
        assert_eq!(
            library["migration"]["decisions"],
            json!({ "pdf-tools-alt": choice, "pdf-tools-v2": choice }),
            "{choice} decisions"
        );
        assert_eq!(
            fs::read_dir(fix.iso.join("data/library/revisions"))
                .unwrap()
                .count(),
            4,
            "{choice} 应有 4 个修订目录"
        );
        let names: Vec<&str> = library["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| skill["name"].as_str().unwrap())
            .collect();

        match choice {
            "history" => {
                assert_eq!(names, ["note-taker", "pdf-tools"]);
                let pdf = skill_by_name(&library, "pdf-tools");
                assert_eq!(pdf["variants"].as_array().unwrap().len(), 1);
                assert_eq!(pdf["variants"][0]["name"], "general");
                let mut expected12 = vec![r_p.clone(), r_a.clone()];
                expected12.sort();
                assert_eq!(revision_list(version_by_number(pdf, "1.2.0")), expected12);
                assert_eq!(
                    revision_list(version_by_number(pdf, "2.0.0")),
                    [r_v.clone()]
                );
                assert_eq!(
                    pdf["categories"],
                    json!([{ "name": "文档", "locked": true }])
                );
            }
            "variant" => {
                assert_eq!(names, ["note-taker", "pdf-tools"]);
                let pdf = skill_by_name(&library, "pdf-tools");
                let variant_names: Vec<&str> = pdf["variants"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|variant| variant["name"].as_str().unwrap())
                    .collect();
                assert_eq!(variant_names, ["general", "pdf-tools-alt", "pdf-tools-v2"]);
                for variant in pdf["variants"].as_array().unwrap() {
                    assert_eq!(variant["targets"], json!([]));
                }
                assert_eq!(
                    revision_list(&variant_by_name(pdf, "general")["versions"][0]),
                    [r_p.clone()]
                );
                assert_eq!(
                    revision_list(&variant_by_name(pdf, "pdf-tools-alt")["versions"][0]),
                    [r_a.clone()]
                );
                assert_eq!(
                    revision_list(&variant_by_name(pdf, "pdf-tools-v2")["versions"][0]),
                    [r_v.clone()]
                );
                assert_eq!(
                    variant_by_name(pdf, "pdf-tools-v2")["versions"][0]["version"],
                    "2.0.0"
                );
            }
            "separate" => {
                assert_eq!(
                    names,
                    ["note-taker", "pdf-tools", "pdf-tools-alt", "pdf-tools-v2"]
                );
                for (name, revision) in [
                    ("pdf-tools", r_p.clone()),
                    ("pdf-tools-alt", r_a.clone()),
                    ("pdf-tools-v2", r_v.clone()),
                ] {
                    let skill = skill_by_name(&library, name);
                    assert_eq!(skill["variants"].as_array().unwrap().len(), 1, "{name}");
                    assert_eq!(skill["variants"][0]["name"], "general");
                    assert_eq!(
                        revision_list(&skill["variants"][0]["versions"][0]),
                        [revision]
                    );
                    assert_eq!(
                        skill["categories"],
                        json!([{ "name": "文档", "locked": true }]),
                        "{name} categories"
                    );
                }
            }
            _ => unreachable!(),
        }
    }

    // (c) 决定也绑定到预览：旧版数据变化后编号与选择一起作废。
    let fix = c3_fixture();
    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    fs::write(
        fix.iso.join("hub/pdf-tools-alt/extra.txt"),
        "changed after preview\n",
    )
    .unwrap();
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "migration-confirm",
            "--preview-id",
            &preview_id,
            "--decide",
            "pdf-tools=history",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "旧编号应非零退出");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("预览编号已失效"),
        "stderr：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(full_snapshot(&fix.iso, &[]), before);
    assert!(!fix.iso.join("data/library").exists());
}

// ---------- C4：旧技能标签成为锁定分类；Agent 标签只留在本机 ----------

struct C4Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
    codex_id: String,
    claude_id: String,
}

fn c4_fixture() -> C4Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(
        &iso,
        "pdf-tools",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);

    let codex_skills = native(iso.join("home/.codex/skills"));
    let claude_skills = native(iso.join("home/.claude/skills"));
    fs::create_dir_all(&codex_skills).unwrap();
    fs::create_dir_all(&claude_skills).unwrap();
    let codex_id = format!("codex:{}", codex_skills.display());
    let claude_id = format!("claudeCode:{}", claude_skills.display());
    let state = json!({
        "agents": [
            {"id": codex_id, "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
            {"id": claude_id, "name": "Claude Code", "type": "claudeCode", "skillsPath": claude_skills.to_string_lossy()},
        ],
        "skillTags": {
            "pdf-tools": ["文档", "效率"],
            "orphan-skill": ["归档"],
        },
        "agentTags": {
            codex_id.clone(): ["工作"],
            claude_id.clone(): ["个人", "工作"],
        },
        "syncConfig": {
            "enabled": true,
            "endpoint": format!("local://{}", iso.join("remote").display()),
            "bucket": "",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 5,
            "encrypt": false,
        },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    C4Fixture {
        iso,
        codex_id,
        claude_id,
        _temp: temp,
    }
}

/// 收集远端对象的明文内容；zip blob 同时解码条目，使明文搜索对压缩内容也有意义。
fn remote_plaintext_parts(remote: &Path) -> Vec<(String, Vec<u8>)> {
    let mut parts = Vec::new();
    for (path, entry) in full_snapshot(remote, &[]) {
        let SnapEntry::File(bytes) = entry else {
            continue;
        };
        parts.push((format!("{path}#object"), bytes.clone()));
        if let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
            for index in 0..archive.len() {
                if let Ok(mut file) = archive.by_index(index) {
                    let mut decoded = Vec::new();
                    use std::io::Read as _;
                    if file.read_to_end(&mut decoded).is_ok() {
                        parts.push((format!("{path}#zip:{}", file.name()), decoded));
                    }
                }
            }
        }
    }
    parts
}

#[test]
fn legacy_tags_become_locked_categories_and_agent_tags_stay_local() {
    let fix = c4_fixture();
    let state_before = fs::read(fix.iso.join("data/state.json")).unwrap();
    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", &preview_id, "--json"],
            &fix.iso,
        )
    });
    let confirm = json_stdout(&output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");

    let library_path = native(fix.iso.join("data/library/library.json"));
    let library_text = fs::read_to_string(&library_path).unwrap();
    let library: Value = serde_json::from_str(&library_text).unwrap();
    let categories: Vec<String> = library["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|category| category.as_str().unwrap().to_string())
        .collect();
    let mut sorted = categories.clone();
    sorted.sort();
    assert_eq!(categories, sorted, "顶层 categories 应排序");
    assert_eq!(categories, ["归档", "效率", "文档"]);

    let pdf = skill_by_name(&library, "pdf-tools");
    let pdf_categories = pdf["categories"].as_array().unwrap();
    let mut pdf_names: Vec<&str> = pdf_categories
        .iter()
        .map(|category| category["name"].as_str().unwrap())
        .collect();
    pdf_names.sort();
    assert_eq!(pdf_names, ["效率", "文档"]);
    assert!(pdf_categories
        .iter()
        .all(|category| category["locked"] == true));
    let note = skill_by_name(&library, "note-taker");
    assert_eq!(note["categories"], json!([]));
    for forbidden in [
        fix.codex_id.as_str(),
        fix.claude_id.as_str(),
        "工作",
        "个人",
        "agentTags",
    ] {
        assert!(
            !library_text.contains(forbidden),
            "library.json 不应包含 {forbidden}"
        );
    }

    let harness_text = fs::read_to_string(fix.iso.join("data/harness-tags.json")).unwrap();
    let harness: Value = serde_json::from_str(&harness_text).unwrap();
    assert_eq!(harness["formatVersion"], 1);
    let entries = harness["harnessTags"].as_array().unwrap();
    let harness_ids: Vec<&str> = entries
        .iter()
        .map(|entry| entry["harness"].as_str().unwrap())
        .collect();
    let mut sorted_ids = harness_ids.clone();
    sorted_ids.sort();
    assert_eq!(harness_ids, sorted_ids, "harnessTags 应按 harness 排序");
    let codex_entry = entries
        .iter()
        .find(|entry| entry["harness"] == json!(fix.codex_id))
        .expect("codex harnessTags");
    assert_eq!(codex_entry["tags"], json!(["工作"]));
    assert_eq!(codex_entry["localOnly"], true);
    assert_eq!(codex_entry["linkedCategories"], json!([]));
    let claude_entry = entries
        .iter()
        .find(|entry| entry["harness"] == json!(fix.claude_id))
        .expect("claude harnessTags");
    assert_eq!(claude_entry["tags"], json!(["个人", "工作"]));
    assert_eq!(claude_entry["localOnly"], true);
    assert_eq!(claude_entry["linkedCategories"], json!([]));

    assert_eq!(
        fs::read(fix.iso.join("data/state.json")).unwrap(),
        state_before,
        "旧 state.json（含 agentTags）必须原样保留"
    );

    // 负责人决定：资源库初始化后旧版同步停用（#3、#26）
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let harness_before = fs::read(fix.iso.join("data/harness-tags.json")).unwrap();
    let output = run(&["sync"], &fix.iso);
    assert!(
        !output.status.success(),
        "资源库初始化后旧版 sync 应非零退出"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("旧版同步已停用"),
        "stderr 应说明旧版同步已停用：{stderr}"
    );
    std::thread::sleep(std::time::Duration::from_secs(1));
    let remote = fix.iso.join("remote");
    assert!(
        !remote.exists() || remote_plaintext_parts(&remote).is_empty(),
        "被拒绝的旧版 sync 不得写入远端同步对象"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "sync 不得改写资源库"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/harness-tags.json")).unwrap(),
        harness_before,
        "sync 不得改写本机 Harness 标签"
    );
}

// ---------- C5：确认迁移不上传、不写 Harness ----------

fn counting_listener() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::io::Write as _;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = stream.write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    let _ = stream.flush();
                }
                Err(_) => break,
            }
        }
    });
    (port, count)
}

enum C5SyncFixture {
    S3(u16),
    Local,
}

fn c5_fixture(temp: &tempfile::TempDir, name: &str, variant: &C5SyncFixture) -> PathBuf {
    let iso = temp.path().join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(
        &iso,
        "pdf-tools",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );

    let codex_skills = native(iso.join("home/.codex/skills"));
    let harness_skill = codex_skills.join("pdf-tools");
    fs::create_dir_all(harness_skill.join("scripts")).unwrap();
    fs::write(harness_skill.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    fs::write(harness_skill.join("scripts/run.txt"), PDF_RUN_TXT).unwrap();
    fs::write(
        iso.join("home/.codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();

    let sync_config = match variant {
        C5SyncFixture::S3(port) => json!({
            "enabled": true,
            "endpoint": format!("http://127.0.0.1:{port}"),
            "bucket": "preview-test",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "SYNTHETICAK",
            "pollSecs": 5,
            "encrypt": false,
        }),
        C5SyncFixture::Local => json!({
            "enabled": true,
            "endpoint": format!("local://{}", iso.join("remote").display()),
            "bucket": "",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 5,
            "encrypt": false,
        }),
    };
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [
            {"id": codex_id, "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
        ],
        "skillTags": { "pdf-tools": ["文档"] },
        "syncConfig": sync_config,
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    if matches!(variant, C5SyncFixture::S3(_)) {
        fs::write(
            iso.join("secrets/secrets.json"),
            serde_json::to_string_pretty(&json!({"s3-secret": "synthetic-secret-key"})).unwrap(),
        )
        .unwrap();
    }
    iso
}

fn assert_confirm_never_uploads_or_touches_harnesses(
    iso: &Path,
    connections: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
    label: &str,
) {
    use std::sync::atomic::Ordering;
    let home_before = full_snapshot(&iso.join("home"), &[]);
    let preview = preview_for(iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", &preview_id, "--json"],
            iso,
        )
    });
    let confirm = json_stdout(&output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated", "{label}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "{label} 确认迁移不应产生网络连接"
    );
    let remote = iso.join("remote");
    if remote.exists() {
        assert!(
            fs::read_dir(&remote).unwrap().next().is_none(),
            "{label} local 远端目录应为空"
        );
    }
    assert_eq!(
        full_snapshot(&iso.join("home"), &[]),
        home_before,
        "{label} Harness 目录不应变化"
    );
}

#[test]
fn confirm_never_uploads_or_touches_harnesses() {
    let temp = tempfile::tempdir().unwrap();
    let (port, connections) = counting_listener();
    let iso_s3 = c5_fixture(&temp, "iso-s3", &C5SyncFixture::S3(port));
    assert_confirm_never_uploads_or_touches_harnesses(&iso_s3, &connections, "S3");
    let iso_local = c5_fixture(&temp, "iso-local", &C5SyncFixture::Local);
    assert_confirm_never_uploads_or_touches_harnesses(&iso_local, &connections, "local");
}

// ---------- C6：确认迁移失败注入与真实文件系统失败恢复 ----------

fn run_with_fail_point(args: &[&str], iso: &Path, point: &str) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", point)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .entry_output()
        .expect("启动程序失败")
}

struct C6Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn c6_fixture() -> C6Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(
        &iso,
        "pdf-tools",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);
    let codex_skills = native(iso.join("home/.codex/skills"));
    fs::create_dir_all(&codex_skills).unwrap();
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [
            {"id": codex_id, "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
        ],
        "agentTags": { codex_id: ["工作"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    // 迁移前已经存在的 harness-tags.json 不是迁移产物；成功时也必须保留其字节。
    fs::write(iso.join("data/harness-tags.json"), "foreign\n").unwrap();
    C6Fixture { iso, _temp: temp }
}

fn no_staging_left(iso: &Path) -> bool {
    fs::read_dir(iso.join("data/migration"))
        .map(|entries| {
            entries.filter_map(|entry| entry.ok()).all(|entry| {
                !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".library-staging-")
            })
        })
        .unwrap_or(true)
}

fn replaced_harness_tag_bytes(iso: &Path) -> Vec<Vec<u8>> {
    fs::read_dir(iso.join("data/migration"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("harness-tags-replaced-")
                && entry.path().is_file()
        })
        .map(|entry| fs::read(entry.path()).unwrap())
        .collect()
}

/// 存续期间目录里不能新增、删除或改名直接条目；离开作用域时恢复。
struct Unwritable(PathBuf);

impl Unwritable {
    fn new(dir: &Path) -> Self {
        let guard = Self(dir.to_path_buf());
        guard.set(true);
        assert!(
            fs::write(dir.join("probe"), "").is_err(),
            "{} 应不可写（不能以 root 运行）",
            dir.display()
        );
        guard
    }

    #[cfg(unix)]
    fn set(&self, blocked: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if blocked { 0o555 } else { 0o755 };
        fs::set_permissions(&self.0, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Windows 上条目自身允许删除时仍可移走，所以直接条目也要拒绝删除。
    #[cfg(windows)]
    fn set(&self, blocked: bool) {
        let children = fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| (entry.unwrap().path(), "*S-1-1-0:(DE)"));
        let items = std::iter::once((self.0.clone(), "*S-1-1-0:(WD,AD,DC)")).chain(children);
        for (path, denied) in items {
            let change = if blocked {
                ["/deny", denied]
            } else {
                ["/remove:d", "*S-1-1-0"]
            };
            let output = Command::new("icacls")
                .arg(native(&path))
                .args(change)
                .arg("/Q")
                .output()
                .unwrap();
            assert!(output.status.success(), "icacls 失败：{}", path.display());
        }
    }
}

impl Drop for Unwritable {
    fn drop(&mut self) {
        self.set(false);
    }
}

fn assert_injected_failure_restored(iso: &Path, point: &str) {
    let preview = preview_for(iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let before = full_snapshot(iso, &[]);
    let args = ["migration-confirm", "--preview-id", &preview_id, "--json"];
    let code = confirm::code_of(&run_with_fail_point(&args, iso, point));
    let output = run_with_fail_point(&confirm::with_code(&args, &code), iso, point);
    assert!(!output.status.success(), "{point} 应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("迁移失败"), "{point} stderr：{stderr}");
    assert!(
        stderr.contains("已恢复到迁移前状态"),
        "{point} stderr：{stderr}"
    );
    assert!(
        stderr.contains(&format!("测试注入的失败：{point}")),
        "{point} stderr：{stderr}"
    );
    assert_eq!(
        full_snapshot(iso, &[]),
        before,
        "{point} 失败后全隔离树应逐字节一致"
    );
    assert!(!iso.join("data/library").exists(), "{point} 不应留下资源库");
    assert!(no_staging_left(iso), "{point} 不应留下 staging");
    let status_output = run(&["migration-status", "--json"], iso);
    let status = json_stdout(&status_output, "migration-status");
    assert_eq!(status["libraryInitialized"], false, "{point}");

    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", &preview_id, "--json"],
            iso,
        )
    });
    let confirm = json_stdout(&output, "无注入 migration-confirm");
    assert_eq!(confirm["status"], "migrated", "{point}");
    let replaced = replaced_harness_tag_bytes(iso);
    assert!(
        replaced.iter().any(|bytes| bytes == b"foreign\n"),
        "{point} 成功后应保留被替换的 foreign harness-tags：{replaced:?}"
    );
}

#[test]
fn failure_at_any_confirm_step_restores_pre_migration_state() {
    for point in [
        "confirm:staging",
        "confirm:revisions",
        "confirm:index",
        "confirm:harness-tags",
        "confirm:commit",
    ] {
        let fix = c6_fixture();
        assert_injected_failure_restored(&fix.iso, point);
    }

    for blocked in ["data", "data/migration"] {
        let fix = c6_fixture();
        let preview = preview_for(&fix.iso);
        let preview_id = preview["previewId"].as_str().unwrap().to_string();
        let before = full_snapshot(&fix.iso, &[]);
        let args = ["migration-confirm", "--preview-id", &preview_id, "--json"];
        if blocked == "data" {
            // 预览阶段：连确认码都登记不了，要说明是迁移失败，且不留下任何东西。
            let unwritable = Unwritable::new(&fix.iso.join(blocked));
            let output = run(&args, &fix.iso);
            drop(unwritable);
            assert_eq!(output.status.code(), Some(1), "预览应失败");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("迁移失败"), "预览 stderr：{stderr}");
            assert!(stderr.contains("未做任何改动"), "预览 stderr：{stderr}");
            assert_eq!(full_snapshot(&fix.iso, &[]), before, "预览失败零改动");
            assert!(!fix.iso.join("data/change-gate").exists());
        }
        // 执行阶段：目录变为不可写之前先取确认码，失败才会落在迁移本身。
        let code = confirm::code_of(&run(&args, &fix.iso));
        assert_eq!(full_snapshot(&fix.iso, &[]), before, "预览零改动");
        let unwritable = Unwritable::new(&fix.iso.join(blocked));
        let output = run(&confirm::with_code(&args, &code), &fix.iso);
        // 先恢复权限，再做任何断言，确保断言失败也不会留下不可写目录。
        drop(unwritable);
        assert!(!output.status.success(), "{blocked} 应非零退出");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("迁移失败"), "{blocked} stderr：{stderr}");
        assert_eq!(
            full_snapshot(&fix.iso, &[]),
            before,
            "{blocked} 失败后全隔离树应逐字节一致"
        );
        assert!(!fix.iso.join("data/library").exists());
        assert!(no_staging_left(&fix.iso));
    }
}

// ---------- R1–R4：migration-rollback 恢复旧版数据与旧中枢 ----------

struct RollbackFixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn rollback_fixture(port: u16) -> RollbackFixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(
        &iso,
        "pdf-tools",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);

    let codex_skills = native(iso.join("home/.codex/skills"));
    let harness_skill = codex_skills.join("pdf-tools");
    fs::create_dir_all(harness_skill.join("scripts")).unwrap();
    fs::write(harness_skill.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    fs::write(harness_skill.join("scripts/run.txt"), PDF_RUN_TXT).unwrap();
    fs::write(
        iso.join("home/.codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();
    fs::create_dir_all(iso.join("data/imports")).unwrap();
    fs::write(iso.join("data/imports/old.txt"), "old\n").unwrap();

    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [
            {"id": codex_id.clone(), "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
        ],
        "skillTags": { "pdf-tools": ["文档"] },
        "agentTags": { codex_id: ["工作"] },
        "syncConfig": {
            "enabled": true,
            "endpoint": format!("http://127.0.0.1:{port}"),
            "bucket": "preview-test",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "SYNTHETICAK",
            "pollSecs": 5,
            "encrypt": false,
        },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    fs::write(
        iso.join("secrets/secrets.json"),
        serde_json::to_string_pretty(&json!({"s3-secret": "synthetic-secret-key"})).unwrap(),
    )
    .unwrap();
    RollbackFixture { iso, _temp: temp }
}

fn simulate_new_version_activity(iso: &Path) {
    fs::write(
        iso.join("hub/pdf-tools/SKILL.md"),
        format!("{PDF_SKILL_MD}\n迁移后的新正文\n"),
    )
    .unwrap();
    write_hub_skill(
        iso,
        "new-skill",
        "---\nname: new-skill\ndescription: 新技能\n---\n\n# New\n",
        &[],
    );
    fs::remove_dir_all(iso.join("hub/note-taker")).unwrap();
    let state_path = native(iso.join("data/state.json"));
    let mut state: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    state["touchedAfterMigration"] = json!(true);
    fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    fs::write(iso.join("data/imports/new.txt"), "new\n").unwrap();
}

#[test]
fn rollback_restores_legacy_data_and_hub_and_marks_library_uninitialized() {
    let (port, connections) = counting_listener();
    let fix = rollback_fixture(port);
    let data_excludes = ["migration", "webview", "catalog-repositories"];
    let before_data = full_snapshot(&fix.iso.join("data"), &data_excludes);
    let before_hub = full_snapshot(&fix.iso.join("hub"), &[]);
    let before_home = full_snapshot(&fix.iso.join("home"), &[]);

    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let backup_path = preview["backup"]["path"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", &preview_id, "--json"],
            &fix.iso,
        )
    });
    let confirm = json_stdout(&output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
    simulate_new_version_activity(&fix.iso);
    let before_attempt = full_snapshot(&fix.iso, &[]);

    let output = run(&["migration-rollback"], &fix.iso);
    assert!(output.status.success(), "不带 --yes 的计划应零退出");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("未执行回退"), "stdout：{stdout}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before_attempt, "计划不得写入");

    let output = run(&["migration-rollback", "--json"], &fix.iso);
    let planned = json_stdout(&output, "migration-rollback --json");
    assert_eq!(planned["status"], "planned");
    assert_eq!(planned["backup"], json!(backup_path));
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before_attempt,
        "JSON 计划不得写入"
    );

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fix.iso));
    let rolled = json_stdout(&output, "migration-rollback --yes --json");
    assert_eq!(rolled["status"], "rolledBack");
    assert_eq!(rolled["backup"], json!(backup_path));
    let replaced = PathBuf::from(rolled["replaced"].as_str().unwrap());
    assert!(replaced.is_dir(), "replaced 应存在：{}", replaced.display());
    assert!(
        replaced.starts_with(fix.iso.join("data/migration/rollbacks")),
        "replaced 应在 rollbacks 下：{}",
        replaced.display()
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data"), &data_excludes),
        before_data,
        "data 应恢复到备份时状态"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("hub"), &[]),
        before_hub,
        "hub 应恢复到备份时状态"
    );
    assert!(!fix.iso.join("data/library").exists());
    assert!(!fix.iso.join("data/harness-tags.json").exists());
    assert!(replaced.join("data/library/library.json").is_file());
    assert!(replaced.join("hub/new-skill/SKILL.md").is_file());
    let rollback_dir = replaced.parent().unwrap();
    assert!(rollback_dir.join("rollback.json").is_file());

    let output = run(&["migration-status", "--json"], &fix.iso);
    let status = json_stdout(&output, "migration-status");
    assert_eq!(status["libraryInitialized"], false);
    assert_eq!(status["needsPreview"], true);
    assert_eq!(
        full_snapshot(&fix.iso.join("home"), &[]),
        before_home,
        "Harness home 不得变化"
    );
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        connections.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "回退不得产生网络连接"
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

#[test]
fn reconfirm_after_rollback_yields_the_same_library() {
    let (port, _connections) = counting_listener();
    let fix = rollback_fixture(port);
    write_hub_skill(
        &fix.iso,
        "pdf-tools-alt",
        &PDF_SKILL_MD.replace("正文。", "不同的正文"),
        &[],
    );

    let preview1 = preview_for(&fix.iso);
    let id1 = preview1["previewId"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "migration-confirm",
                "--preview-id",
                &id1,
                "--decide",
                "pdf-tools-alt=variant",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "第一次确认")["status"], "migrated");
    let library_path = native(fix.iso.join("data/library/library.json"));
    let mut l1: Value = serde_json::from_slice(&fs::read(&library_path).unwrap()).unwrap();
    strip_timestamp_keys(&mut l1);
    let revisions1 = full_snapshot(&fix.iso.join("data/library/revisions"), &[]);

    simulate_new_version_activity(&fix.iso);
    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fix.iso));
    assert_eq!(json_stdout(&output, "rollback")["status"], "rolledBack");

    let preview2 = preview_for(&fix.iso);
    let id2 = preview2["previewId"].as_str().unwrap().to_string();
    assert_eq!(id2, id1, "恢复到同一旧版状态后预览编号应相同");
    assert_eq!(preview2["backup"]["reused"], true, "应复用原完整备份");
    let output = confirm::write(|| {
        run(
            &[
                "migration-confirm",
                "--preview-id",
                &id2,
                "--decide",
                "pdf-tools-alt=variant",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "第二次确认")["status"], "migrated");
    let mut l2: Value = serde_json::from_slice(&fs::read(&library_path).unwrap()).unwrap();
    strip_timestamp_keys(&mut l2);
    assert_eq!(l2, l1, "除时间戳外 library.json 应完全一致");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library/revisions"), &[]),
        revisions1,
        "revisions 应逐字节一致"
    );
}

fn confirmed_fixture_with_activity(port: u16) -> (RollbackFixture, Value) {
    let fix = rollback_fixture(port);
    let preview = preview_for(&fix.iso);
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", &preview_id, "--json"],
            &fix.iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
    simulate_new_version_activity(&fix.iso);
    (fix, preview)
}

fn assert_rollback_refused_and_unchanged(fix: &RollbackFixture, label: &str) {
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(&["migration-rollback", "--yes"], &fix.iso);
    assert!(!output.status.success(), "{label} 应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("无法回退"), "{label} stderr：{stderr}");
    assert!(
        stderr.contains("备份缺失或损坏"),
        "{label} stderr：{stderr}"
    );
    assert!(
        stderr.contains("当前数据未做任何改动"),
        "{label} stderr：{stderr}"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "{label} 失败后全隔离树不应变化"
    );
    assert!(
        fix.iso.join("data/library").is_dir(),
        "{label} 资源库应保留"
    );
    let output = run(&["migration-status", "--json"], &fix.iso);
    assert_eq!(
        json_stdout(&output, "migration-status")["libraryInitialized"],
        true
    );
}

#[test]
fn rollback_refuses_when_backup_is_missing_or_corrupt() {
    let (port, _connections) = counting_listener();

    // (a) 文件字节被篡改；计划模式也必须同样只读拒绝。
    let (fix, preview) = confirmed_fixture_with_activity(port);
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    fs::write(backup.join("hub/pdf-tools/SKILL.md"), "tampered\n").unwrap();
    let before_plan = full_snapshot(&fix.iso, &[]);
    let output = run(&["migration-rollback"], &fix.iso);
    assert!(!output.status.success(), "损坏备份的计划也应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("无法回退"), "stderr：{stderr}");
    assert!(stderr.contains("备份缺失或损坏"), "stderr：{stderr}");
    assert!(stderr.contains("当前数据未做任何改动"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before_plan, "计划不得写入");
    assert_rollback_refused_and_unchanged(&fix, "tampered");

    // (b) manifest 缺失。
    let (fix, preview) = confirmed_fixture_with_activity(port);
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    fs::remove_file(backup.join("manifest.json")).unwrap();
    assert_rollback_refused_and_unchanged(&fix, "missing manifest");

    // (c) 整个备份目录改名，原备份缺失。
    let (fix, preview) = confirmed_fixture_with_activity(port);
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    let renamed = backup.with_file_name("moved-away-backup");
    fs::rename(&backup, &renamed).unwrap();
    assert_rollback_refused_and_unchanged(&fix, "missing backup dir");

    // (d) 只预览、从未确认：不是备份问题，而是没有可回退的已初始化资源库。
    let fix = rollback_fixture(port);
    let _preview = preview_for(&fix.iso);
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(&["migration-rollback", "--yes"], &fix.iso);
    assert!(!output.status.success(), "未初始化时应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("新版资源库未初始化"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&fix.iso, &[]), before, "未初始化拒绝不得写入");
}

#[test]
fn failure_during_rollback_restores_the_pre_rollback_state() {
    let (port, _connections) = counting_listener();
    for point in ["rollback:staged", "rollback:data", "rollback:hub"] {
        let (fix, _preview) = confirmed_fixture_with_activity(port);
        let before = full_snapshot(&fix.iso, &[]);
        let args = ["migration-rollback", "--yes"];
        let code = confirm::code_of(&run_with_fail_point(&args, &fix.iso, point));
        let output = run_with_fail_point(&confirm::with_code(&args, &code), &fix.iso, point);
        assert!(!output.status.success(), "{point} 应非零退出");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("回退失败"), "{point} stderr：{stderr}");
        assert!(
            stderr.contains("已恢复到回退前状态"),
            "{point} stderr：{stderr}"
        );
        assert!(
            stderr.contains(&format!("测试注入的失败：{point}")),
            "{point} stderr：{stderr}"
        );
        assert_eq!(
            full_snapshot(&fix.iso, &[]),
            before,
            "{point} 失败后全隔离树（含 data/migration）应逐字节一致"
        );
        assert!(
            fix.iso.join("data/library").is_dir(),
            "{point} 资源库应保留"
        );

        let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fix.iso));
        assert_eq!(
            json_stdout(&output, "无注入 migration-rollback")["status"],
            "rolledBack",
            "{point} 后应可正常回退"
        );
    }

    let (fix, _preview) = confirmed_fixture_with_activity(port);
    let before = full_snapshot(&fix.iso, &[]);
    let args = ["migration-rollback", "--yes"];
    let code = confirm::code_of(&run(&args, &fix.iso));
    let unwritable = Unwritable::new(&fix.iso.join("hub"));
    let output = run(&confirm::with_code(&args, &code), &fix.iso);
    // 先恢复权限，再做任何断言，避免断言失败留下不可写目录。
    drop(unwritable);
    assert!(!output.status.success(), "hub 不可写时回退应非零退出");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("回退失败"), "stderr：{stderr}");
    assert!(stderr.contains("已恢复到回退前状态"), "stderr：{stderr}");
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "真实文件系统失败后全隔离树应逐字节一致"
    );
    assert!(fix.iso.join("data/library").is_dir());
}
