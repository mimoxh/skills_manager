//! 工单 #15「发现并接管已有技能」验收测试：只通过真实程序的 CLI/MCP 与公开 Rust 接缝观察。

use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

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
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT");
    command.output().expect("启动程序失败")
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

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    let initialized = run(&["library-list", "--json"], &iso);
    json_stdout(&initialized, "初始化空资源库");
    (temp, iso)
}

fn write_skill(dir: &Path, name: &str, description: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n"),
    )
    .unwrap();
}

fn write_codex_skill(iso: &Path, dir_name: &str, name: &str, description: &str, body: &str) -> PathBuf {
    let dir = iso.join("home/.codex/skills").join(dir_name);
    write_skill(&dir, name, description, body);
    dir
}

fn scan_json(iso: &Path) -> Value {
    let output = run(&["harness-scan", "--json"], iso);
    json_stdout(&output, "harness-scan")
}

fn scanned_skill<'a>(scan: &'a Value, name: &str) -> &'a Value {
    scan["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .find(|skill| skill["name"] == name)
        .unwrap_or_else(|| panic!("扫描结果缺少 {name}：{scan}"))
}

#[test]
fn takeover_one_of_two_codex_skills_adds_exactly_one_library_skill_and_leaves_codex_untouched() {
    let (_temp, iso) = fixture();
    let alpha_dir = write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    write_codex_skill(&iso, "beta", "beta", "Beta 技能", "Beta 正文。");
    let before = full_snapshot(&iso.join("home/.codex"), &[]);

    let scan = scan_json(&iso);
    let alpha_id = scanned_skill(&scan, "alpha")["id"]
        .as_str()
        .expect("alpha id 应为字符串")
        .to_string();

    let output = run(
        &["harness-takeover", "--select", &alpha_id, "--json"],
        &iso,
    );
    let outcome = json_stdout(&output, "harness-takeover alpha");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    assert_eq!(imported.len(), 1, "应恰好接管一项：{outcome}");
    assert_eq!(imported[0]["id"], alpha_id);
    assert_eq!(imported[0]["status"], "added");
    assert!(outcome["pending"].as_array().expect("pending 应为数组").is_empty());

    let output = run(&["library-list", "--json"], &iso);
    let list = json_stdout(&output, "接管后 library-list");
    let skills = list["skills"].as_array().expect("skills 应为数组");
    assert_eq!(skills.len(), 1, "资源库应恰好多一个 Skill：{list}");
    assert_eq!(skills[0]["name"], "alpha");
    assert_ne!(skills[0]["name"], "beta");

    let output = run(&["library-show", "alpha", "--json"], &iso);
    let show = json_stdout(&output, "library-show alpha");
    let revision = show["variants"][0]["versions"][0]["revisions"][0].clone();
    let alpha_source = alpha_dir.to_string_lossy().to_string();
    assert_eq!(
        revision["origins"][0]["folder"].as_str(),
        Some(alpha_source.as_str()),
        "接管修订来源应指向 Codex 原件：{show}"
    );
    assert_eq!(
        before,
        full_snapshot(&iso.join("home/.codex"), &[]),
        "接管后 Codex 目录必须逐字节不变"
    );
}
