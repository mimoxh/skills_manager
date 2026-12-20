//! 工单 22：Harness ↔ 分类持续关联与关联分发建议。

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const CACHE_EXCLUDES: [&str; 3] = [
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
    command.output().expect("启动程序失败")
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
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
    let src = temp.path().join("src");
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
    let confirm_output = run(
        &["migration-confirm", "--preview-id", preview_id, "--json"],
        iso,
    );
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

fn library_add(iso: &Path, folder: &Path) {
    let output = run(&["library-add", folder.to_str().unwrap(), "--json"], iso);
    assert_eq!(json_stdout(&output, "library-add")["status"], "added");
}

fn set_categories(iso: &Path, skill: &str, categories: &[&str]) {
    let mut args = vec!["library-category-set".to_string(), skill.to_string()];
    for category in categories {
        args.push("--category".to_string());
        args.push((*category).to_string());
    }
    args.push("--json".to_string());
    let output = run_owned(&args, iso);
    assert_eq!(
        json_stdout(&output, "library-category-set")["status"],
        "updated"
    );
}

#[test]
fn link_distribution_suggests_once_for_multiple_matching_categories() {
    let fix = fixture();
    migrate(&fix.iso);

    let link_output = run(
        &["harness-category-link", "codex", "开发", "文档", "--json"],
        &fix.iso,
    );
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
