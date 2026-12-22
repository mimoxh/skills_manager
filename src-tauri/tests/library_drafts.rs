//! 工单 11：草稿与变体。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/harness_program.rs"]
mod harness_program;
use harness_program::on_path;

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/revision_guard.rs"]
mod revision_guard;

use revision_guard::allow_tampering;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_RUN_TXT: &str = "run-script-bytes\n";

fn token(prefix: &str) -> String {
    format!(
        "{}-{}",
        prefix,
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    )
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

fn run_with_env(args: &[&str], iso: &Path, extra_env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

fn run_at(args: &[&str], iso: &Path, now: &str) -> Output {
    run_with_env(args, iso, &[("SKILLS_MANAGER_TEST_NOW", now)])
}

fn run_owned_at(args: &[String], iso: &Path, now: &str) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_at(&refs, iso, now)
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

    let pdf_skill_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
    write_hub_skill(
        &iso,
        "pdf-tools",
        pdf_skill_md,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    let control_token = token("SYNC-CONTROL");
    let control_md =
        format!("---\nname: control-skill\ndescription: 同步对照\n---\n\n{control_token}\n");
    write_hub_skill(&iso, "control-skill", &control_md, &[]);

    let codex_skills = iso.join("home/.codex/skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": codex_id,
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": { "pdf-tools": ["文档"] },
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

    Fixture {
        iso,
        _temp: temp,
    }
}

fn migrate(iso: &Path) {
    let preview_output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm_output = confirm::write(|| run(
        &["migration-confirm", "--preview-id", preview_id, "--json"],
        iso,
    ));
    let confirm = json_stdout(&confirm_output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

/// 只检查 PATH 项中是否存在这个文件，绝不执行它。
fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

fn plaintext_parts(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut parts = Vec::new();
    for (path, entry) in full_snapshot(root, &[]) {
        let SnapEntry::File(bytes) = entry else {
            continue;
        };
        parts.push((format!("{path}#object"), bytes.clone()));
        if bytes.starts_with(b"PK") {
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
    }
    parts
}

struct CopyFixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn copy_fixture() -> CopyFixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let pdf_skill_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
    write_hub_skill(
        &iso,
        "pdf-tools",
        pdf_skill_md,
        &[
            ("scripts/run.txt", PDF_RUN_TXT),
            ("docs/a/b.md", "嵌套文档\n"),
        ],
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink("docs/a/b.md", iso.join("hub/pdf-tools/link.md")).unwrap();
    write_hub_skill(
        &iso,
        "note-taker",
        "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n",
        &[],
    );

    let codex_skills = iso.join("home/.codex/skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": codex_id,
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    CopyFixture { iso, _temp: temp }
}

fn general_revision(iso: &Path, skill: &str) -> String {
    let output = run(&["library-show", skill, "--json"], iso);
    let show = json_stdout(&output, "library-show");
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")["versions"]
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

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

fn create_draft(iso: &Path, revision: &str) -> Value {
    let output = run(&["draft-create", "--from", revision, "--json"], iso);
    json_stdout(&output, "draft-create")
}

fn draft_dir_names(iso: &Path) -> std::collections::BTreeSet<String> {
    let root = iso.join("data/drafts");
    if !root.exists() {
        return std::collections::BTreeSet::new();
    }
    fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect()
}

fn json_ids(value: &Value, key: &str) -> std::collections::BTreeSet<String> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} 应为数组"))
        .iter()
        .map(|item| item["id"].as_str().expect("id").to_string())
        .collect()
}

fn revision_entry<'a>(show: &'a Value, revision: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .flat_map(|variant| variant["versions"].as_array().expect("versions").iter())
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("library-show 应包含修订 {revision}"))
}

#[test]
fn draft_copy_matches_any_revision_and_editing_it_leaves_revision_untouched() {
    let fix = copy_fixture();
    migrate(&fix.iso);

    // 迁移备份当前只把符号链接记入 manifest、不把链接本身放进备份；用公开的 library-add
    // 从仍含链接的旧中枢目录建立带符号链接的 pdf-tools 修订。若迁移日后保留链接，这会变成 duplicate，
    // 但 revision 仍是同一个内容寻址指纹。
    let hub_pdf = fix.iso.join("hub/pdf-tools").to_string_lossy().to_string();
    let add_output = confirm::write(|| run(
        &["library-add", &hub_pdf, "--skill", "pdf-tools", "--json"],
        &fix.iso,
    ));
    let added = json_stdout(&add_output, "library-add pdf-tools symlink");
    assert!(matches!(
        added["status"].as_str(),
        Some("added" | "duplicate")
    ));
    let pdf_revision = added["revision"]
        .as_str()
        .expect("pdf-tools symlink revision")
        .to_string();
    let note_revision = general_revision(&fix.iso, "note-taker");
    assert_ne!(pdf_revision, note_revision);

    let pdf_created = create_draft(&fix.iso, &pdf_revision);
    assert_eq!(pdf_created["fingerprint"], json!(pdf_revision));
    let pdf_draft = PathBuf::from(pdf_created["path"].as_str().expect("pdf draft path"));
    let pdf_revision_dir = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&pdf_revision));
    #[cfg(unix)]
    assert_eq!(
        fs::read_link(pdf_revision_dir.join("content/link.md")).unwrap(),
        PathBuf::from("docs/a/b.md"),
        "带链接修订中的 link.md 应仍是相对符号链接"
    );
    assert_eq!(
        full_snapshot(&pdf_draft, &[]),
        full_snapshot(&pdf_revision_dir.join("content"), &[]),
        "pdf-tools 草稿应与源修订内容逐字节一致（含符号链接）"
    );

    let note_created = create_draft(&fix.iso, &note_revision);
    assert_eq!(note_created["fingerprint"], json!(note_revision));
    let note_draft = PathBuf::from(note_created["path"].as_str().expect("note draft path"));
    let note_revision_dir = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&note_revision));
    assert_eq!(
        full_snapshot(&note_draft, &[]),
        full_snapshot(&note_revision_dir.join("content"), &[]),
        "note-taker 草稿应与源修订内容逐字节一致"
    );

    let pdf_revision_snapshot = full_snapshot(&pdf_revision_dir, &[]);
    let library_json_before = fs::read(fix.iso.join("data/library/library.json")).unwrap();

    let mut skill_md = fs::read_to_string(pdf_draft.join("SKILL.md")).unwrap();
    skill_md.push_str("\n草稿本地修改。\n");
    fs::write(pdf_draft.join("SKILL.md"), skill_md).unwrap();
    fs::write(pdf_draft.join("added.txt"), "草稿新增文件\n").unwrap();
    fs::remove_file(pdf_draft.join("scripts/run.txt")).unwrap();
    #[cfg(unix)]
    {
        fs::remove_file(pdf_draft.join("link.md")).unwrap();
        fs::write(pdf_draft.join("link.md"), "符号链接已替换为普通文件\n").unwrap();
    }

    assert_eq!(
        full_snapshot(&pdf_revision_dir, &[]),
        pdf_revision_snapshot,
        "编辑草稿不得改变源修订目录"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/library/library.json")).unwrap(),
        library_json_before,
        "编辑草稿不得改变资源库索引"
    );
    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show pdf-tools");
    let entry = show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .flat_map(|variant| variant["versions"].as_array().expect("versions").iter())
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .find(|entry| entry["revision"] == pdf_revision)
        .expect("pdf-tools 修订");
    assert_eq!(entry["integrity"], "ok");
    assert_eq!(entry["distributable"], true);
    assert_eq!(
        full_snapshot(&note_draft, &[]),
        full_snapshot(&note_revision_dir.join("content"), &[]),
        "编辑另一个草稿不得影响 note-taker 草稿与其修订的一致性"
    );

    allow_tampering(&fix.iso, &note_revision_dir.join("content/SKILL.md"));
    fs::write(
        note_revision_dir.join("content/SKILL.md"),
        "---\nname: note-taker\ndescription: 笔记\n---\n\n# Tampered\n",
    )
    .unwrap();
    let before = draft_dir_names(&fix.iso);
    let refused = run(
        &["draft-create", "--from", &note_revision, "--json"],
        &fix.iso,
    );
    assert_eq!(refused.status.code(), Some(1), "被篡改修订创建草稿应退出 1");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("完整性"), "stderr 应提到完整性：{stderr}");
    assert_eq!(
        draft_dir_names(&fix.iso),
        before,
        "拒绝创建草稿时不得新增 drafts 目录"
    );
}

#[test]
fn external_folder_imports_as_draft_and_promotes_after_verification() {
    let fix = copy_fixture();
    migrate(&fix.iso);

    let source = fix.iso.join("inbox/mac-helper");
    fs::create_dir_all(source.join("notes")).unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: mac-helper\ndescription: Mac 助手\nversion: \"0.3.0\"\n---\n\n# Mac Helper\n",
    )
    .unwrap();
    fs::write(source.join("notes/x.md"), "外部笔记\n").unwrap();
    let source_snapshot = full_snapshot(&source, &[]);
    let source_arg = source.to_string_lossy().to_string();
    let source_absolute = std::path::absolute(&source)
        .unwrap()
        .to_string_lossy()
        .to_string();

    let import_output = run(&["draft-import", &source_arg, "--json"], &fix.iso);
    let imported = json_stdout(&import_output, "draft-import mac-helper");
    let draft_id = imported["id"].as_str().expect("draft id").to_string();
    assert_eq!(draft_id.len(), 12);
    assert!(draft_id
        .chars()
        .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()));
    let draft_path = PathBuf::from(imported["path"].as_str().expect("draft path"));
    assert_eq!(
        draft_path,
        fix.iso.join("data/drafts").join(&draft_id).join("content")
    );
    let draft_fingerprint = imported["fingerprint"]
        .as_str()
        .expect("draft fingerprint")
        .to_string();
    assert_eq!(
        imported["source"],
        json!({"kind":"folder","folder":source_absolute})
    );
    assert_eq!(
        full_snapshot(&draft_path, &[]),
        source_snapshot,
        "外部草稿内容应与源文件夹一致"
    );

    let pending_output = run(
        &["draft-verify", &draft_id, "--target", "cursor", "--json"],
        &fix.iso,
    );
    let pending = json_stdout(&pending_output, "draft-verify cursor pending");
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["recorded"], false);
    let steps = pending["steps"].as_array().expect("manual steps");
    assert!(
        steps.iter().any(|step| step
            .as_str()
            .is_some_and(|step| step.contains(&format!("draft-verify {draft_id}")))),
        "人工步骤应包含 draft-verify {draft_id}：{steps:?}"
    );

    let manual_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--note".to_string(),
        "外部导入".to_string(),
        "--json".to_string(),
    ];
    let manual_output = run_owned(&manual_args, &fix.iso);
    let manual = json_stdout(&manual_output, "draft-verify cursor manual");
    assert_eq!(manual["status"], "passed");
    assert_eq!(manual["recorded"], true);
    assert_eq!(manual["method"], "manual");
    assert_eq!(manual["revision"], json!(draft_fingerprint));

    let promote_output = confirm::write(|| run(&["draft-promote", &draft_id, "--json"], &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote mac-helper");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["skill"], "mac-helper");
    assert_eq!(promoted["variant"], "general");
    assert_eq!(promoted["targets"], json!([]));
    assert_eq!(promoted["version"], "0.3.0");
    assert_eq!(promoted["newSkill"], true);
    let promoted_revision = promoted["revision"]
        .as_str()
        .expect("promoted revision")
        .to_string();
    assert_eq!(promoted_revision, draft_fingerprint);

    let show_output = run(&["library-show", "mac-helper", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show mac-helper");
    let general = show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体");
    assert_eq!(general["targets"], json!([]));
    let entry = revision_entry(&show, &promoted_revision);
    let origins = entry["origins"].as_array().expect("origins");
    assert_eq!(origins.len(), 1);
    assert_eq!(origins[0]["folder"], json!(source_absolute));
    assert!(
        origins[0].get("derivedFrom").is_none(),
        "外部导入不应有 derivedFrom：{origins:?}"
    );
    let verifications = entry["verifications"].as_array().expect("verifications");
    assert!(verifications.iter().any(|record| {
        record["target"] == "cursor" && record["status"] == "passed" && record["method"] == "manual"
    }));
    assert_eq!(
        full_snapshot(&source, &[]),
        source_snapshot,
        "导入、验证与入库不得改变外部源文件夹"
    );

    let collision = fix.iso.join("inbox/pdf-alt");
    fs::create_dir_all(&collision).unwrap();
    fs::write(
        collision.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 替代\nversion: \"1.2.1\"\n---\n\n不同正文。\n",
    )
    .unwrap();
    let collision_arg = collision.to_string_lossy().to_string();
    let import_output = run(&["draft-import", &collision_arg, "--json"], &fix.iso);
    let collision_import = json_stdout(&import_output, "draft-import pdf-alt");
    let collision_id = collision_import["id"]
        .as_str()
        .expect("collision id")
        .to_string();
    let verify_args = vec![
        "draft-verify".to_string(),
        collision_id.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = run_owned(&verify_args, &fix.iso);
    let verified = json_stdout(&verify_output, "draft-verify pdf-alt");
    assert_eq!(verified["status"], "passed");

    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let refused = run(&["draft-promote", &collision_id, "--json"], &fix.iso);
    assert_eq!(refused.status.code(), Some(1), "同名无 --skill 应退出 1");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("同名"), "stderr 应说明同名：{stderr}");
    assert!(
        stderr.contains("--skill"),
        "stderr 应提示 --skill：{stderr}"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "同名拒绝后资源库（含验证记录）应逐字节不变"
    );

    let promote_args = vec![
        "draft-promote".to_string(),
        collision_id.clone(),
        "--skill".to_string(),
        "pdf-tools".to_string(),
        "--json".to_string(),
    ];
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let collision_promoted = json_stdout(&promote_output, "draft-promote pdf-alt");
    assert_eq!(collision_promoted["status"], "added");
    assert_eq!(collision_promoted["skill"], "pdf-tools");
    assert_eq!(collision_promoted["variant"], "general");

    let drafts_before = draft_dir_names(&fix.iso);
    let outside = fix.iso.parent().unwrap().join("outside-helper");
    fs::create_dir_all(&outside).unwrap();
    fs::write(
        outside.join("SKILL.md"),
        "---\nname: outside-helper\ndescription: 隔离外\n---\n",
    )
    .unwrap();
    let outside_arg = outside.to_string_lossy().to_string();
    let outside_output = run(&["draft-import", &outside_arg, "--json"], &fix.iso);
    assert_eq!(outside_output.status.code(), Some(1), "隔离外导入应退出 1");

    let no_manifest = fix.iso.join("inbox/no-manifest");
    fs::create_dir_all(&no_manifest).unwrap();
    fs::write(no_manifest.join("notes.txt"), "没有清单\n").unwrap();
    let no_manifest_arg = no_manifest.to_string_lossy().to_string();
    let no_manifest_output = run(&["draft-import", &no_manifest_arg, "--json"], &fix.iso);
    assert_eq!(
        no_manifest_output.status.code(),
        Some(1),
        "无清单导入应退出 1"
    );
    assert_eq!(
        draft_dir_names(&fix.iso),
        drafts_before,
        "失败的 draft-import 不得新增 drafts 目录"
    );
}

fn copy_dir_recursive(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let path = entry.unwrap().path();
        let target = destination.join(path.file_name().unwrap());
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(&path).unwrap(), &target).unwrap();
        } else if meta.is_dir() {
            copy_dir_recursive(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

fn empty_isolation() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    (temp, iso)
}

fn pending_tuples(entry: &Value) -> Vec<(String, String, bool)> {
    entry["pendingTargets"]
        .as_array()
        .expect("pendingTargets")
        .iter()
        .map(|target| {
            (
                target["target"].as_str().expect("target").to_string(),
                target["targetName"]
                    .as_str()
                    .expect("targetName")
                    .to_string(),
                target["targetConfigured"]
                    .as_bool()
                    .expect("targetConfigured"),
            )
        })
        .collect()
}

fn distributable_targets(entry: &Value) -> Vec<String> {
    entry["distributableTo"]
        .as_array()
        .expect("distributableTo")
        .iter()
        .map(|target| target.as_str().expect("target").to_string())
        .collect()
}

struct McpSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start_at(iso: &Path, now: &str) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env("SKILLS_MANAGER_TEST_NOW", now)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 MCP 失败");
        let stdin = child.stdin.take().expect("MCP stdin");
        let stdout = BufReader::new(child.stdout.take().expect("MCP stdout"));
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        session.call(json!({
            "jsonrpc":"2.0",
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-drafts-test","version":"0"}}
        }));
        session
    }

    fn call(&mut self, mut request: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        request["jsonrpc"] = json!("2.0");
        request["id"] = json!(id);
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.call(json!({
            "method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }))
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn mcp_result_json(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 文本结果");
    serde_json::from_str(text).expect("MCP 文本应为 JSON")
}

fn verify_manual_passed(iso: &Path, draft_id: &str, target: &str) -> Value {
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
    assert_eq!(verified["status"], json!("passed"));
    verified
}

fn verify_library_manual(iso: &Path, revision: &str, target: &str, result: &str) -> Value {
    let args = vec![
        "library-verify".to_string(),
        revision.to_string(),
        "--target".to_string(),
        target.to_string(),
        "--manual".to_string(),
        result.to_string(),
        "--json".to_string(),
    ];
    let output = confirm::write(|| run_owned(&args, iso));
    let verified = json_stdout(&output, "library-verify manual");
    assert_eq!(verified["status"], json!(result));
    verified
}

fn promote_variant_args(draft_id: &str, variant: &str, targets: &[&str]) -> Vec<String> {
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
    args
}

fn assert_zero_write_promote_refusal(
    iso: &Path,
    args: &[String],
    needle: &str,
    library_before: &BTreeMap<String, SnapEntry>,
) {
    let output = run_owned(args, iso);
    assert_eq!(output.status.code(), Some(1), "draft-promote 应退出 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(needle), "stderr 应包含 {needle}：{stderr}");
    assert_eq!(
        full_snapshot(&iso.join("data/library"), &[]),
        *library_before,
        "拒绝入库时资源库不得变化"
    );
}

#[test]
fn promotion_requires_at_least_one_passed_target_and_explains_why() {
    let fix = copy_fixture();
    migrate(&fix.iso);

    let source = fix.iso.join("inbox/broken-skill");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: broken-skill\n---\n\n# Broken\n",
    )
    .unwrap();
    let source_arg = source.to_string_lossy().to_string();
    let import_output = run(&["draft-import", &source_arg, "--json"], &fix.iso);
    let imported = json_stdout(&import_output, "draft-import broken-skill");
    let draft_id = imported["id"].as_str().unwrap().to_string();
    let draft_path = PathBuf::from(imported["path"].as_str().unwrap());
    let draft_json = draft_path.parent().unwrap().join("draft.json");

    let show_output = run(&["draft-show", &draft_id, "--json"], &fix.iso);
    let show = json_stdout(&show_output, "draft-show initial");
    assert_eq!(show["promotable"], false);
    assert_eq!(
        show["blockers"],
        json!(["尚未验证任何目标，请先运行 draft-verify"])
    );
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let draft_json_before = fs::read(&draft_json).unwrap();
    let refused = run(&["draft-promote", &draft_id, "--json"], &fix.iso);
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("尚未验证任何目标"), "{stderr}");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before
    );
    assert_eq!(
        fs::read(&draft_json).unwrap(),
        draft_json_before,
        "入库拒绝不得改写 draft.json"
    );

    let verify_output = run(
        &["draft-verify", &draft_id, "--target", "codex", "--json"],
        &fix.iso,
    );
    let verified = json_stdout(&verify_output, "draft-verify codex broken");
    assert_eq!(verified["status"], "failed");
    assert_eq!(verified["structure"]["ok"], false);
    assert_eq!(verified["load"]["status"], "skipped");

    let cursor_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "failed".to_string(),
        "--note".to_string(),
        "无法触发".to_string(),
        "--json".to_string(),
    ];
    let cursor_output = run_owned(&cursor_args, &fix.iso);
    assert_eq!(
        json_stdout(&cursor_output, "draft-verify cursor failed")["status"],
        json!("failed")
    );

    let show_output = run(&["draft-show", &draft_id, "--json"], &fix.iso);
    let show = json_stdout(&show_output, "draft-show failed records");
    assert_eq!(show["promotable"], false);
    let blockers = show["blockers"].as_array().expect("blockers");
    let codex_blocker = blockers
        .iter()
        .filter_map(|item| item.as_str())
        .find(|item| item.contains("（codex）"))
        .expect("codex blocker");
    assert!(codex_blocker.contains("未通过"), "{codex_blocker}");
    assert!(
        codex_blocker.contains("缺少 description"),
        "{codex_blocker}"
    );
    let cursor_blocker = blockers
        .iter()
        .filter_map(|item| item.as_str())
        .find(|item| item.contains("（cursor）"))
        .expect("cursor blocker");
    assert!(cursor_blocker.contains("未通过"), "{cursor_blocker}");
    assert!(cursor_blocker.contains("无法触发"), "{cursor_blocker}");
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let refused = run(&["draft-promote", &draft_id, "--json"], &fix.iso);
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("草稿未通过任何目标验证"), "{stderr}");
    assert!(stderr.contains("缺少 description"), "{stderr}");
    assert!(stderr.contains("无法触发"), "{stderr}");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before
    );

    // 结构失败会按既有 #10 语义直接 failed/skipped，不可能在同一指纹上得到
    // claudeCode 的 unverified；先修正 description，再在空 PATH 下验证 claudeCode。
    fs::write(
        draft_path.join("SKILL.md"),
        "---\nname: broken-skill\ndescription: 修复后的说明\n---\n\n# Broken\n",
    )
    .unwrap();
    let empty_path = fix.iso.join("empty-path");
    fs::create_dir_all(&empty_path).unwrap();
    let empty_path_text = empty_path.to_string_lossy().to_string();
    let claude_output = run_with_env(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "claudeCode",
            "--json",
        ],
        &fix.iso,
        &[("PATH", &empty_path_text)],
    );
    let claude = json_stdout(&claude_output, "draft-verify claudeCode missing");
    assert_eq!(claude["status"], "unverified");

    let show_output = run(&["draft-show", &draft_id, "--json"], &fix.iso);
    let show = json_stdout(&show_output, "draft-show unverified");
    assert_eq!(show["promotable"], false);
    let blockers = show["blockers"].as_array().expect("blockers");
    let claude_blocker = blockers
        .iter()
        .filter_map(|item| item.as_str())
        .find(|item| item.contains("（claudeCode）"))
        .expect("claudeCode blocker");
    assert!(claude_blocker.contains("未验证"), "{claude_blocker}");

    fs::write(
        draft_path.join("SKILL.md"),
        "---\nname: broken-skill\ndescription: 修复后的说明\n---\n\n# Broken\n再次编辑。\n",
    )
    .unwrap();
    let show_output = run(&["draft-show", &draft_id, "--json"], &fix.iso);
    let show = json_stdout(&show_output, "draft-show all stale");
    assert_eq!(show["promotable"], false);
    let verifications = show["verifications"].as_array().expect("verifications");
    assert_eq!(verifications.len(), 3);
    assert!(
        verifications.iter().all(|record| record["stale"] == true),
        "三条记录都应过期：{verifications:?}"
    );
    let blockers = show["blockers"].as_array().expect("blockers");
    assert_eq!(blockers.len(), 3);
    assert!(
        blockers.iter().all(|blocker| blocker
            .as_str()
            .is_some_and(|text| text.contains("需要重新验证"))),
        "全部 blocker 应要求重新验证：{blockers:?}"
    );
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let draft_json_before = fs::read(&draft_json).unwrap();
    let refused = run(&["draft-promote", &draft_id, "--json"], &fix.iso);
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before
    );
    assert_eq!(fs::read(&draft_json).unwrap(), draft_json_before);

    let pass_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let pass_output = run_owned(&pass_args, &fix.iso);
    assert_eq!(
        json_stdout(&pass_output, "draft-verify cursor passed")["status"],
        json!("passed")
    );
    let show_output = run(&["draft-show", &draft_id, "--json"], &fix.iso);
    let show = json_stdout(&show_output, "draft-show promotable");
    assert_eq!(show["promotable"], true);
    assert_eq!(show["blockers"], json!([]));

    let mut skill_md = fs::read_to_string(draft_path.join("SKILL.md")).unwrap();
    skill_md.push_str("通过后的再次编辑。\n");
    fs::write(draft_path.join("SKILL.md"), skill_md).unwrap();
    let show_output = run(&["draft-show", &draft_id, "--json"], &fix.iso);
    let show = json_stdout(&show_output, "draft-show stale after pass");
    assert_eq!(show["promotable"], false);
    let cursor = show["verifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["target"] == "cursor")
        .expect("cursor record");
    assert_eq!(cursor["stale"], true);
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let draft_json_before = fs::read(&draft_json).unwrap();
    let refused = run(&["draft-promote", &draft_id, "--json"], &fix.iso);
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before
    );
    assert_eq!(fs::read(&draft_json).unwrap(), draft_json_before);

    let pass_output = run_owned(&pass_args, &fix.iso);
    assert_eq!(
        json_stdout(&pass_output, "draft-verify cursor passed again")["status"],
        json!("passed")
    );
    let promote_output = confirm::write(|| run(&["draft-promote", &draft_id, "--json"], &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote fixed draft");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["skill"], "broken-skill");
}

#[test]
fn dedicated_variants_target_one_or_more_harnesses_and_general_has_none() {
    let fix = copy_fixture();
    migrate(&fix.iso);
    let pdf_revision = general_revision(&fix.iso, "pdf-tools");

    let skills_path = fix.iso.join("home/mytool/skills");
    let skills_path_text = skills_path.to_string_lossy().to_string();
    let add_agent_output = confirm::write(|| run(
        &[
            "add-agent",
            "custom",
            "--name",
            "MyTool",
            "--path",
            &skills_path_text,
            "--json",
        ],
        &fix.iso,
    ));
    let add_agent = json_stdout(&add_agent_output, "add-agent custom");
    let custom_id = add_agent["id"].as_str().expect("custom id").to_string();

    let draft_a = create_draft(&fix.iso, &pdf_revision);
    let a_id = draft_a["id"].as_str().unwrap().to_string();
    let a_path = PathBuf::from(draft_a["path"].as_str().unwrap());
    let mut a_skill = fs::read_to_string(a_path.join("SKILL.md")).unwrap();
    a_skill.push_str("\nA 专用变体内容。\n");
    fs::write(a_path.join("SKILL.md"), a_skill).unwrap();
    verify_manual_passed(&fix.iso, &a_id, "cursor");
    verify_manual_passed(&fix.iso, &a_id, &custom_id);

    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    assert_zero_write_promote_refusal(
        &fix.iso,
        &promote_variant_args(&a_id, "general", &["codex"]),
        "通用变体",
        &library_before,
    );
    assert_zero_write_promote_refusal(
        &fix.iso,
        &promote_variant_args(&a_id, "brand-new", &[]),
        "至少",
        &library_before,
    );
    assert_zero_write_promote_refusal(
        &fix.iso,
        &promote_variant_args(&a_id, "claude-only", &["claudeCode"]),
        "均未通过",
        &library_before,
    );
    assert_zero_write_promote_refusal(
        &fix.iso,
        &promote_variant_args(&a_id, "x", &["nosuch"]),
        "未知的验证目标",
        &library_before,
    );

    let promote_a = confirm::write(|| run_owned(
        &promote_variant_args(&a_id, "desk", &["trae", "cursor", &custom_id, "cursor"]),
        &fix.iso,
    ));
    let promoted_a = json_stdout(&promote_a, "draft-promote A desk");
    assert_eq!(promoted_a["status"], json!("added"));
    let expected_targets = json!(["cursor", format!("custom:{custom_id}"), "trae"]);
    assert_eq!(promoted_a["targets"], expected_targets);
    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show desk after A");
    let desk = show["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["name"] == "desk")
        .expect("desk variant");
    assert_eq!(desk["targets"], expected_targets);

    let draft_b = create_draft(&fix.iso, &pdf_revision);
    let b_id = draft_b["id"].as_str().unwrap().to_string();
    let b_path = PathBuf::from(draft_b["path"].as_str().unwrap());
    let mut b_skill = fs::read_to_string(b_path.join("SKILL.md")).unwrap();
    b_skill.push_str("\nB 专用变体内容。\n");
    fs::write(b_path.join("SKILL.md"), b_skill).unwrap();
    verify_manual_passed(&fix.iso, &b_id, "cursor");
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    assert_zero_write_promote_refusal(
        &fix.iso,
        &promote_variant_args(&b_id, "desk", &["cursor"]),
        "--target 必须完全相同",
        &library_before,
    );
    let canonical_custom = format!("custom:{custom_id}");
    let promote_b = confirm::write(|| run_owned(
        &promote_variant_args(&b_id, "desk", &[&canonical_custom, "trae", "cursor"]),
        &fix.iso,
    ));
    let promoted_b = json_stdout(&promote_b, "draft-promote B desk");
    assert_eq!(promoted_b["status"], json!("added"));
    assert_eq!(promoted_b["targets"], expected_targets);

    let draft_c = create_draft(&fix.iso, &pdf_revision);
    let c_id = draft_c["id"].as_str().unwrap().to_string();
    let c_path = PathBuf::from(draft_c["path"].as_str().unwrap());
    let mut c_skill = fs::read_to_string(c_path.join("SKILL.md")).unwrap();
    c_skill.push_str("\nC 专用变体内容。\n");
    fs::write(c_path.join("SKILL.md"), c_skill).unwrap();
    verify_manual_passed(&fix.iso, &c_id, "trae");
    let promote_c = confirm::write(|| run_owned(&promote_variant_args(&c_id, "desk", &[]), &fix.iso));
    let promoted_c = json_stdout(&promote_c, "draft-promote C desk");
    assert_eq!(promoted_c["status"], json!("added"));
    assert_eq!(promoted_c["targets"], expected_targets);

    // --target 不带 --variant 时作用于来源修订的默认专用变体。
    let desk_revision = promoted_a["revision"].as_str().unwrap().to_string();
    let draft_e = create_draft(&fix.iso, &desk_revision);
    let e_id = draft_e["id"].as_str().unwrap().to_string();
    let e_path = PathBuf::from(draft_e["path"].as_str().unwrap());
    let mut e_skill = fs::read_to_string(e_path.join("SKILL.md")).unwrap();
    e_skill.push_str("\nE 默认变体目标内容。\n");
    fs::write(e_path.join("SKILL.md"), e_skill).unwrap();
    verify_manual_passed(&fix.iso, &e_id, "cursor");
    let promote_e_args = vec![
        "draft-promote".to_string(),
        e_id.clone(),
        "--target".to_string(),
        "trae".to_string(),
        "--target".to_string(),
        canonical_custom.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--json".to_string(),
    ];
    let promote_e = confirm::write(|| run_owned(&promote_e_args, &fix.iso));
    let promoted_e = json_stdout(&promote_e, "draft-promote E default desk");
    assert_eq!(promoted_e["status"], json!("added"));
    assert_eq!(promoted_e["variant"], json!("desk"));
    assert_eq!(promoted_e["targets"], expected_targets);
    let draft_d = create_draft(&fix.iso, &pdf_revision);
    let d_id = draft_d["id"].as_str().unwrap().to_string();
    let d_path = PathBuf::from(draft_d["path"].as_str().unwrap());
    let mut d_skill = fs::read_to_string(d_path.join("SKILL.md")).unwrap();
    d_skill.push_str("\nD 通用变体内容。\n");
    fs::write(d_path.join("SKILL.md"), d_skill).unwrap();
    verify_manual_passed(&fix.iso, &d_id, "cursor");
    let promote_d = confirm::write(|| run_owned(&promote_variant_args(&d_id, "general", &[]), &fix.iso));
    let promoted_d = json_stdout(&promote_d, "draft-promote D general");
    assert_eq!(promoted_d["status"], json!("added"));
    assert_eq!(promoted_d["targets"], json!([]));

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show final");
    let desk = show["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["name"] == "desk")
        .expect("desk variant");
    assert_eq!(desk["targets"], expected_targets);
    let general = show["variants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general variant");
    assert_eq!(general["targets"], json!([]));
}

#[test]
fn mcp_list_drafts_matches_cli_and_never_cleans_or_writes() {
    let fix = copy_fixture();
    migrate(&fix.iso);
    let t0 = "2026-01-01T00:00:00Z";
    let revision = general_revision(&fix.iso, "pdf-tools");

    let create_args = vec![
        "draft-create".to_string(),
        "--from".to_string(),
        revision,
        "--json".to_string(),
    ];
    let create_output = run_owned_at(&create_args, &fix.iso, t0);
    json_stdout(&create_output, "draft-create T0");
    let folder = fix.iso.join("inbox/mcp-draft");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("SKILL.md"),
        "---\nname: mcp-draft\ndescription: MCP 草稿\n---\n\n内容。\n",
    )
    .unwrap();
    let import_args = vec![
        "draft-import".to_string(),
        folder.to_string_lossy().to_string(),
        "--json".to_string(),
    ];
    let import_output = run_owned_at(&import_args, &fix.iso, t0);
    json_stdout(&import_output, "draft-import T0");

    let t1 = "2026-01-02T00:00:00Z";
    let mut mcp = McpSession::start_at(&fix.iso, t1);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let draft_tools: Vec<&str> = tool_names
        .iter()
        .copied()
        .filter(|name| name.contains("draft"))
        .collect();
    assert_eq!(
        draft_tools,
        vec![
            "list_drafts",
            "create_draft",
            "import_draft",
            "get_draft",
            "read_draft_file",
            "write_draft_file",
            "delete_draft_file",
            "verify_draft",
            "promote_draft"
        ],
        "MCP 只能有列出与隔离草稿工具：{tool_names:?}"
    );
    confirm::assert_gated(&tools, "promote_draft");
    let response = mcp.call_tool("list_drafts", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_list = mcp_result_json(&response);
    drop(mcp);
    let cli_output = run_at(&["draft-list", "--json"], &fix.iso, t1);
    let cli_list = json_stdout(&cli_output, "draft-list T+1d");
    assert_eq!(
        mcp_list["drafts"], cli_list["drafts"],
        "MCP 草稿条目应与 CLI 完全一致"
    );

    let warning_time = "2026-01-07T12:00:00Z";
    let before_warning_snapshot = full_snapshot(&fix.iso.join("data/drafts"), &[]);
    let mut mcp = McpSession::start_at(&fix.iso, warning_time);
    let response = mcp.call_tool("list_drafts", json!({}));
    let warning_list = mcp_result_json(&response);
    drop(mcp);
    let warning_items = warning_list["drafts"].as_array().expect("drafts");
    assert_eq!(warning_items.len(), 2);
    assert!(
        warning_items
            .iter()
            .all(|item| item["expiringSoon"] == json!(true)),
        "警告窗口内两项都应 expiringSoon：{warning_items:?}"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/drafts"), &[]),
        before_warning_snapshot,
        "MCP 列表不得写 warnedAt 或其他内容"
    );

    let expired_time = "2026-01-09T00:00:00Z";
    let before_expired_snapshot = full_snapshot(&fix.iso.join("data/drafts"), &[]);
    let mut mcp = McpSession::start_at(&fix.iso, expired_time);
    let response = mcp.call_tool("list_drafts", json!({}));
    let expired_list = mcp_result_json(&response);
    drop(mcp);
    assert_eq!(
        expired_list["drafts"].as_array().expect("drafts").len(),
        2,
        "MCP 不得清理过期草稿"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/drafts"), &[]),
        before_expired_snapshot,
        "MCP 列表不得删除任何草稿"
    );
}

#[test]
fn new_revision_needs_reverification_while_old_revision_stays_distributable() {
    let fix = copy_fixture();
    migrate(&fix.iso);
    let original_revision = general_revision(&fix.iso, "pdf-tools");

    let draft_a = create_draft(&fix.iso, &original_revision);
    let draft_a_id = draft_a["id"].as_str().unwrap().to_string();
    let draft_a_path = PathBuf::from(draft_a["path"].as_str().unwrap());
    let mut skill_md = fs::read_to_string(draft_a_path.join("SKILL.md")).unwrap();
    skill_md.push_str("\n第一版专用变体内容。\n");
    fs::write(draft_a_path.join("SKILL.md"), &skill_md).unwrap();
    verify_manual_passed(&fix.iso, &draft_a_id, "cursor");
    let promote_args = promote_variant_args(&draft_a_id, "desk", &["cursor", "trae"]);
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let promoted_a = json_stdout(&promote_output, "draft-promote A desk");
    let revision_one = promoted_a["revision"].as_str().unwrap().to_string();
    assert_eq!(promoted_a["version"], json!("1.2.0"));
    verify_library_manual(&fix.iso, &revision_one, "trae", "passed");

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show R1 before new revision");
    let revision_one_entry = revision_entry(&show, &revision_one).clone();
    let revision_one_verifications = revision_one_entry["verifications"].clone();
    assert_eq!(
        distributable_targets(&revision_one_entry),
        vec!["cursor".to_string(), "trae".to_string()]
    );

    let draft_b = create_draft(&fix.iso, &revision_one);
    let draft_b_id = draft_b["id"].as_str().unwrap().to_string();
    let draft_b_path = PathBuf::from(draft_b["path"].as_str().unwrap());
    let mut skill_md = fs::read_to_string(draft_b_path.join("SKILL.md")).unwrap();
    assert!(skill_md.contains("version: \"1.2.0\""));
    skill_md = skill_md.replace("version: \"1.2.0\"", "version: \"1.3.0\"");
    skill_md.push_str("第二版内容。\n");
    fs::write(draft_b_path.join("SKILL.md"), &skill_md).unwrap();
    verify_manual_passed(&fix.iso, &draft_b_id, "cursor");
    skill_md.push_str("验证后又变化。\n");
    fs::write(draft_b_path.join("SKILL.md"), &skill_md).unwrap();

    let library_before_refusal = full_snapshot(&fix.iso.join("data/library"), &[]);
    let refused = run(&["draft-promote", &draft_b_id, "--json"], &fix.iso);
    assert_eq!(refused.status.code(), Some(1), "过期验证应拒绝入库");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("需要重新验证"),
        "拒绝原因应说明需要重新验证：{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before_refusal,
        "过期验证拒绝不得写入资源库"
    );

    verify_manual_passed(&fix.iso, &draft_b_id, "trae");
    let promote_output = confirm::write(|| run(&["draft-promote", &draft_b_id, "--json"], &fix.iso));
    let promoted_b = json_stdout(&promote_output, "draft-promote B default variant");
    let revision_two = promoted_b["revision"].as_str().unwrap().to_string();
    assert_eq!(promoted_b["variant"], json!("desk"));
    assert_eq!(promoted_b["version"], json!("1.3.0"));

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show after R2");
    let desk = show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "desk")
        .expect("desk variant");
    let versions: Vec<&str> = desk["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| version["version"].as_str().expect("version"))
        .collect();
    assert!(
        versions.contains(&"1.2.0"),
        "desk 应保留 1.2.0：{versions:?}"
    );
    assert!(
        versions.contains(&"1.3.0"),
        "desk 应包含 1.3.0：{versions:?}"
    );

    let revision_two_entry = revision_entry(&show, &revision_two);
    assert_eq!(
        distributable_targets(revision_two_entry),
        vec!["trae".to_string()]
    );
    let pending: Vec<String> = pending_tuples(revision_two_entry)
        .into_iter()
        .map(|(target, _, _)| target)
        .collect();
    assert_eq!(pending, vec!["cursor".to_string()]);
    let verification_targets: Vec<&str> = revision_two_entry["verifications"]
        .as_array()
        .expect("verifications")
        .iter()
        .map(|record| record["target"].as_str().expect("target"))
        .collect();
    assert_eq!(
        verification_targets,
        vec!["trae"],
        "过期 cursor 草稿记录不得转移到 R2"
    );

    let revision_one_after = revision_entry(&show, &revision_one);
    assert_eq!(
        revision_one_after["verifications"], revision_one_verifications,
        "R1 验证记录不得被新修订改变"
    );
    assert_eq!(
        distributable_targets(revision_one_after),
        vec!["cursor".to_string(), "trae".to_string()]
    );
    assert_eq!(revision_one_after["integrity"], json!("ok"));
    let original_before_add = revision_entry(&show, &original_revision).clone();

    let inbox = fix.iso.join("inbox/pdf-tools-next");
    fs::create_dir_all(&inbox).unwrap();
    fs::write(
        inbox.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.4.0\"\n---\n\n第七项路径的新内容。\n",
    )
    .unwrap();
    fs::write(inbox.join("notes.txt"), "library-add 新修订\n").unwrap();
    let inbox_text = inbox.to_string_lossy().to_string();
    let add_output = confirm::write(|| run(
        &["library-add", &inbox_text, "--skill", "pdf-tools", "--json"],
        &fix.iso,
    ));
    let added = json_stdout(&add_output, "library-add changed pdf-tools");
    assert_eq!(added["status"], json!("added"));
    assert_eq!(added["variant"], json!("general"));
    let revision_three = added["revision"].as_str().unwrap().to_string();

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show after library-add R3");
    let revision_three_entry = revision_entry(&show, &revision_three);
    assert_eq!(
        revision_three_entry["verifications"],
        json!([]),
        "library-add 新修订不应继承验证记录"
    );
    assert_eq!(
        distributable_targets(revision_three_entry),
        Vec::<String>::new()
    );
    let pending: Vec<String> = pending_tuples(revision_three_entry)
        .into_iter()
        .map(|(target, _, _)| target)
        .collect();
    assert_eq!(pending, vec!["codex".to_string()]);
    assert_eq!(
        revision_entry(&show, &original_revision),
        &original_before_add,
        "library-add 产生 R3 不得改变原通用修订"
    );
}

#[test]
fn promoted_revision_shows_pending_targets_and_accepts_supplementary_verification() {
    let fix = copy_fixture();
    migrate(&fix.iso);
    let pdf_revision = general_revision(&fix.iso, "pdf-tools");

    let skills_path = fix.iso.join("home/mytool/skills");
    let skills_path_text = skills_path.to_string_lossy().to_string();
    let add_agent_output = confirm::write(|| run(
        &[
            "add-agent",
            "custom",
            "--name",
            "MyTool",
            "--path",
            &skills_path_text,
            "--json",
        ],
        &fix.iso,
    ));
    let custom_id = json_stdout(&add_agent_output, "add-agent custom")["id"]
        .as_str()
        .expect("custom id")
        .to_string();
    let custom_target = format!("custom:{custom_id}");

    let draft = create_draft(&fix.iso, &pdf_revision);
    let draft_id = draft["id"].as_str().unwrap().to_string();
    let draft_path = PathBuf::from(draft["path"].as_str().unwrap());
    let mut skill_md = fs::read_to_string(draft_path.join("SKILL.md")).unwrap();
    skill_md.push_str("\n跨机器补验内容。\n");
    fs::write(draft_path.join("SKILL.md"), skill_md).unwrap();
    verify_manual_passed(&fix.iso, &draft_id, "cursor");
    let promote_args = promote_variant_args(
        &draft_id,
        "desk",
        &["cursor", "trae", "opencode", &custom_id],
    );
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote desk pending");
    let revision = promoted["revision"].as_str().unwrap().to_string();

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "A library-show initial pending");
    let entry = revision_entry(&show, &revision);
    assert_eq!(
        pending_tuples(entry),
        vec![
            (custom_target.clone(), "MyTool".to_string(), true),
            ("opencode".to_string(), "OpenCode".to_string(), true),
            ("trae".to_string(), "Trae".to_string(), true),
        ]
    );
    let general_entry = revision_entry(&show, &pdf_revision);
    assert_eq!(
        pending_tuples(general_entry),
        vec![
            ("codex".to_string(), "Codex".to_string(), true),
            (custom_target.clone(), "MyTool".to_string(), true),
        ]
    );
    let human_output = run(&["library-show", "pdf-tools"], &fix.iso);
    assert!(
        String::from_utf8_lossy(&human_output.stdout).contains("待补验："),
        "人类可读输出应包含待补验：{}",
        String::from_utf8_lossy(&human_output.stdout)
    );

    let verify_args = vec![
        "library-verify".to_string(),
        revision.clone(),
        "--target".to_string(),
        "trae".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    assert_eq!(
        json_stdout(&verify_output, "A library-verify trae")["status"],
        json!("passed")
    );
    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "A library-show after trae");
    assert!(
        !pending_tuples(revision_entry(&show, &revision))
            .iter()
            .any(|(target, _, _)| target == "trae"),
        "trae 补验后不应再待补验"
    );

    // 模拟第二台电脑：不实现真实同步，只复制整个 data/library 到另一个隔离根；
    // 后面再只复制 verifications.json 回来，模拟验证结果随资源库同步。
    let (_temp_b, iso_b) = empty_isolation();
    let list_output = run(&["library-list", "--json"], &iso_b);
    assert_eq!(
        json_stdout(&list_output, "B initial library-list")["initialized"],
        json!(true)
    );
    let library_b = iso_b.join("data/library");
    fs::remove_dir_all(&library_b).unwrap();
    copy_dir_recursive(&fix.iso.join("data/library"), &library_b);

    let show_output = run(&["library-show", "pdf-tools", "--json"], &iso_b);
    let show_b = json_stdout(&show_output, "B library-show after copied library");
    let entry_b = revision_entry(&show_b, &revision);
    assert_eq!(
        pending_tuples(entry_b),
        vec![
            (custom_target.clone(), custom_target.clone(), false),
            ("opencode".to_string(), "OpenCode".to_string(), true),
        ]
    );
    let verifications = entry_b["verifications"].as_array().expect("verifications");
    for target in ["cursor", "trae"] {
        assert!(
            verifications
                .iter()
                .any(|record| { record["target"] == target && record["status"] == "passed" }),
            "B 应看到随资源库复制的 {target} passed 记录：{verifications:?}"
        );
    }

    let verify_args = vec![
        "library-verify".to_string(),
        revision.clone(),
        "--target".to_string(),
        "opencode".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &iso_b));
    assert_eq!(
        json_stdout(&verify_output, "B library-verify opencode")["status"],
        json!("passed")
    );
    let show_output = run(&["library-show", "pdf-tools", "--json"], &iso_b);
    let show_b = json_stdout(&show_output, "B library-show after opencode");
    assert_eq!(
        pending_tuples(revision_entry(&show_b, &revision)),
        vec![(custom_target.clone(), custom_target.clone(), false)]
    );

    fs::copy(
        iso_b.join("data/library/verifications.json"),
        fix.iso.join("data/library/verifications.json"),
    )
    .unwrap();
    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "A library-show after simulated sync back");
    let entry = revision_entry(&show, &revision);
    assert_eq!(
        pending_tuples(entry),
        vec![(custom_target.clone(), "MyTool".to_string(), true)]
    );
    assert!(
        entry["verifications"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| { record["target"] == "opencode" && record["status"] == "passed" }),
        "A 应看到同步回来的 opencode passed 记录"
    );

    let verify_args = vec![
        "library-verify".to_string(),
        revision.clone(),
        "--target".to_string(),
        custom_id.clone(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    assert_eq!(
        json_stdout(&verify_output, "A library-verify custom")["status"],
        json!("passed")
    );
    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "A library-show final");
    assert_eq!(pending_tuples(revision_entry(&show, &revision)), Vec::new());
}

#[test]
fn revision_is_not_distributable_to_targets_that_failed_verification() {
    let fix = copy_fixture();
    migrate(&fix.iso);
    let pdf_revision = general_revision(&fix.iso, "pdf-tools");

    let draft = create_draft(&fix.iso, &pdf_revision);
    let draft_id = draft["id"].as_str().unwrap().to_string();
    let draft_path = PathBuf::from(draft["path"].as_str().unwrap());
    let mut skill_md = fs::read_to_string(draft_path.join("SKILL.md")).unwrap();
    skill_md.push_str("\n失败保护内容。\n");
    fs::write(draft_path.join("SKILL.md"), skill_md).unwrap();
    verify_manual_passed(&fix.iso, &draft_id, "cursor");
    let verify_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        "trae".to_string(),
        "--manual".to_string(),
        "failed".to_string(),
        "--note".to_string(),
        "不识别".to_string(),
        "--json".to_string(),
    ];
    let verify_output = run_owned(&verify_args, &fix.iso);
    assert_eq!(
        json_stdout(&verify_output, "draft-verify trae failed")["status"],
        json!("failed")
    );
    let promote_args = promote_variant_args(&draft_id, "desk", &["cursor", "trae"]);
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote distribution guard");
    let revision = promoted["revision"].as_str().unwrap().to_string();

    let library_verify_manual = |iso: &Path, target: &str, result: &str| {
        let verify_args = vec![
            "library-verify".to_string(),
            revision.clone(),
            "--target".to_string(),
            target.to_string(),
            "--manual".to_string(),
            result.to_string(),
            "--json".to_string(),
        ];
        let output = confirm::write(|| run_owned(&verify_args, iso));
        assert_eq!(
            json_stdout(&output, "library-verify manual")["status"],
            json!(result)
        );
    };
    let show_entry = |iso: &Path| {
        let output = run(&["library-show", "pdf-tools", "--json"], iso);
        let show = json_stdout(&output, "library-show distribution guard");
        revision_entry(&show, &revision).clone()
    };

    let entry = show_entry(&fix.iso);
    assert_eq!(distributable_targets(&entry), vec!["cursor".to_string()]);
    assert!(
        entry["verifications"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| { record["target"] == "trae" && record["status"] == "failed" }),
        "trae failed 记录应可见：{}",
        entry["verifications"]
    );
    assert_eq!(pending_tuples(&entry), Vec::new(), "failed 不应待补验");
    let output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show general distribution guard");
    assert_eq!(
        distributable_targets(revision_entry(&show, &pdf_revision)),
        Vec::<String>::new(),
        "无 passed 记录的通用修订不可分发到任何目标"
    );

    library_verify_manual(&fix.iso, "trae", "passed");
    assert_eq!(
        distributable_targets(&show_entry(&fix.iso)),
        vec!["cursor".to_string(), "trae".to_string()]
    );
    library_verify_manual(&fix.iso, "cursor", "failed");
    assert_eq!(
        distributable_targets(&show_entry(&fix.iso)),
        vec!["trae".to_string()]
    );

    let content_file = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&revision))
        .join("content/SKILL.md");
    allow_tampering(&fix.iso, &content_file);
    fs::write(&content_file, b"tampered\n").unwrap();
    let entry = show_entry(&fix.iso);
    assert_eq!(entry["distributable"], json!(false));
    assert_eq!(distributable_targets(&entry), Vec::<String>::new());

    let human_output = run(&["library-show", "pdf-tools"], &fix.iso);
    assert!(
        String::from_utf8_lossy(&human_output.stdout).contains("可分发到："),
        "人类可读输出应包含可分发到：{}",
        String::from_utf8_lossy(&human_output.stdout)
    );
}

#[test]
fn drafts_expire_after_seven_days_with_prior_notice_and_cleanup_keeps_promoted_revisions() {
    const T0: &str = "2026-01-01T00:00:00Z";
    const T0_PLUS_3D: &str = "2026-01-04T00:00:00Z";
    const T0_PLUS_3D2H: &str = "2026-01-04T02:00:00Z";
    const T0_PLUS_5D: &str = "2026-01-06T00:00:00Z";
    const T0_PLUS_6D1H: &str = "2026-01-07T01:00:00Z";
    const T0_PLUS_7D1M: &str = "2026-01-08T00:01:00Z";
    const T0_PLUS_9D1H: &str = "2026-01-10T01:00:00Z";
    const T0_PLUS_11D: &str = "2026-01-12T00:00:00Z";

    let fix = copy_fixture();
    migrate(&fix.iso);
    let pdf_revision = general_revision(&fix.iso, "pdf-tools");
    let note_revision = general_revision(&fix.iso, "note-taker");

    let create_a = run_at(
        &["draft-create", "--from", &pdf_revision, "--json"],
        &fix.iso,
        T0,
    );
    let draft_a = json_stdout(&create_a, "draft-create A");
    let a_id = draft_a["id"].as_str().unwrap().to_string();
    let a_path = PathBuf::from(draft_a["path"].as_str().unwrap());
    let mut a_skill = fs::read_to_string(a_path.join("SKILL.md")).unwrap();
    a_skill.push_str("\n过期清理后仍应保留的已入库内容。\n");
    fs::write(a_path.join("SKILL.md"), a_skill).unwrap();
    let verify_a_args = vec![
        "draft-verify".to_string(),
        a_id.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_a = run_owned_at(&verify_a_args, &fix.iso, T0);
    assert_eq!(
        json_stdout(&verify_a, "draft-verify A")["status"],
        json!("passed")
    );
    let promote_a = confirm::write(|| run_at(&["draft-promote", &a_id, "--json"], &fix.iso, T0));
    let promoted_a = json_stdout(&promote_a, "draft-promote A");
    assert_eq!(promoted_a["status"], json!("added"));
    let promoted_revision = promoted_a["revision"].as_str().unwrap().to_string();
    assert_ne!(promoted_revision, pdf_revision);

    let inbox = fix.iso.join("inbox/imported-expiry");
    fs::create_dir_all(&inbox).unwrap();
    fs::write(
        inbox.join("SKILL.md"),
        "---\nname: imported-expiry\ndescription: 过期导入\n---\n\n# Imported\n",
    )
    .unwrap();
    let inbox_arg = inbox.to_string_lossy().to_string();
    let import_b = run_at(&["draft-import", &inbox_arg, "--json"], &fix.iso, T0);
    let draft_b = json_stdout(&import_b, "draft-import B");
    let b_id = draft_b["id"].as_str().unwrap().to_string();

    // C 比 D 晚两小时创建：否则第 6 步提醒 D 的 sweep 也会把 C 一并提醒，
    // 无法构造“已过期但从未提醒”的情形。
    let create_c = run_at(
        &["draft-create", "--from", &note_revision, "--json"],
        &fix.iso,
        T0_PLUS_3D2H,
    );
    let c_id = json_stdout(&create_c, "draft-create C")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let create_d = run_at(
        &["draft-create", "--from", &pdf_revision, "--json"],
        &fix.iso,
        T0_PLUS_3D,
    );
    let d_id = json_stdout(&create_d, "draft-create D")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let draft_root = fix.iso.join("data/drafts");
    let all_ids: std::collections::BTreeSet<_> =
        [&a_id, &b_id, &c_id, &d_id].into_iter().cloned().collect();

    let list_output = run_at(&["draft-list", "--json"], &fix.iso, T0_PLUS_5D);
    let list = json_stdout(&list_output, "draft-list T+5d");
    assert_eq!(json_ids(&list, "drafts"), all_ids, "T+5d 应仍有四个草稿");
    assert!(
        list["drafts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|draft| draft["expiringSoon"] == false),
        "T+5d 不应进入提醒窗口：{list}"
    );
    assert_eq!(list["notices"], json!([]));
    assert_eq!(list["cleaned"], json!([]));

    let list_output = run_at(&["draft-list", "--json"], &fix.iso, T0_PLUS_6D1H);
    let list = json_stdout(&list_output, "draft-list T+6d1h");
    assert_eq!(
        json_ids(&list, "notices"),
        [&a_id, &b_id].into_iter().cloned().collect(),
        "T+6d1h 只应提醒 A/B"
    );
    assert!(
        list["notices"].as_array().unwrap().iter().all(|notice| {
            notice["message"]
                .as_str()
                .is_some_and(|message| message.contains("将于") && message.contains("自动清理"))
        }),
        "提醒消息应说明自动清理：{}",
        list["notices"]
    );
    assert_eq!(list["cleaned"], json!([]));
    assert!(draft_root.join(&a_id).is_dir());
    assert!(draft_root.join(&b_id).is_dir());

    let library_snapshot = full_snapshot(&fix.iso.join("data/library"), &[]);

    let list_output = run_at(&["draft-list", "--json"], &fix.iso, T0_PLUS_7D1M);
    let list = json_stdout(&list_output, "draft-list T+7d1m");
    assert_eq!(
        json_ids(&list, "cleaned"),
        [&a_id, &b_id].into_iter().cloned().collect(),
        "过期且此前已提醒的 A/B 应被清理"
    );
    assert!(!draft_root.join(&a_id).exists());
    assert!(!draft_root.join(&b_id).exists());
    assert!(draft_root.join(&c_id).is_dir());
    assert!(draft_root.join(&d_id).is_dir());
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_snapshot,
        "草稿清理不得改变已入库资源库"
    );
    let show_output = run_at(
        &["library-show", "pdf-tools", "--json"],
        &fix.iso,
        T0_PLUS_7D1M,
    );
    let show = json_stdout(&show_output, "library-show after cleanup");
    let promoted_entry = revision_entry(&show, &promoted_revision);
    assert_eq!(promoted_entry["integrity"], "ok");
    assert_eq!(promoted_entry["distributable"], true);
    assert!(promoted_entry["verifications"]
        .as_array()
        .unwrap()
        .iter()
        .any(|record| {
            record["target"] == "cursor"
                && record["status"] == "passed"
                && record["method"] == "manual"
        }));
    let original_entry = revision_entry(&show, &pdf_revision);
    assert_eq!(original_entry["integrity"], "ok");
    assert_eq!(original_entry["distributable"], true);

    let verify_d_args = vec![
        "draft-verify".to_string(),
        d_id.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_d = run_owned_at(&verify_d_args, &fix.iso, T0_PLUS_9D1H);
    assert!(
        verify_d.status.success(),
        "draft-verify D 应成功：{}",
        String::from_utf8_lossy(&verify_d.stderr)
    );
    serde_json::from_str::<Value>(&String::from_utf8_lossy(&verify_d.stdout))
        .expect("draft-verify stdout 应为 JSON");
    let stderr = String::from_utf8_lossy(&verify_d.stderr);
    assert!(stderr.contains(&d_id), "stderr 应包含 D id：{stderr}");
    assert!(
        stderr.contains("自动清理"),
        "stderr 应提示自动清理：{stderr}"
    );

    let first_output = run_at(&["draft-list", "--json"], &fix.iso, T0_PLUS_11D);
    let first = json_stdout(&first_output, "draft-list first T+11d");
    assert_eq!(
        json_ids(&first, "notices"),
        [c_id.clone()].into_iter().collect()
    );
    assert_eq!(
        json_ids(&first, "cleaned"),
        [d_id.clone()].into_iter().collect()
    );
    assert!(draft_root.join(&c_id).is_dir(), "首次过期只提醒，不删除 C");
    assert!(!draft_root.join(&d_id).exists(), "D 已被提醒过，应删除");

    let second_output = run_at(&["draft-list", "--json"], &fix.iso, T0_PLUS_11D);
    let second = json_stdout(&second_output, "draft-list second T+11d");
    assert_eq!(
        json_ids(&second, "cleaned"),
        [c_id.clone()].into_iter().collect()
    );
    assert!(!draft_root.join(&c_id).exists());
    assert!(
        !draft_root.join(&a_id).exists() && !draft_root.join(&b_id).exists(),
        "data/drafts 不得残留 A/B"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_snapshot,
        "全部草稿清理后资源库仍应逐字节不变"
    );
}

#[test]
fn draft_from_revision_verified_for_claude_code_promotes_as_dedicated_variant() {
    let fix = fixture();
    migrate(&fix.iso);

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show_before = json_stdout(&show_output, "library-show pdf-tools");
    let general = show_before["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体");
    let base_entry = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .next()
        .expect("general 修订");
    let base_revision = base_entry["revision"]
        .as_str()
        .expect("revision")
        .to_string();
    let base_snapshot = base_entry.clone();
    let hex = base_revision
        .strip_prefix("sha256:")
        .expect("sha256 修订指纹");
    let revision_dir = fix.iso.join("data/library/revisions").join(hex);
    let revision_snapshot_before = full_snapshot(&revision_dir, &[]);

    let create_output = run(
        &["draft-create", "--from", &base_revision, "--json"],
        &fix.iso,
    );
    let created = json_stdout(&create_output, "draft-create");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    assert_eq!(draft_id.len(), 12, "草稿 id 应为 12 位");
    assert!(
        draft_id
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase()),
        "草稿 id 应为小写十六进制：{draft_id}"
    );
    let expected_content = fix.iso.join("data/drafts").join(&draft_id).join("content");
    assert_eq!(
        PathBuf::from(created["path"].as_str().expect("draft path")),
        expected_content,
        "草稿内容路径"
    );
    assert_eq!(created["fingerprint"], json!(base_revision));

    let draft_token = token("DRAFT-TOKEN");
    let skill_md_path = expected_content.join("SKILL.md");
    let mut skill_md = fs::read_to_string(&skill_md_path).unwrap();
    skill_md.push_str(&format!("\n{draft_token}\n"));
    fs::write(&skill_md_path, skill_md).unwrap();

    let verify_output = run(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "claudeCode",
            "--json",
        ],
        &fix.iso,
    );
    let verified = json_stdout(&verify_output, "draft-verify claudeCode");
    let draft_revision = verified["revision"]
        .as_str()
        .expect("draft verification revision")
        .to_string();
    if on_path("claude") {
        assert_eq!(verified["status"], "passed");
        assert_eq!(verified["load"]["status"], "recognized");
        assert_eq!(verified["method"], "automatic");
        assert_ne!(draft_revision, base_revision);
    } else {
        assert_eq!(verified["status"], "unverified");
        let promote_args = vec![
            "draft-promote".to_string(),
            draft_id.clone(),
            "--variant".to_string(),
            "claude-code".to_string(),
            "--target".to_string(),
            "claudeCode".to_string(),
            "--json".to_string(),
        ];
        let refused = run_owned(&promote_args, &fix.iso);
        assert_eq!(
            refused.status.code(),
            Some(1),
            "未验证草稿入库应退出 1：{}",
            String::from_utf8_lossy(&refused.stderr)
        );
        eprintln!("T4 未验证：本机没有 claude");
        return;
    }

    let promote_args = vec![
        "draft-promote".to_string(),
        draft_id.clone(),
        "--variant".to_string(),
        "claude-code".to_string(),
        "--target".to_string(),
        "claudeCode".to_string(),
        "--json".to_string(),
    ];
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["skill"], "pdf-tools");
    assert_eq!(promoted["variant"], "claude-code");
    assert_eq!(promoted["targets"], json!(["claudeCode"]));
    assert_eq!(promoted["version"], "1.2.0");
    let promoted_revision = promoted["revision"]
        .as_str()
        .expect("promoted revision")
        .to_string();
    assert_eq!(promoted_revision, draft_revision);
    assert_ne!(promoted_revision, base_revision);

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show_after = json_stdout(&show_output, "library-show pdf-tools 入库后");
    let dedicated = show_after["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "claude-code")
        .expect("claude-code 专用变体");
    assert_eq!(dedicated["targets"], json!(["claudeCode"]));
    let promoted_entry = dedicated["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .find(|entry| entry["revision"] == promoted_revision)
        .expect("专用变体应含入库修订");
    assert_eq!(promoted_entry["integrity"], "ok");
    let verifications = promoted_entry["verifications"]
        .as_array()
        .expect("入库修订 verifications");
    assert!(verifications
        .iter()
        .any(|record| { record["target"] == "claudeCode" && record["status"] == "passed" }));
    let origins = promoted_entry["origins"].as_array().expect("origins");
    assert!(
        origins
            .iter()
            .any(|origin| origin["derivedFrom"] == base_revision),
        "入库来源应记录 derivedFrom={base_revision}：{origins:?}"
    );

    let general_after = show_after["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体仍在");
    let base_after = general_after["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .find(|entry| entry["revision"] == base_revision)
        .expect("原修订仍在 general");
    for key in [
        "importedAt",
        "origins",
        "integrity",
        "distributable",
        "verifications",
    ] {
        assert_eq!(
            base_after[key], base_snapshot[key],
            "原修订字段 {key} 不应变化"
        );
    }
    assert_eq!(
        full_snapshot(&revision_dir, &[]),
        revision_snapshot_before,
        "原修订目录应逐字节不变"
    );

    // 负责人决定：资源库初始化后旧版同步停用（#3、#26）
    let remote = fix.iso.join("remote");
    let remote_before = full_snapshot(&remote, &[]);
    let library_before_sync = full_snapshot(&fix.iso.join("data/library"), &[]);
    let sync_output = run(&["sync"], &fix.iso);
    assert!(
        !sync_output.status.success(),
        "资源库初始化后旧版 sync 应非零退出"
    );
    let stderr = String::from_utf8_lossy(&sync_output.stderr);
    assert!(
        stderr.contains("旧版同步已停用"),
        "stderr 应说明旧版同步已停用：{stderr}"
    );
    assert!(
        stderr.contains("library-sync"),
        "stderr 应指向新版 library-sync：{stderr}"
    );
    assert_eq!(
        full_snapshot(&remote, &[]),
        remote_before,
        "被拒绝的旧版 sync 不得改变远端目录"
    );
    assert!(
        !remote.exists(),
        "本夹具原本不存在的远端目录仍不得存在"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before_sync,
        "被拒绝的旧版 sync 不得改写资源库"
    );

    let library_parts = plaintext_parts(&fix.iso.join("data/library"));
    // 令牌是本次入库内容的一部分，必然存在于新修订；此外不应作为草稿残留另存。
    let token_locations: Vec<&str> = library_parts
        .iter()
        .filter(|(_, bytes)| bytes_contain(bytes, draft_token.as_bytes()))
        .map(|(path, _)| path.as_str())
        .collect();
    let promoted_hex = promoted_revision
        .strip_prefix("sha256:")
        .expect("入库修订指纹");
    let promoted_content = format!("revisions/{promoted_hex}/content/SKILL.md#object");
    assert_eq!(
        token_locations,
        vec![promoted_content.as_str()],
        "草稿令牌只能作为已入库修订内容出现，不应另存到资源库其他文件"
    );
    for (path, _) in full_snapshot(&fix.iso.join("data/library"), &[]) {
        assert!(
            !path.contains("drafts"),
            "data/library 内不应有 drafts 路径：{path}"
        );
    }
}

/// 改自资源库修订的内容，来源要写明改自哪个修订，不能显示成“来源未知”。
#[test]
fn a_promoted_copy_names_the_revision_it_came_from() {
    let fix = fixture();
    migrate(&fix.iso);
    let show = json_stdout(
        &run(&["library-show", "pdf-tools", "--json"], &fix.iso),
        "library-show pdf-tools",
    );
    let base = show["variants"][0]["versions"][0]["revisions"][0]["revision"]
        .as_str()
        .expect("base revision")
        .to_string();
    let draft = json_stdout(
        &confirm::write(|| run(&["draft-create", "--from", &base, "--json"], &fix.iso)),
        "draft-create",
    );
    let id = draft["id"].as_str().expect("draft id").to_string();
    fs::write(
        Path::new(draft["path"].as_str().expect("draft path")).join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF\nversion: \"9.0.0\"\n---\n\n改过。\n",
    )
    .unwrap();
    let verify = [
        "draft-verify", &id, "--target", "cursor", "--manual", "passed", "--json",
    ];
    json_stdout(&run(&verify, &fix.iso), "draft-verify");
    json_stdout(
        &confirm::write(|| run(&["draft-promote", &id, "--json"], &fix.iso)),
        "draft-promote",
    );

    let text = String::from_utf8(run(&["library-show", "pdf-tools"], &fix.iso).stdout).unwrap();

    let short = &base.trim_start_matches("sha256:")[..12];
    assert!(text.contains(&format!("改自修订 {short}")), "{text}");
    assert!(!text.contains("来源未知"), "{text}");
}

/// 预览在影子副本上重算指纹：草稿里的链接不能被悄悄丢掉，否则会误报「验证后内容已变化」。
/// macOS/Linux 原样入库；Windows 不支持把链接写进资源库，要如实说明是链接的问题。
#[test]
fn draft_with_links_is_previewed_with_the_same_content_that_was_verified() {
    let (_temp, iso) = empty_isolation();
    let source = iso.join("inbox/linked");
    fs::create_dir_all(source.join("docs")).unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: linked\ndescription: 含链接\nversion: \"1.0.0\"\n---\n\n正文。\n",
    )
    .unwrap();
    fs::write(source.join("docs/real.md"), "真实文档\n").unwrap();
    // 首次运行初始化空资源库。
    json_stdout(&run(&["library-list", "--json"], &iso), "library-list");
    let output = run(&["draft-import", &source.to_string_lossy(), "--json"], &iso);
    let draft = json_stdout(&output, "draft-import");
    let draft_id = draft["id"].as_str().unwrap();
    let content = PathBuf::from(draft["path"].as_str().unwrap());

    let outside = iso.join("elsewhere");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "目录外内容\n").unwrap();
    #[cfg(unix)]
    let links = {
        let absolute = outside.join("secret.txt").to_string_lossy().to_string();
        let links = [
            ("docs/alias.md", "real.md".to_string()),
            ("docs/dangling.md", "missing.md".to_string()),
            ("folder", "docs".to_string()),
            ("outside-abs.md", absolute),
            (
                "outside-rel.md",
                "../../../../elsewhere/secret.txt".to_string(),
            ),
        ];
        for (path, target) in &links {
            std::os::unix::fs::symlink(target, content.join(path)).unwrap();
        }
        links
    };
    #[cfg(windows)]
    {
        let link = content.join("folder");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &outside])
            .output()
            .unwrap();
        assert!(output.status.success(), "建立目录联接失败");
    }

    let verified = verify_manual_passed(&iso, draft_id, "cursor");
    let show = json_stdout(
        &run(&["draft-show", draft_id, "--json"], &iso),
        "draft-show",
    );
    assert_eq!(show["promotable"], true, "{show}");
    assert_eq!(show["fingerprint"], verified["revision"]);
    let before = full_snapshot(&iso, &[]);
    let args = ["draft-promote", draft_id, "--json"];
    let preview = run(&args, &iso);
    assert_eq!(full_snapshot(&iso, &[]), before, "预览不得改动任何内容");

    #[cfg(unix)]
    {
        json_stdout(&preview, "draft-promote 预览");
        let code = confirm::code_of(&preview);
        let output = run(&confirm::with_code(&args, &code), &iso);
        let promoted = json_stdout(&output, "draft-promote 执行");
        assert_eq!(promoted["revision"], verified["revision"]);
        let revision = iso
            .join("data/library/revisions")
            .join(revision_hex(promoted["revision"].as_str().unwrap()))
            .join("content");
        for (path, target) in &links {
            let stored = fs::read_link(revision.join(path)).unwrap();
            assert_eq!(stored.to_string_lossy(), target.as_str(), "{path}");
        }
    }
    #[cfg(windows)]
    {
        assert_eq!(preview.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&preview.stderr);
        assert!(stderr.contains("符号链接：folder"), "stderr：{stderr}");
        assert!(!stderr.contains("需要重新验证"), "stderr：{stderr}");
    }
    assert_eq!(
        fs::read_to_string(outside.join("secret.txt")).unwrap(),
        "目录外内容\n"
    );

    // 正文目录本身被换成链接：影子执行不跟过去，仍然拒绝。
    let moved = iso.join("moved-content");
    fs::rename(&content, &moved).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, &content).unwrap();
    #[cfg(windows)]
    assert!(Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([&content, &moved])
        .output()
        .unwrap()
        .status
        .success());
    let before = full_snapshot(&iso, &[]);
    let refused = run(&args, &iso);
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("草稿内容缺失"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&iso, &[]), before);
}
