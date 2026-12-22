//! P2：迁移修订保留技能内符号链接；越界链接只记录目标、绝不跟随复制；缺链接的旧备份不得复用。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#![cfg(unix)]

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const LINKED_SKILL_MD: &str =
    "---\nname: linked-skill\ndescription: 链接技能\nversion: \"1.0.0\"\n---\n\n正文。\n";
const GUIDE_BYTES: &str = "guide-bytes\n";
const ESCAPING_SKILL_MD: &str = "---\nname: escaping-skill\ndescription: 越界链接\n---\n";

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
fn full_snapshot(root: &Path) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, SnapEntry>) {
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
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if meta.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, out);
            } else if meta.is_file() {
                out.insert(rel, SnapEntry::File(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

fn run(args: &[&str], iso: &Path) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT");
    command.entry_output().expect("启动程序失败")
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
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

struct IsoFixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn empty_fixture() -> IsoFixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    IsoFixture { iso, _temp: temp }
}

fn write_linked_skill(skill_dir: &Path) {
    fs::create_dir_all(skill_dir.join("docs")).unwrap();
    fs::write(skill_dir.join("SKILL.md"), LINKED_SKILL_MD).unwrap();
    fs::write(skill_dir.join("docs/guide.md"), GUIDE_BYTES).unwrap();
    symlink("docs/guide.md", skill_dir.join("guide-link")).unwrap();
    symlink("docs", skill_dir.join("docs-alias")).unwrap();
}

fn linked_fixture() -> IsoFixture {
    let fixture = empty_fixture();
    write_linked_skill(&fixture.iso.join("hub/linked-skill"));
    fs::write(fixture.iso.join("data/state.json"), "{}").unwrap();
    fixture
}

fn linked_expected_revision() -> String {
    spec_fingerprint(&[
        ("SKILL.md", LINKED_SKILL_MD.as_bytes()),
        ("docs/guide.md", GUIDE_BYTES.as_bytes()),
        ("docs-alias", b"link:docs"),
        ("guide-link", b"link:docs/guide.md"),
    ])
}

fn migration_preview(iso: &Path) -> Value {
    let output = run(&["migration-preview", "--json"], iso);
    json_stdout(&output, "migration-preview")
}

fn confirm_migration(iso: &Path, preview_id: &str) -> Value {
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
    json_stdout(&output, "migration-confirm")
}

fn library_show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn only_revision(detail: &Value) -> &Value {
    let revisions = detail["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("修订列表");
    assert_eq!(revisions.len(), 1, "应只有一个修订：{revisions:?}");
    &revisions[0]
}

fn assert_symlink(path: &Path, expected_target: &str) {
    let meta = fs::symlink_metadata(path).unwrap();
    assert!(
        meta.file_type().is_symlink(),
        "{} 应为符号链接",
        path.display()
    );
    assert_eq!(
        fs::read_link(path).unwrap().to_string_lossy(),
        expected_target,
        "{} 的链接目标",
        path.display()
    );
}

#[test]
fn migrated_revision_keeps_skill_internal_symlinks_and_rollback_restores_them() {
    let fixture = linked_fixture();
    let expected = linked_expected_revision();
    let before_hub = full_snapshot(&fixture.iso.join("hub"));

    let preview = migration_preview(&fixture.iso);
    let skill = preview["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .find(|item| item["legacyDir"] == "linked-skill")
        .expect("linked-skill 预览项");
    let preview_revision = skill["revision"].as_str().expect("预览修订");
    let preview_id = preview["previewId"].as_str().expect("previewId");

    let confirm = confirm_migration(&fixture.iso, preview_id);
    assert_eq!(confirm["status"], "migrated");

    let detail = library_show(&fixture.iso, "linked-skill");
    let revision = only_revision(&detail);
    assert_eq!(revision["integrity"], "ok");
    assert_eq!(revision["distributable"], true);
    assert_eq!(revision["revision"], preview_revision);
    assert_eq!(preview_revision, expected);

    let hex = preview_revision
        .strip_prefix("sha256:")
        .expect("sha256 前缀");
    let content = fixture
        .iso
        .join("data/library/revisions")
        .join(hex)
        .join("content");
    assert_symlink(&content.join("guide-link"), "docs/guide.md");
    assert_symlink(&content.join("docs-alias"), "docs");

    let other = empty_fixture();
    let inbox_skill = other.iso.join("inbox/linked-skill");
    write_linked_skill(&inbox_skill);
    let inbox_arg = inbox_skill.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &inbox_arg, "--json"], &other.iso));
    let added = json_stdout(&output, "library-add linked-skill");
    assert_eq!(added["status"], "added");
    assert_eq!(added["revision"], expected);

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fixture.iso));
    let rolled = json_stdout(&output, "migration-rollback");
    assert_eq!(rolled["status"], "rolledBack");
    assert_eq!(full_snapshot(&fixture.iso.join("hub")), before_hub);
}

#[test]
fn links_pointing_outside_the_skill_are_recorded_not_followed() {
    let fixture = empty_fixture();
    let secret_bytes = "secret-bytes\n";
    let outside_skill_bytes = "---\nname: outside-title\ndescription: 外部\n---\n";
    let outside = fixture.iso.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let secret_path = outside.join("secret.txt");
    let outside_manifest_path = outside.join("SKILL.md");
    fs::write(&secret_path, secret_bytes).unwrap();
    fs::write(&outside_manifest_path, outside_skill_bytes).unwrap();

    let escaping = fixture.iso.join("hub/escaping-skill");
    fs::create_dir_all(&escaping).unwrap();
    fs::write(escaping.join("SKILL.md"), ESCAPING_SKILL_MD).unwrap();
    symlink("../../outside/secret.txt", escaping.join("up-link")).unwrap();
    symlink(&secret_path, escaping.join("abs-link")).unwrap();
    symlink("../../outside", escaping.join("dir-link")).unwrap();

    let linked_manifest = fixture.iso.join("hub/linked-manifest");
    fs::create_dir_all(&linked_manifest).unwrap();
    symlink(&outside_manifest_path, linked_manifest.join("SKILL.md")).unwrap();

    let before_outside = full_snapshot(&outside);
    let before_hub = full_snapshot(&fixture.iso.join("hub"));

    let abs_target = secret_path.to_string_lossy().to_string();
    let abs_payload = format!("link:{abs_target}");
    let expected_entries: Vec<(&str, &[u8])> = vec![
        ("SKILL.md", ESCAPING_SKILL_MD.as_bytes()),
        ("abs-link", abs_payload.as_bytes()),
        ("dir-link", b"link:../../outside"),
        ("up-link", b"link:../../outside/secret.txt"),
    ];
    let expected = spec_fingerprint(&expected_entries);

    let preview = migration_preview(&fixture.iso);
    let skills = preview["skills"].as_array().expect("skills");
    assert!(
        skills.iter().all(|item| item["skill"] != "outside-title"),
        "不得跟随读取外部清单：{skills:?}"
    );
    let unrecognized = preview["unrecognized"].as_array().expect("unrecognized");
    assert!(
        unrecognized
            .iter()
            .any(|item| item["item"] == "hub/linked-manifest"),
        "linked-manifest 应列入 unrecognized：{unrecognized:?}"
    );
    let escaping_preview = skills
        .iter()
        .find(|item| item["legacyDir"] == "escaping-skill")
        .expect("escaping-skill 预览项");
    let preview_revision = escaping_preview["revision"].as_str().expect("预览修订");
    assert_eq!(preview_revision, expected);
    let preview_id = preview["previewId"].as_str().expect("previewId");

    let confirm = confirm_migration(&fixture.iso, preview_id);
    assert_eq!(confirm["status"], "migrated");

    let detail = library_show(&fixture.iso, "escaping-skill");
    let revision = only_revision(&detail);
    assert_eq!(revision["integrity"], "ok");
    assert_eq!(revision["distributable"], true);
    assert_eq!(revision["revision"], preview_revision);

    let hex = preview_revision
        .strip_prefix("sha256:")
        .expect("sha256 前缀");
    let content = fixture
        .iso
        .join("data/library/revisions")
        .join(hex)
        .join("content");
    assert_symlink(&content.join("up-link"), "../../outside/secret.txt");
    assert_symlink(&content.join("abs-link"), &abs_target);
    assert_symlink(&content.join("dir-link"), "../../outside");

    for (rel, entry) in full_snapshot(&fixture.iso.join("data")) {
        if let SnapEntry::File(bytes) = entry {
            assert_ne!(
                bytes,
                secret_bytes.as_bytes(),
                "data/{rel} 不得包含外部 secret 内容"
            );
            assert_ne!(
                bytes,
                outside_skill_bytes.as_bytes(),
                "data/{rel} 不得包含外部清单内容"
            );
        }
    }
    assert_eq!(full_snapshot(&outside), before_outside);

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fixture.iso));
    let rolled = json_stdout(&output, "migration-rollback");
    assert_eq!(rolled["status"], "rolledBack");
    assert_eq!(full_snapshot(&fixture.iso.join("hub")), before_hub);
}

#[test]
fn preview_does_not_reuse_a_backup_missing_skill_links() {
    let fixture = linked_fixture();
    let expected = linked_expected_revision();

    let first = migration_preview(&fixture.iso);
    let first_backup = first["backup"]["path"].as_str().expect("backup.path");
    let first_preview_id = first["previewId"].as_str().expect("previewId");
    let missing_link = PathBuf::from(first_backup).join("hub/linked-skill/guide-link");
    fs::remove_file(&missing_link).expect("删除备份内 guide-link");

    let second = migration_preview(&fixture.iso);
    let second_backup = second["backup"]["path"].as_str().expect("backup.path");
    let second_preview_id = second["previewId"].as_str().expect("previewId");
    assert_ne!(second_preview_id, first_preview_id);
    assert_ne!(second_backup, first_backup);
    let skill = second["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .find(|item| item["legacyDir"] == "linked-skill")
        .expect("linked-skill 预览项");
    assert_eq!(skill["revision"], expected);
}

const INNER_MD: &str =
    "---\nname: inner-manifest\ndescription: 内部清单链接\nversion: \"2.0.0\"\n---\n\n正文。\n";
const CHAINED_MD: &str =
    "---\nname: chained-manifest\ndescription: 链式内部链接\nversion: \"3.0.0\"\n---\n";

fn revision_content_path(iso: &Path, revision: &str) -> PathBuf {
    let hex = revision.strip_prefix("sha256:").expect("sha256 前缀");
    iso.join("data/library/revisions").join(hex).join("content")
}

#[test]
fn manifest_symlink_inside_the_skill_is_followed_and_migrated() {
    let fixture = empty_fixture();
    fs::write(fixture.iso.join("data/state.json"), "{}").unwrap();
    let outside = fixture.iso.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let outside_skill_bytes = "---\nname: outside-title\ndescription: 外部\n---\n";
    fs::write(outside.join("SKILL.md"), outside_skill_bytes).unwrap();

    let inner = fixture.iso.join("hub/inner-manifest");
    fs::create_dir_all(inner.join("docs")).unwrap();
    fs::write(inner.join("docs/SKILL.md"), INNER_MD).unwrap();
    symlink("docs/SKILL.md", inner.join("SKILL.md")).unwrap();

    let chained = fixture.iso.join("hub/chained-manifest");
    fs::create_dir_all(chained.join("real")).unwrap();
    fs::write(chained.join("real/SKILL.md"), CHAINED_MD).unwrap();
    symlink("real", chained.join("alias")).unwrap();
    symlink("alias/SKILL.md", chained.join("SKILL.md")).unwrap();

    let sneaky = fixture.iso.join("hub/sneaky-manifest");
    fs::create_dir_all(&sneaky).unwrap();
    symlink(&outside, sneaky.join("sub")).unwrap();
    symlink("sub/SKILL.md", sneaky.join("SKILL.md")).unwrap();

    let before_hub = full_snapshot(&fixture.iso.join("hub"));
    let before_outside = full_snapshot(&outside);

    let inner_expected = spec_fingerprint(&[
        ("SKILL.md", b"link:docs/SKILL.md"),
        ("docs/SKILL.md", INNER_MD.as_bytes()),
    ]);
    let chained_expected = spec_fingerprint(&[
        ("SKILL.md", b"link:alias/SKILL.md"),
        ("alias", b"link:real"),
        ("real/SKILL.md", CHAINED_MD.as_bytes()),
    ]);

    let preview = migration_preview(&fixture.iso);
    let skills = preview["skills"].as_array().expect("skills");
    let inner_preview = skills
        .iter()
        .find(|item| item["legacyDir"] == "inner-manifest")
        .expect("inner-manifest 预览项");
    assert_eq!(inner_preview["skill"], "inner-manifest");
    assert_eq!(inner_preview["version"], "2.0.0");
    assert_eq!(inner_preview["revision"], inner_expected);
    let chained_preview = skills
        .iter()
        .find(|item| item["legacyDir"] == "chained-manifest")
        .expect("chained-manifest 预览项");
    assert_eq!(chained_preview["skill"], "chained-manifest");
    assert_eq!(chained_preview["version"], "3.0.0");
    assert_eq!(chained_preview["revision"], chained_expected);
    assert!(
        skills.iter().all(|item| item["skill"] != "outside-title"),
        "不得跟随读取外部清单：{skills:?}"
    );
    let unrecognized = preview["unrecognized"].as_array().expect("unrecognized");
    assert!(
        unrecognized
            .iter()
            .any(|item| item["item"] == "hub/sneaky-manifest"),
        "sneaky-manifest 应列入 unrecognized：{unrecognized:?}"
    );
    assert!(
        unrecognized
            .iter()
            .all(|item| item["item"] != "hub/inner-manifest"),
        "inner-manifest 不应列入 unrecognized：{unrecognized:?}"
    );
    assert!(
        unrecognized
            .iter()
            .all(|item| item["item"] != "hub/chained-manifest"),
        "chained-manifest 不应列入 unrecognized：{unrecognized:?}"
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");

    let confirm = confirm_migration(&fixture.iso, preview_id);
    assert_eq!(confirm["status"], "migrated");

    let detail = library_show(&fixture.iso, "inner-manifest");
    let revision = only_revision(&detail);
    assert_eq!(revision["integrity"], "ok");
    assert_eq!(revision["distributable"], true);
    assert_eq!(revision["revision"], inner_expected);
    assert_symlink(
        &revision_content_path(&fixture.iso, &inner_expected).join("SKILL.md"),
        "docs/SKILL.md",
    );

    let detail = library_show(&fixture.iso, "chained-manifest");
    let revision = only_revision(&detail);
    assert_eq!(revision["integrity"], "ok");
    assert_eq!(revision["distributable"], true);
    assert_eq!(revision["revision"], chained_expected);
    let chained_content = revision_content_path(&fixture.iso, &chained_expected);
    assert_symlink(&chained_content.join("SKILL.md"), "alias/SKILL.md");
    assert_symlink(&chained_content.join("alias"), "real");

    let other = empty_fixture();
    let inbox_inner = other.iso.join("inbox/inner-manifest");
    fs::create_dir_all(inbox_inner.join("docs")).unwrap();
    fs::write(inbox_inner.join("docs/SKILL.md"), INNER_MD).unwrap();
    symlink("docs/SKILL.md", inbox_inner.join("SKILL.md")).unwrap();
    let inbox_arg = inbox_inner.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &inbox_arg, "--json"], &other.iso));
    let added = json_stdout(&output, "library-add inner-manifest");
    assert_eq!(added["status"], "added");
    assert_eq!(added["skill"], "inner-manifest");
    assert_eq!(added["revision"], inner_expected);

    for (rel, entry) in full_snapshot(&fixture.iso.join("data")) {
        if let SnapEntry::File(bytes) = entry {
            assert_ne!(
                bytes,
                outside_skill_bytes.as_bytes(),
                "data/{rel} 不得包含外部清单内容"
            );
        }
    }
    assert_eq!(full_snapshot(&outside), before_outside);

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fixture.iso));
    let rolled = json_stdout(&output, "migration-rollback");
    assert_eq!(rolled["status"], "rolledBack");
    assert_eq!(full_snapshot(&fixture.iso.join("hub")), before_hub);
}

#[test]
fn top_level_hub_symlink_is_listed_as_linked_skill_not_migrated() {
    let fixture = empty_fixture();
    fs::write(fixture.iso.join("data/state.json"), "{}").unwrap();
    let ext_skill = fixture.iso.join("elsewhere/ext-skill");
    fs::create_dir_all(&ext_skill).unwrap();
    fs::write(
        ext_skill.join("SKILL.md"),
        "---\nname: ext-skill\ndescription: 外部链接技能\n---\n",
    )
    .unwrap();
    symlink(&ext_skill, fixture.iso.join("hub/ext-skill")).unwrap();
    let plain = fixture.iso.join("hub/plain-skill");
    fs::create_dir_all(&plain).unwrap();
    fs::write(
        plain.join("SKILL.md"),
        "---\nname: plain-skill\ndescription: 普通\n---\n",
    )
    .unwrap();

    let before_hub = full_snapshot(&fixture.iso.join("hub"));
    let before_elsewhere = full_snapshot(&fixture.iso.join("elsewhere"));
    let ext_target = ext_skill.to_string_lossy().to_string();

    let preview = migration_preview(&fixture.iso);
    let skills = preview["skills"].as_array().expect("skills");
    assert!(
        skills
            .iter()
            .all(|item| item["legacyDir"] != "ext-skill" && item["skill"] != "ext-skill"),
        "ext-skill 不应作为技能迁移：{skills:?}"
    );
    assert!(
        skills.iter().any(|item| item["legacyDir"] == "plain-skill"),
        "plain-skill 应在预览中：{skills:?}"
    );
    let unrecognized = preview["unrecognized"].as_array().expect("unrecognized");
    let linked_items: Vec<&Value> = unrecognized
        .iter()
        .filter(|item| item["item"] == "hub/ext-skill")
        .collect();
    assert_eq!(
        linked_items.len(),
        1,
        "hub/ext-skill 应恰好出现一次：{unrecognized:?}"
    );
    let linked = linked_items[0];
    let expected_path = fixture
        .iso
        .join("hub/ext-skill")
        .to_string_lossy()
        .to_string();
    assert_eq!(linked["path"], expected_path);
    let reason = linked["reason"].as_str().expect("reason");
    assert!(
        reason.contains("链接技能，未迁移"),
        "reason 应说明未迁移：{reason}"
    );
    assert!(
        reason.contains(&ext_target),
        "reason 应含链接目标 {ext_target}：{reason}"
    );
    assert!(
        reason.contains("library-import"),
        "reason 应提示 library-import：{reason}"
    );

    let output = run(&["migration-preview"], &fixture.iso);
    assert!(
        output.status.success(),
        "人类输出 migration-preview 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let human = String::from_utf8_lossy(&output.stdout);
    assert!(
        human.contains("链接技能，未迁移"),
        "人类输出应包含未迁移原因：{human}"
    );

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = confirm_migration(&fixture.iso, preview_id);
    assert_eq!(confirm["status"], "migrated");

    let output = run(&["library-show", "ext-skill", "--json"], &fixture.iso);
    assert!(
        !output.status.success(),
        "library-show ext-skill 应失败：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let detail = library_show(&fixture.iso, "plain-skill");
    let revision = only_revision(&detail);
    assert_eq!(revision["integrity"], "ok");
    assert_eq!(
        full_snapshot(&fixture.iso.join("elsewhere")),
        before_elsewhere
    );
    assert_symlink(&fixture.iso.join("hub/ext-skill"), &ext_target);

    let output = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &fixture.iso));
    let rolled = json_stdout(&output, "migration-rollback");
    assert_eq!(rolled["status"], "rolledBack");
    assert_eq!(full_snapshot(&fixture.iso.join("hub")), before_hub);
}
