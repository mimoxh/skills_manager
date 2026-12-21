//! P8 第 2 项：Windows 旧技能内的安全链接复制成普通文件再迁移；越界、循环、失效的链接拒绝迁移且不动原件。
//!
//! 只通过真实程序调用；用目录联接造链接（不需要符号链接权限）。文件符号链接与相对目标由
//! `legacy_links` 的单元测试覆盖。

#![cfg(windows)]

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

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
const GUIDE: &str = "guide-bytes\n";
const SECRET: &str = "outside-secret-bytes\n";

fn skill_md(name: &str) -> String {
    format!("---\nname: {name}\ndescription: 合成技能\nversion: \"1.0.0\"\n---\n\n正文。\n")
}

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Link(String),
}

/// 不跟随链接的完整快照。
fn snapshot(root: &Path) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, SnapEntry>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Link(target));
            } else if meta.is_dir() {
                out.insert(rel, SnapEntry::Dir);
                walk(&path, root, out);
            } else {
                out.insert(rel, SnapEntry::File(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// 目录联接；mklink 只认反斜杠路径。
fn junction(target: &Path, link: &Path) {
    let native = |path: &Path| path.components().collect::<PathBuf>();
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(native(link))
        .arg(native(target))
        .output()
        .unwrap();
    assert!(output.status.success(), "创建目录联接失败：{output:?}");
    assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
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

fn run_json(args: &[&str], iso: &Path) -> Value {
    let output = run(args, iso);
    assert!(
        output.status.success(),
        "{args:?} 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{args:?} stdout 应为 JSON：{error}\n{}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

/// 按规格直接计算普通文件的修订指纹（不调用产品代码）。
fn plain_fingerprint(files: &[(&str, &[u8])]) -> String {
    let mut sorted = files.to_vec();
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

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let iso = temp.path().join("iso");
        for dir in ["data", "hub", "home"] {
            fs::create_dir_all(iso.join(dir)).unwrap();
        }
        fs::write(iso.join(MARKER), "").unwrap();
        fs::write(iso.join("data/state.json"), "{}").unwrap();
        Self { _temp: temp, iso }
    }

    fn hub(&self) -> PathBuf {
        self.iso.join("hub")
    }

    fn skill(&self, name: &str) -> PathBuf {
        let dir = self.hub().join(name);
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(dir.join("SKILL.md"), skill_md(name)).unwrap();
        fs::write(dir.join("docs/guide.md"), GUIDE).unwrap();
        dir
    }

    fn preview(&self) -> Value {
        run_json(&["migration-preview", "--json"], &self.iso)
    }

    fn confirm(&self, preview: &Value) {
        let id = preview["previewId"].as_str().expect("previewId");
        let outcome = confirm::write(|| {
            run_json(
                &["migration-confirm", "--preview-id", id, "--json"],
                &self.iso,
            )
        });
        assert_eq!(outcome["status"], "migrated", "{outcome}");
    }

    fn rollback(&self) -> Value {
        let outcome =
            confirm::write(|| run_json(&["migration-rollback", "--yes", "--json"], &self.iso));
        assert_eq!(outcome["status"], "rolledBack", "{outcome}");
        outcome
    }
}

fn preview_skill<'a>(preview: &'a Value, dir: &str) -> Option<&'a Value> {
    preview["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["legacyDir"] == dir)
}

fn refusal<'a>(preview: &'a Value, dir: &str) -> &'a str {
    let item = format!("hub/{dir}");
    preview["unrecognized"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["item"] == item.as_str())
        .unwrap_or_else(|| panic!("{item} 应列入 unrecognized：{preview}"))["reason"]
        .as_str()
        .unwrap()
}

#[test]
fn internal_links_migrate_as_plain_files_and_rollback_restores_the_links() {
    let fix = Fixture::new();
    let skill = fix.skill("linked-skill");
    junction(&skill.join("docs"), &skill.join("alias"));
    // 链式：链接指向另一个链接，仍留在技能内。
    junction(&skill.join("alias"), &skill.join("alias-2"));
    let before_hub = snapshot(&fix.hub());

    let preview = fix.preview();
    let item = preview_skill(&preview, "linked-skill").expect("linked-skill 应可迁移");
    let expected = plain_fingerprint(&[
        ("SKILL.md", skill_md("linked-skill").as_bytes()),
        ("alias/guide.md", GUIDE.as_bytes()),
        ("alias-2/guide.md", GUIDE.as_bytes()),
        ("docs/guide.md", GUIDE.as_bytes()),
    ]);
    assert_eq!(item["revision"], expected.as_str());
    let marked: Vec<&str> = item["materializedLinks"]
        .as_array()
        .expect("预览应标出复制成普通文件的链接")
        .iter()
        .map(|link| link["path"].as_str().unwrap())
        .collect();
    assert_eq!(marked, ["alias", "alias-2"]);
    let human = run(&["migration-preview"], &fix.iso);
    let human = String::from_utf8_lossy(&human.stdout).to_string();
    assert!(
        human.contains("alias") && human.contains("复制成普通文件"),
        "人类输出应标出实体化的链接：{human}"
    );

    let again = fix.preview();
    assert_eq!(again["backup"]["reused"], true, "完整备份应可复用");
    assert_eq!(again["previewId"], preview["previewId"]);

    fix.confirm(&preview);
    assert_eq!(snapshot(&fix.hub()), before_hub, "迁移不得改动旧中枢原件");
    let detail = run_json(&["library-show", "linked-skill", "--json"], &fix.iso);
    let revision = &detail["variants"][0]["versions"][0]["revisions"][0];
    assert_eq!(revision["revision"], expected.as_str());
    assert_eq!(revision["integrity"], "ok");
    assert_eq!(revision["distributable"], true);
    let content = fix
        .iso
        .join("data/library/revisions")
        .join(expected.strip_prefix("sha256:").unwrap())
        .join("content");
    assert!(
        !snapshot(&content)
            .values()
            .any(|entry| matches!(entry, SnapEntry::Link(_))),
        "修订内容里不应再有链接"
    );

    let outcome = fix.rollback();
    assert_eq!(snapshot(&fix.hub()), before_hub, "回退应恢复原来的链接");
    assert!(outcome.get("restoredAsFiles").is_none(), "{outcome}");
}

#[test]
fn escaping_circular_and_dangling_links_are_refused_without_touching_originals() {
    let fix = Fixture::new();
    fix.skill("plain-skill");
    let outside = fix.iso.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), SECRET).unwrap();

    let escaping = fix.skill("escaping");
    junction(&outside, &escaping.join("out"));
    // 指向另一个技能也是越界。
    let sibling = fix.skill("sibling");
    junction(&fix.hub().join("plain-skill"), &sibling.join("other"));
    // 名称前缀相同的相邻目录不得被当成技能内部。
    let prefix = fix.skill("prefix");
    fs::create_dir_all(fix.iso.join("hub/prefix-evil")).unwrap();
    fs::write(fix.iso.join("hub/prefix-evil/secret.txt"), SECRET).unwrap();
    junction(&fix.hub().join("prefix-evil"), &prefix.join("near"));
    // 直接指回祖先，以及两个目录互相指向。
    let looped = fix.skill("looped");
    junction(&looped, &looped.join("docs/up"));
    let mutual = fix.skill("mutual");
    fs::create_dir_all(mutual.join("a")).unwrap();
    fs::create_dir_all(mutual.join("b")).unwrap();
    junction(&mutual.join("b"), &mutual.join("a/to-b"));
    junction(&mutual.join("a"), &mutual.join("b/to-a"));
    let dangling = fix.skill("dangling");
    fs::create_dir_all(dangling.join("gone")).unwrap();
    junction(&dangling.join("gone"), &dangling.join("stale"));
    fs::remove_dir(dangling.join("gone")).unwrap();

    let before_hub = snapshot(&fix.hub());
    let before_outside = snapshot(&outside);

    let preview = fix.preview();
    for (dir, link, why) in [
        ("escaping", "out", "技能目录之外"),
        ("sibling", "other", "技能目录之外"),
        ("prefix", "near", "技能目录之外"),
        ("looped", "docs/up", "循环"),
        ("mutual", "a/to-b", "循环"),
        ("dangling", "stale", "不存在"),
    ] {
        assert!(preview_skill(&preview, dir).is_none(), "{dir} 不应迁移");
        let reason = refusal(&preview, dir);
        assert!(
            reason.contains(link) && reason.contains(why) && reason.contains("未迁移"),
            "{dir} 的拒绝理由应点名链接 {link} 和原因 {why}：{reason}"
        );
    }
    assert!(preview_skill(&preview, "plain-skill").is_some());

    fix.confirm(&preview);
    assert_eq!(snapshot(&fix.hub()), before_hub, "拒绝项的原件必须原样保留");
    assert_eq!(snapshot(&outside), before_outside);
    let leaked: Vec<String> = snapshot(&fix.iso.join("data"))
        .into_iter()
        .filter(|(rel, entry)| {
            !rel.contains("/hub/prefix-evil/")
                && matches!(entry, SnapEntry::File(bytes) if bytes == SECRET.as_bytes())
        })
        .map(|(rel, _)| rel)
        .collect();
    assert!(leaked.is_empty(), "不得读入越界内容：{leaked:?}");

    fix.rollback();
    assert_eq!(snapshot(&fix.hub()), before_hub, "回退后原件与链接都应还在");
    assert_eq!(snapshot(&outside), before_outside);
}

#[test]
fn rollback_recreates_directory_links_deleted_after_migration() {
    let fix = Fixture::new();
    let skill = fix.skill("linked-skill");
    junction(&skill.join("docs"), &skill.join("alias"));
    let elsewhere = fix.iso.join("elsewhere/ext-skill");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("SKILL.md"), skill_md("ext-skill")).unwrap();
    junction(&elsewhere, &fix.hub().join("ext-skill"));
    let before_hub = snapshot(&fix.hub());

    let preview = fix.preview();
    assert!(refusal(&preview, "ext-skill").contains("链接技能，未迁移"));
    fix.confirm(&preview);
    fs::remove_dir(skill.join("alias")).unwrap();
    fs::remove_dir(fix.hub().join("ext-skill")).unwrap();

    fix.rollback();
    assert_eq!(snapshot(&fix.hub()), before_hub);
    assert!(
        elsewhere.join("SKILL.md").is_file(),
        "链接目标不得受回退影响"
    );
}

#[test]
fn failed_rollback_leaves_links_and_library_as_they_were() {
    let fix = Fixture::new();
    let skill = fix.skill("linked-skill");
    junction(&skill.join("docs"), &skill.join("alias"));
    let preview = fix.preview();
    fix.confirm(&preview);
    let before_hub = snapshot(&fix.hub());
    let before_library = snapshot(&fix.iso.join("data/library"));

    let args = ["migration-rollback", "--yes", "--json"];
    let code = confirm::code_of(&run(&args, &fix.iso));
    let output = Command::new(BIN)
        .args(confirm::with_code(&args, &code))
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &fix.iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", "rollback:hub")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(stderr.contains("已恢复到回退前状态"), "{stderr}");
    assert_eq!(snapshot(&fix.hub()), before_hub);
    assert_eq!(snapshot(&fix.iso.join("data/library")), before_library);
}

/// 当前账户可能没有符号链接权限，造不出文件符号链接；直接把备份写成带有这种链接时的样子。
fn add_file_link_to_backup(preview: &Value, target: &str, copy: Option<&str>) {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    let manifest_path = backup.join("manifest.json");
    let mut manifest: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    let path = "hub/file-links/guide-link";
    manifest["links"].as_array_mut().unwrap().push(json!({
        "path": path,
        "target": target,
        "materialized": copy.is_some(),
    }));
    if let Some(copy) = copy {
        fs::write(backup.join(path), copy).unwrap();
        manifest["files"].as_array_mut().unwrap().push(json!({
            "path": path,
            "sha256": format!("{:x}", Sha256::digest(copy.as_bytes())),
            "size": copy.len(),
        }));
    }
    fs::write(manifest_path, manifest.to_string()).unwrap();
}

fn can_create_file_symlinks(iso: &Path) -> bool {
    let probe = iso.join("probe-link");
    let created = std::os::windows::fs::symlink_file("missing", &probe).is_ok();
    let _ = fs::remove_file(probe);
    created
}

#[test]
fn deleted_file_link_comes_back_as_link_or_reported_plain_file() {
    let fix = Fixture::new();
    fix.skill("file-links");
    let preview = fix.preview();
    add_file_link_to_backup(&preview, r"docs\guide.md", Some(GUIDE));
    fix.confirm(&preview);

    let outcome = fix.rollback();
    let link = fix.hub().join("file-links/guide-link");
    assert_eq!(fs::read_to_string(&link).unwrap(), GUIDE);
    if can_create_file_symlinks(&fix.iso) {
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(outcome.get("restoredAsFiles").is_none(), "{outcome}");
    } else {
        assert_eq!(
            outcome["restoredAsFiles"],
            json!(["hub/file-links/guide-link"]),
            "退回普通文件必须如实列出"
        );
    }
}

#[test]
fn unsafe_file_link_that_cannot_be_recreated_aborts_rollback_untouched() {
    let fix = Fixture::new();
    fix.skill("file-links");
    let outside = fix.iso.join("outside.txt");
    fs::write(&outside, SECRET).unwrap();
    let preview = fix.preview();
    add_file_link_to_backup(&preview, &outside.to_string_lossy(), None);
    fix.confirm(&preview);
    let before_hub = snapshot(&fix.hub());

    let args = ["migration-rollback", "--yes", "--json"];
    let code = confirm::code_of(&run(&args, &fix.iso));
    let output = run(&confirm::with_code(&args, &code), &fix.iso);
    if can_create_file_symlinks(&fix.iso) {
        assert!(output.status.success());
        return;
    }
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        stderr.contains("hub/file-links/guide-link") && stderr.contains("已恢复到回退前状态"),
        "{stderr}"
    );
    assert_eq!(snapshot(&fix.hub()), before_hub);
    assert!(fix.iso.join("data/library/library.json").is_file());
    assert_eq!(fs::read_to_string(outside).unwrap(), SECRET);
}
