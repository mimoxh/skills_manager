//! 工单 22：Harness ↔ 分类持续关联与关联分发建议。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const CACHE_EXCLUDES: [&str; 3] = [
    "data/catalog-index.sqlite",
    "data/catalog-index.sqlite-wal",
    "data/catalog-index.sqlite-shm",
];
const LINK_WRITE_EXCLUDES: [&str; 4] = [
    "data/harness-tags.json",
    "data/catalog-index.sqlite",
    "data/catalog-index.sqlite-wal",
    "data/catalog-index.sqlite-shm",
];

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

fn run(args: &[&str], iso: &Path) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.entry_output().expect("启动程序失败")
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

fn run_with_fail_point(args: &[&str], iso: &Path, fail_point: &str) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", fail_point)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.entry_output().expect("启动程序失败")
}

fn home_and_installs_snapshot(iso: &Path) -> (BTreeMap<String, SnapEntry>, Vec<u8>) {
    let home = full_snapshot(&iso.join("home"), &[]);
    let installs = fs::read(iso.join("data/library-installs.json")).unwrap_or_default();
    (home, installs)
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
    src: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    let src = iso.join("src");
    fs::create_dir_all(&iso).unwrap();
    fs::create_dir_all(&src).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let mut agents = Vec::new();
    for (target, name, leaf) in [
        ("codex", "Codex", ".codex/skills"),
        ("opencode", "OpenCode", ".config/opencode/skills"),
        ("trae", "Trae", ".trae/skills"),
        ("cursor", "Cursor", ".cursor/skills"),
    ] {
        let skills = iso.join("home").join(leaf);
        agents.push(json!({
            "id": format!("{target}:{}", skills.display()),
            "name": name,
            "type": target,
            "skillsPath": skills.to_string_lossy(),
        }));
    }
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&json!({ "agents": agents })).unwrap(),
    )
    .unwrap();
    Fixture {
        iso,
        src,
        _temp: temp,
    }
}

fn migrate(iso: &Path) {
    let preview_output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm_output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
    assert_eq!(
        json_stdout(&confirm_output, "migration-confirm")["status"],
        "migrated"
    );
}

fn write_source_skill(fix: &Fixture, name: &str) -> PathBuf {
    let dir = fix.src.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} 描述\nversion: \"1.0.0\"\n---\n\n正文。\n"),
    )
    .unwrap();
    dir
}

fn library_add(iso: &Path, folder: &Path) -> Value {
    let output = confirm::write(|| run(&["library-add", folder.to_str().unwrap(), "--json"], iso));
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added");
    added
}

fn set_categories(iso: &Path, skill: &str, categories: &[&str]) {
    let mut args = vec!["library-category-set".to_string(), skill.to_string()];
    for category in categories {
        args.push("--category".to_string());
        args.push((*category).to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    assert_eq!(
        json_stdout(&output, "library-category-set")["status"],
        "updated"
    );
}

fn verify_revision(iso: &Path, revision: &str, target: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                revision,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ],
            iso,
        )
    });
    assert_eq!(json_stdout(&output, "library-verify")["status"], "passed");
}

fn add_skill(fix: &Fixture, name: &str) -> String {
    let source = write_source_skill(fix, name);
    let added = library_add(&fix.iso, &source);
    added["revision"].as_str().expect("revision").to_string()
}

fn link_confirm(iso: &Path, preview_id: &str, extra: &[&str]) -> Value {
    let mut args = vec![
        "library-link-distribute".to_string(),
        "--preview-id".to_string(),
        preview_id.to_string(),
    ];
    args.extend(extra.iter().map(|value| (*value).to_string()));
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    json_stdout(&output, "library-link-distribute confirm")
}

fn link_install(iso: &Path) -> Value {
    let output = run(&["library-link-distribute", "--json"], iso);
    let preview = json_stdout(&output, "library-link-distribute preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    link_confirm(iso, preview_id, &[])
}

fn manual_install(iso: &Path, skill: &str, target: &str) -> Value {
    let output = run(
        &["library-distribute", skill, "--target", target, "--json"],
        iso,
    );
    let preview = json_stdout(&output, "library-distribute preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = confirm::write(|| {
        run(
            &[
                "library-distribute",
                skill,
                "--target",
                target,
                "--preview-id",
                preview_id,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-distribute confirm")
}

fn opencode_skill_dir(iso: &Path, skill: &str) -> PathBuf {
    iso.join("home/.config/opencode/skills").join(skill)
}

fn linked_installs(iso: &Path, target: &str) -> Value {
    let output = run(&["harness-category-links", "--json"], iso);
    let links = json_stdout(&output, "harness-category-links");
    links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == target)
        .unwrap_or_else(|| panic!("缺少 {target} 关联：{links}"))["linkedInstalls"]
        .clone()
}

#[test]
fn losing_all_category_links_causes_unchecked_uninstall_suggestion() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");

    let alpha_revision = add_skill(&fix, "alpha-skill");
    set_categories(&fix.iso, "alpha-skill", &["开发"]);
    verify_revision(&fix.iso, &alpha_revision, "opencode");
    let manual_revision = add_skill(&fix, "manual-skill");
    set_categories(&fix.iso, "manual-skill", &["数据"]);
    verify_revision(&fix.iso, &manual_revision, "opencode");

    let linked = link_install(&fix.iso);
    assert_eq!(linked["items"][0]["result"], "succeeded");
    let manual = manual_install(&fix.iso, "manual-skill", "opencode");
    assert_eq!(manual["items"][0]["result"], "succeeded");
    assert!(opencode_skill_dir(&fix.iso, "alpha-skill").exists());
    assert!(opencode_skill_dir(&fix.iso, "manual-skill").exists());

    let output = confirm::write(|| {
        run(
            &["harness-category-unlink", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-unlink");

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "unlink library-link-distribute");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(
        items.len(),
        1,
        "只有 linkedInstalls 中失去关联的 Skill 应建议卸载：{preview}"
    );
    assert_eq!(items[0]["id"], "alpha-skill@opencode");
    assert_eq!(items[0]["skill"], "alpha-skill");
    assert_eq!(items[0]["target"], "opencode");
    assert_eq!(items[0]["action"], "remove");
    assert_eq!(items[0]["selectable"], true);
    assert_eq!(items[0]["defaultSelected"], false);
    assert_eq!(items[0]["linkedBy"], json!([]));
    assert!(
        items[0]["cause"]
            .as_str()
            .expect("cause")
            .starts_with("卸载建议："),
        "cause：{}",
        items[0]["cause"]
    );

    let human_output = run(&["library-link-distribute"], &fix.iso);
    assert!(
        human_output.status.success(),
        "human preview：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(
        human.contains("OpenCode（opencode）:"),
        "human 缺少 Harness 分组标题：\n{human}"
    );
    assert!(human.contains("[ ]"), "human 卸载项应标记未勾选：\n{human}");
    assert!(human.contains("alpha-skill"), "human 缺少 Skill：\n{human}");
    assert!(human.contains("remove"), "human 缺少 action：\n{human}");
    assert!(
        human.contains("卸载建议"),
        "human 缺少卸载建议原因：\n{human}"
    );

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let skipped = link_confirm(&fix.iso, preview_id, &[]);
    let skipped_item = skipped["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == "alpha-skill@opencode")
        .expect("alpha item");
    assert_eq!(skipped_item["result"], "skipped");
    assert!(
        opencode_skill_dir(&fix.iso, "alpha-skill").exists(),
        "默认未勾选的卸载不得执行"
    );
    assert_eq!(
        linked_installs(&fix.iso, "opencode"),
        json!(["alpha-skill"])
    );

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let second = json_stdout(&output, "second unlink preview");
    let second_id = second["previewId"].as_str().expect("previewId");
    let removed = link_confirm(&fix.iso, second_id, &["--select", "alpha-skill@opencode"]);
    let removed_item = removed["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == "alpha-skill@opencode")
        .expect("alpha item");
    assert_eq!(removed_item["result"], "succeeded");
    assert!(
        !opencode_skill_dir(&fix.iso, "alpha-skill").exists(),
        "勾选卸载后目录应删除"
    );
    let installs_output = run(&["library-installs", "--json"], &fix.iso);
    let installs = json_stdout(&installs_output, "library-installs after remove");
    assert!(
        !installs["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|record| record["skill"] == "alpha-skill" && record["target"] == "opencode"),
        "alpha 安装记录应删除：{installs}"
    );
    assert!(
        installs["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|record| record["skill"] == "manual-skill" && record["target"] == "opencode"),
        "手动安装不受影响：{installs}"
    );
    assert_eq!(linked_installs(&fix.iso, "opencode"), json!([]));
}

#[test]
fn changing_skill_away_from_linked_category_causes_uninstall_suggestion() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");
    let revision = add_skill(&fix, "moving-skill");
    set_categories(&fix.iso, "moving-skill", &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");
    let linked = link_install(&fix.iso);
    assert_eq!(linked["items"][0]["result"], "succeeded");

    set_categories(&fix.iso, "moving-skill", &["数据"]);
    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "category-change library-link-distribute");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(
        items.len(),
        1,
        "改到未关联分类后应有唯一卸载建议：{preview}"
    );
    assert_eq!(items[0]["id"], "moving-skill@opencode");
    assert_eq!(items[0]["action"], "remove");
    assert_eq!(items[0]["defaultSelected"], false);
    assert_eq!(items[0]["linkedBy"], json!([]));
    assert!(items[0]["cause"]
        .as_str()
        .expect("cause")
        .starts_with("卸载建议："));
}

#[test]
fn manual_keep_survives_unlink_and_unkeep_restores_remove_suggestion() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");
    let revision = add_skill(&fix, "keepme-skill");
    set_categories(&fix.iso, "keepme-skill", &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");
    let linked = link_install(&fix.iso);
    assert_eq!(linked["items"][0]["result"], "succeeded");

    let before_keep = full_snapshot(&fix.iso, &LINK_WRITE_EXCLUDES);
    let output = confirm::write(|| {
        run(
            &[
                "library-install-keep",
                "keepme-skill",
                "--target",
                "opencode",
                "--json",
            ],
            &fix.iso,
        )
    });
    let kept = json_stdout(&output, "library-install-keep");
    assert_eq!(kept["keptInstalls"], json!(["keepme-skill"]));
    assert_eq!(
        full_snapshot(&fix.iso, &LINK_WRITE_EXCLUDES),
        before_keep,
        "keep 只允许写 harness-tags.json"
    );

    let output = confirm::write(|| {
        run(
            &["harness-category-unlink", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-unlink");

    let output = run(&["harness-category-links", "--json"], &fix.iso);
    let links = json_stdout(&output, "harness-category-links");
    let opencode = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == "opencode")
        .expect("opencode 关联");
    assert_eq!(opencode["keptInstalls"], json!(["keepme-skill"]));

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "kept preview");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "保留项应替代卸载建议：{preview}");
    assert_eq!(items[0]["id"], "keepme-skill@opencode");
    assert_eq!(items[0]["action"], "keep");
    assert_eq!(items[0]["status"], "kept");
    assert_eq!(items[0]["selectable"], false);
    assert_eq!(items[0]["defaultSelected"], false);
    assert_eq!(items[0]["kept"], true);
    assert_eq!(items[0]["linkedBy"], json!([]));
    assert_eq!(items[0]["cause"], "已手动保留，不受关联变化影响");

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let before_rejected = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let rejected = run(
        &[
            "library-link-distribute",
            "--preview-id",
            preview_id,
            "--select",
            "keepme-skill@opencode",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!rejected.status.success(), "不可执行项应拒绝选择");
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("不可执行"),
        "stderr：{}",
        String::from_utf8_lossy(&rejected.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_rejected,
        "拒绝选择不得写入任何内容"
    );

    let confirmed = link_confirm(&fix.iso, preview_id, &[]);
    let item = confirmed["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == "keepme-skill@opencode")
        .expect("keepme item");
    assert_eq!(item["result"], "skipped");
    assert!(
        opencode_skill_dir(&fix.iso, "keepme-skill").exists(),
        "保留项不得被卸载"
    );

    let output = confirm::write(|| {
        run(
            &[
                "library-install-unkeep",
                "keepme-skill",
                "--target",
                "opencode",
                "--json",
            ],
            &fix.iso,
        )
    });
    let unkept = json_stdout(&output, "library-install-unkeep");
    assert_eq!(unkept["keptInstalls"], json!([]));

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "unkept preview");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "取消保留后卸载建议应恢复：{preview}");
    assert_eq!(items[0]["action"], "remove");
    assert_eq!(items[0]["kept"], false);
}

#[test]
fn keep_requires_install_record_and_writes_nothing_on_failure() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");
    let revision = add_skill(&fix, "never-installed");
    set_categories(&fix.iso, "never-installed", &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");

    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let output = run(
        &[
            "library-install-keep",
            "never-installed",
            "--target",
            "opencode",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "无安装记录的 keep 应失败");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "失败的 keep 不得写入任何内容"
    );
}

#[test]
fn uncategorized_skill_is_not_suggested_and_confirm_tracks_linked_install() {
    let fix = fixture();
    migrate(&fix.iso);
    let link_output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&link_output, "harness-category-link");

    let source = write_source_skill(&fix, "linked-skill");
    let added = library_add(&fix.iso, &source);
    let revision = added["revision"].as_str().expect("revision").to_string();

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let uncategorized = json_stdout(&output, "uncategorized library-link-distribute");
    assert!(
        uncategorized["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|item| item["skill"] != "linked-skill"),
        "待分类 Skill 不得触发关联建议：{uncategorized}"
    );

    set_categories(&fix.iso, "linked-skill", &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");
    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "categorized library-link-distribute");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "已分类 Skill 应产生一个建议项：{preview}");
    assert_eq!(items[0]["skill"], "linked-skill");
    assert_eq!(items[0]["target"], "opencode");
    assert_eq!(items[0]["action"], "install");
    assert_eq!(items[0]["status"], "ready");
    assert_eq!(items[0]["defaultSelected"], true);
    let preview_id = preview["previewId"].as_str().expect("previewId");

    let confirm_output = confirm::write(|| {
        run(
            &[
                "library-link-distribute",
                "--preview-id",
                preview_id,
                "--json",
            ],
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&confirm_output, "library-link-distribute confirm");
    assert_eq!(confirmed["executed"], true);
    let confirmed_items = confirmed["items"].as_array().expect("confirmed items");
    assert_eq!(confirmed_items[0]["result"], "succeeded");
    assert!(
        fix.iso
            .join("home/.config/opencode/skills/linked-skill/SKILL.md")
            .exists(),
        "确认后 opencode skills 目录应能读取 linked-skill"
    );

    let installs_output = run(&["library-installs", "--json"], &fix.iso);
    let installs = json_stdout(&installs_output, "library-installs");
    assert!(
        installs["installs"]
            .as_array()
            .expect("installs")
            .iter()
            .any(|record| record["skill"] == "linked-skill" && record["target"] == "opencode"),
        "安装记录应包含 linked-skill/opencode：{installs}"
    );

    let links_output = run(&["harness-category-links", "--json"], &fix.iso);
    let links = json_stdout(&links_output, "harness-category-links after confirm");
    let opencode = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == "opencode")
        .expect("opencode 关联");
    assert_eq!(opencode["linkedInstalls"], json!(["linked-skill"]));
}

#[test]
fn category_links_are_local_only_and_preserve_legacy_entries() {
    let fix = fixture();
    migrate(&fix.iso);

    let legacy_text = r#"{"formatVersion":1,"harnessTags":[{"harness":"codex:/x","tags":["工作"],"localOnly":true,"linkedCategories":[],"unknownLegacy":{"keep":true}}]}"#;
    fs::write(fix.iso.join("data/harness-tags.json"), legacy_text).unwrap();
    let legacy_entry: Value = serde_json::from_str(
        r#"{"harness":"codex:/x","tags":["工作"],"localOnly":true,"linkedCategories":[],"unknownLegacy":{"keep":true}}"#,
    )
    .unwrap();

    let before_link = full_snapshot(&fix.iso, &LINK_WRITE_EXCLUDES);
    let link_output = confirm::write(|| {
        run(
            &[
                "harness-category-link",
                "opencode",
                "开发",
                "设计",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&link_output, "harness-category-link");
    assert_eq!(
        full_snapshot(&fix.iso, &LINK_WRITE_EXCLUDES),
        before_link,
        "link 只能写 data/harness-tags.json，data/library 与 Harness 目录不得变化"
    );

    let stored_text = fs::read_to_string(fix.iso.join("data/harness-tags.json")).unwrap();
    let stored: Value = serde_json::from_str(&stored_text).unwrap();
    let preserved = stored["harnessTags"]
        .as_array()
        .expect("harnessTags")
        .iter()
        .find(|entry| entry["harness"] == "codex:/x")
        .expect("旧版 Agent 键条目应保留");
    assert_eq!(
        preserved, &legacy_entry,
        "旧版条目与未知字段应按 JSON 值保留"
    );

    let links_output = run(&["harness-category-links", "--json"], &fix.iso);
    let links = json_stdout(&links_output, "harness-category-links");
    let opencode = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == "opencode")
        .unwrap_or_else(|| panic!("缺少 opencode 关联：{links}"));
    assert_eq!(
        opencode["categories"],
        json!([
            {"name": "开发", "exists": true},
            {"name": "设计", "exists": true},
        ])
    );
    assert_eq!(opencode["linkedInstalls"], json!([]));
    assert_eq!(opencode["keptInstalls"], json!([]));

    let before_unlink = full_snapshot(&fix.iso, &LINK_WRITE_EXCLUDES);
    let unlink_output = confirm::write(|| {
        run(
            &["harness-category-unlink", "opencode", "设计", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&unlink_output, "harness-category-unlink");
    assert_eq!(
        full_snapshot(&fix.iso, &LINK_WRITE_EXCLUDES),
        before_unlink,
        "unlink 只能写 data/harness-tags.json"
    );
    let links_output = run(
        &["harness-category-links", "--target", "opencode", "--json"],
        &fix.iso,
    );
    let links = json_stdout(&links_output, "harness-category-links filtered");
    let opencode = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == "opencode")
        .expect("opencode 关联");
    assert_eq!(
        opencode["categories"],
        json!([{ "name": "开发", "exists": true }]),
        "unlink 后只应保留开发"
    );

    for args in [
        vec!["harness-category-link", "opencode", "不存在", "--json"],
        vec!["harness-category-link", "nonesuch", "开发", "--json"],
    ] {
        let before_failure = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
        let output = run(&args, &fix.iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{} 应退出 1：{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            full_snapshot(&fix.iso, &CACHE_EXCLUDES),
            before_failure,
            "{} 必须零写入",
            args.join(" ")
        );
    }
    assert!(
        !fix.iso.join("data/library/harness-tags.json").exists(),
        "关联数据不得进入 data/library"
    );
}

#[test]
fn link_distribution_suggests_once_for_multiple_matching_categories() {
    let fix = fixture();
    migrate(&fix.iso);

    let link_output = confirm::write(|| {
        run(
            &["harness-category-link", "codex", "开发", "文档", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&link_output, "harness-category-link");

    let source = write_source_skill(&fix, "multi-skill");
    library_add(&fix.iso, &source);
    set_categories(&fix.iso, "multi-skill", &["开发", "文档"]);

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "library-link-distribute");
    assert_eq!(preview["executed"], false);
    assert!(
        preview["previewId"]
            .as_str()
            .expect("previewId")
            .starts_with("lp-"),
        "previewId 应以 lp- 开头：{preview}"
    );
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "多条命中分类只能产生一个建议项：{preview}");
    assert_eq!(items[0]["skill"], "multi-skill");
    assert_eq!(items[0]["target"], "codex");
    assert_eq!(items[0]["linkedBy"], json!(["开发", "文档"]));
}

fn setup_verified_linked_skill(fix: &Fixture, skill: &str) {
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");
    let revision = add_skill(fix, skill);
    set_categories(&fix.iso, skill, &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");
}

#[test]
fn link_keep_unkeep_and_category_set_never_touch_harness_or_install_records() {
    let fix = fixture();
    migrate(&fix.iso);
    setup_verified_linked_skill(&fix, "zerowrite-skill");
    let linked = link_install(&fix.iso);
    assert_eq!(linked["items"][0]["result"], "succeeded");

    let before = home_and_installs_snapshot(&fix.iso);
    for args in [
        vec!["harness-category-link", "opencode", "文档", "--json"],
        vec!["harness-category-unlink", "opencode", "文档", "--json"],
        vec![
            "library-install-keep",
            "zerowrite-skill",
            "--target",
            "opencode",
            "--json",
        ],
        vec![
            "library-install-unkeep",
            "zerowrite-skill",
            "--target",
            "opencode",
            "--json",
        ],
    ] {
        let output = confirm::write(|| run(&args, &fix.iso));
        assert!(
            output.status.success(),
            "{args:?} 应成功：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    set_categories(&fix.iso, "zerowrite-skill", &["数据"]);
    assert_eq!(
        home_and_installs_snapshot(&fix.iso),
        before,
        "关联、保留与分类变更不得触碰 Harness 目录或安装记录"
    );
}

#[test]
fn preview_and_invalid_confirmations_write_nothing() {
    let fix = fixture();
    migrate(&fix.iso);
    setup_verified_linked_skill(&fix, "readonly-skill");

    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    json_stdout(&output, "preview");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "预览不得写入任何内容"
    );

    let output = run(
        &[
            "library-link-distribute",
            "--preview-id",
            "lp-00000000000000000000000000000000",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "伪造预览编号应失败");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "伪造编号确认不得写入任何内容"
    );

    let output = run(
        &[
            "library-link-distribute",
            "--select",
            "readonly-skill@opencode",
            "--json",
        ],
        &fix.iso,
    );
    assert!(
        !output.status.success(),
        "缺少 --preview-id 的 --select 应失败"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "参数错误不得写入任何内容"
    );
}

#[test]
fn stale_preview_id_is_rejected_with_new_id() {
    let fix = fixture();
    migrate(&fix.iso);
    setup_verified_linked_skill(&fix, "stale-skill");

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "first preview");
    let stale_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();

    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "设计", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "state change");

    let before = home_and_installs_snapshot(&fix.iso);
    let output = run(
        &[
            "library-link-distribute",
            "--preview-id",
            &stale_id,
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "过期预览编号应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("预览编号已失效"), "stderr：{stderr}");
    assert!(stderr.contains("lp-"), "stderr 应含新的预览编号：{stderr}");
    assert_eq!(
        home_and_installs_snapshot(&fix.iso),
        before,
        "过期确认不得写入 Harness 目录或安装记录"
    );
}

#[test]
fn migration_guard_blocks_all_new_commands_without_writes() {
    let fix = fixture();
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    for args in [
        vec!["harness-category-link", "opencode", "开发", "--json"],
        vec!["harness-category-unlink", "opencode", "开发", "--json"],
        vec!["harness-category-links", "--json"],
        vec!["library-link-distribute", "--json"],
        vec![
            "library-install-keep",
            "some-skill",
            "--target",
            "opencode",
            "--json",
        ],
        vec![
            "library-install-unkeep",
            "some-skill",
            "--target",
            "opencode",
            "--json",
        ],
    ] {
        let output = run(&args, &fix.iso);
        assert!(!output.status.success(), "{args:?} 迁移前应失败");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("请先完成迁移"),
            "{args:?} stderr 应含迁移提示：{stderr}"
        );
        assert!(
            stderr.contains("migration-preview"),
            "{args:?} stderr 应含 migration-preview：{stderr}"
        );
    }
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "迁移前命令不得写入任何内容"
    );
}

#[test]
fn per_skill_confirm_failure_does_not_abort_whole_confirmation() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link");
    for skill in ["skill-a", "skill-b"] {
        let revision = add_skill(&fix, skill);
        set_categories(&fix.iso, skill, &["开发"]);
        verify_revision(&fix.iso, &revision, "opencode");
    }

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "two-skill preview");
    assert_eq!(preview["items"].as_array().expect("items").len(), 2);
    let preview_id = preview["previewId"].as_str().expect("previewId");

    let output = confirm::write(|| {
        run_with_fail_point(
            &[
                "library-link-distribute",
                "--preview-id",
                preview_id,
                "--json",
            ],
            &fix.iso,
            "link-distribute:confirm:skill-a",
        )
    });
    assert!(
        output.status.success(),
        "单个 Skill 失败不应使整个确认失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let confirmed: Value =
        serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).expect("确认输出应为 JSON");
    let items = confirmed["items"].as_array().expect("items");
    let item_a = items
        .iter()
        .find(|item| item["id"] == "skill-a@opencode")
        .expect("skill-a item");
    assert_eq!(item_a["result"], "failed", "skill-a 应失败：{confirmed}");
    assert!(
        item_a["reason"].as_str().unwrap_or_default().len() > 0,
        "失败项应带原因：{confirmed}"
    );
    let item_b = items
        .iter()
        .find(|item| item["id"] == "skill-b@opencode")
        .expect("skill-b item");
    assert_eq!(item_b["result"], "succeeded", "skill-b 应成功：{confirmed}");
    assert_eq!(confirmed["summary"]["failed"], 1);
    assert_eq!(confirmed["summary"]["succeeded"], 1);
    assert!(
        opencode_skill_dir(&fix.iso, "skill-b").exists(),
        "skill-b 应已安装"
    );
    assert_eq!(
        linked_installs(&fix.iso, "opencode"),
        json!(["skill-b"]),
        "只有成功的 Skill 应记录来源"
    );
}

#[test]
fn uncategorized_skills_never_trigger_linked_installs() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &[
                "harness-category-link",
                "opencode",
                "开发",
                "文档",
                "数据",
                "设计",
                "效率",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "link all categories");

    let never_revision = add_skill(&fix, "never-categorized");
    verify_revision(&fix.iso, &never_revision, "opencode");
    let cleared_revision = add_skill(&fix, "cleared-skill");
    set_categories(&fix.iso, "cleared-skill", &["开发"]);
    verify_revision(&fix.iso, &cleared_revision, "opencode");
    let output = confirm::write(|| {
        run(
            &["library-category-set", "cleared-skill", "--none", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "clear categories");

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "uncategorized preview");
    assert_eq!(
        preview["items"].as_array().expect("items").len(),
        0,
        "从未分类与已清空分类的 Skill 不得产生任何建议：{preview}"
    );

    let linked_revision = add_skill(&fix, "installed-then-cleared");
    set_categories(&fix.iso, "installed-then-cleared", &["开发"]);
    verify_revision(&fix.iso, &linked_revision, "opencode");
    let linked = link_install(&fix.iso);
    assert_eq!(linked["items"][0]["result"], "succeeded");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "installed-then-cleared",
                "--none",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "clear linked categories");

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "cleared-after-install preview");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "清空分类后只能有卸载建议：{preview}");
    assert_eq!(items[0]["id"], "installed-then-cleared@opencode");
    assert_eq!(items[0]["action"], "remove");
    assert_eq!(items[0]["defaultSelected"], false);
}

#[test]
fn category_delete_reports_linked_harness_and_rename_follows_links() {
    let fix = fixture();
    migrate(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "codex", "设计", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "link codex 设计");

    let output = run(&["library-category-delete", "设计", "--json"], &fix.iso);
    let delete = json_stdout(&output, "library-category-delete");
    assert_eq!(delete["status"], "confirmationRequired");
    assert_eq!(
        delete["impact"]["linkedHarnesses"],
        json!(["codex"]),
        "删除影响应列出关联 Harness：{delete}"
    );

    let human = run(&["library-category-delete", "设计"], &fix.iso);
    assert!(human.status.success());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(
        human_text.contains("codex"),
        "人类可读输出应列出关联 Harness codex：\n{human_text}"
    );

    let output = confirm::write(|| {
        run(
            &["library-category-delete", "设计", "--yes", "--json"],
            &fix.iso,
        )
    });
    let deleted = json_stdout(&output, "library-category-delete --yes");
    assert_eq!(deleted["status"], "deleted");

    let output = run(&["harness-category-links", "--json"], &fix.iso);
    let links = json_stdout(&output, "harness-category-links after delete");
    let codex = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == "codex")
        .expect("codex 关联应保留");
    assert_eq!(
        codex["categories"],
        json!([{"name": "设计", "exists": false}]),
        "删除后关联保留但标记不存在：{links}"
    );
    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "preview after delete");
    assert_eq!(
        preview["items"].as_array().expect("items").len(),
        0,
        "已删除分类不得匹配任何内容：{preview}"
    );

    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "link opencode 开发");
    let revision = add_skill(&fix, "rename-skill");
    set_categories(&fix.iso, "rename-skill", &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");

    let output = confirm::write(|| {
        run(
            &["library-category-rename", "开发", "研发", "--json"],
            &fix.iso,
        )
    });
    let renamed = json_stdout(&output, "library-category-rename");
    assert_eq!(renamed["status"], "renamed");

    let output = run(&["harness-category-links", "--json"], &fix.iso);
    let links = json_stdout(&output, "harness-category-links after rename");
    let opencode = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == "opencode")
        .expect("opencode 关联");
    assert_eq!(
        opencode["categories"],
        json!([{"name": "研发", "exists": true}]),
        "重命名后关联应跟随新名称：{links}"
    );

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "preview after rename");
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "重命名后 Skill 仍应被建议：{preview}");
    assert_eq!(items[0]["skill"], "rename-skill");
    assert_eq!(items[0]["linkedBy"], json!(["研发"]));
}

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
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
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0"}}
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

#[test]
fn mcp_link_tools_match_cli_json_and_write_nothing() {
    let fix = fixture();
    migrate(&fix.iso);
    setup_verified_linked_skill(&fix, "mcp-skill");

    let output = run(&["harness-category-links", "--json"], &fix.iso);
    let cli_links = json_stdout(&output, "cli links");
    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let cli_preview = json_stdout(&output, "cli preview");
    assert!(
        cli_preview["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|item| item["status"] == "ready"),
        "应存在就绪建议：{cli_preview}"
    );

    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        names.contains(&"list_harness_links"),
        "tools/list 缺少 list_harness_links：{names:?}"
    );
    assert!(
        names.contains(&"preview_link_distribution"),
        "tools/list 缺少 preview_link_distribution：{names:?}"
    );

    let response = mcp.call_tool("list_harness_links", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    assert_eq!(
        mcp_result_json(&response),
        cli_links,
        "MCP list_harness_links 应与 CLI --json 相同"
    );

    let response = mcp.call_tool("preview_link_distribution", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    assert_eq!(
        mcp_result_json(&response),
        confirm::plain_preview(&cli_preview),
        "MCP preview_link_distribution 应与 CLI --json 相同"
    );
    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "两个 MCP 只读工具不得写入任何内容"
    );
}

#[test]
fn mcp_link_tools_are_refused_before_migration() {
    let fix = fixture();
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let mut mcp = McpSession::start(&fix.iso);
    for (tool, args) in [
        ("list_harness_links", json!({})),
        ("preview_link_distribution", json!({})),
    ] {
        let response = mcp.call_tool(tool, args);
        assert_eq!(
            response["result"]["isError"],
            json!(true),
            "迁移前 MCP {tool} 应拒绝：{response}"
        );
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("MCP 错误文本");
        assert!(
            text.contains("请先完成迁移"),
            "迁移前 MCP {tool} 错误文本：{text}"
        );
    }
    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "迁移前 MCP 拒绝不得写入任何内容"
    );
}

#[test]
fn mcp_exposes_no_link_mutation_tools() {
    let fix = fixture();
    migrate(&fix.iso);
    setup_verified_linked_skill(&fix, "guard-skill");
    let linked = link_install(&fix.iso);
    assert_eq!(
        linked["items"][0]["result"], "succeeded",
        "guard-skill 应已通过关联分发安装：{linked}"
    );
    // 第二个技能形成新的就绪建议，供 previewId/select 诱饵参数使用。
    let revision = add_skill(&fix, "guard-second");
    set_categories(&fix.iso, "guard-second", &["开发"]);
    verify_revision(&fix.iso, &revision, "opencode");

    let output = run(&["library-link-distribute", "--json"], &fix.iso);
    let preview = json_stdout(&output, "library-link-distribute preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let ready_id = preview["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["status"] == "ready")
        .expect("应存在就绪建议")["id"]
        .as_str()
        .expect("就绪项 id")
        .to_string();

    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let mut link_like: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| name.contains("link") || name.contains("keep") || name.contains("confirm"))
        .collect();
    link_like.sort_unstable();
    assert_eq!(
        link_like,
        [
            "distribute_library_links",
            "list_harness_links",
            "preview_link_distribution"
        ],
        "含 link/keep/confirm 的工具应只有两个只读工具与须确认的分发：{names:?}"
    );
    confirm::assert_gated(&tools, "distribute_library_links");
    for forbidden in [
        "link_harness_categories",
        "unlink_harness_categories",
        "keep_library_install",
        "unkeep_library_install",
        "confirm_link_distribution",
        "confirm_distribution",
    ] {
        assert!(
            !names.contains(&forbidden),
            "MCP 不得暴露变更工具 {forbidden}：{names:?}"
        );
    }

    // 以未知工具方式调用六个变更名称：服务器对未知工具一致返回 JSON-RPC -32601。
    for (name, args) in [
        (
            "link_harness_categories",
            json!({"target": "opencode", "categories": ["开发"]}),
        ),
        (
            "unlink_harness_categories",
            json!({"target": "opencode", "categories": ["开发"]}),
        ),
        (
            "keep_library_install",
            json!({"skill": "guard-skill", "target": "opencode"}),
        ),
        (
            "unkeep_library_install",
            json!({"skill": "guard-skill", "target": "opencode"}),
        ),
        (
            "confirm_link_distribution",
            json!({"previewId": preview_id, "select": [], "deselect": []}),
        ),
        (
            "confirm_distribution",
            json!({"previewId": preview_id, "select": [], "deselect": []}),
        ),
    ] {
        let response = mcp.call_tool(name, args);
        assert_eq!(
            response["error"]["code"],
            json!(-32601),
            "未知工具 {name} 应为 -32601 错误：{response}"
        );
        let message = response["error"]["message"].as_str().expect("错误消息");
        assert!(
            message.contains("未知工具"),
            "未知工具 {name} 错误消息：{message}"
        );
    }

    // preview_link_distribution 即使带上确认诱饵参数也只读预览，绝不执行。
    let response = mcp.call_tool(
        "preview_link_distribution",
        json!({"previewId": preview_id, "select": [ready_id]}),
    );
    assert_ne!(
        response["result"]["isError"],
        json!(true),
        "preview_link_distribution 带额外参数不应报错：{response}"
    );
    let result = mcp_result_json(&response);
    assert_eq!(
        result["executed"],
        json!(false),
        "preview_link_distribution 绝不执行：{result}"
    );
    assert!(
        result.get("summary").is_none(),
        "preview_link_distribution 不得有 summary：{result}"
    );

    drop(mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "MCP 调用不得写入任何内容"
    );
}
