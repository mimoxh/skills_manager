//! 工单 9：同名技能差异比较与归并。只通过真实程序调用；子进程只设置隔离根目录。

use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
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
            .map(|e| e.unwrap().path())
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
    Fixture { iso, _temp: temp }
}

fn write_skill(dir: &Path, name: &str, version: Option<&str>, body: &str, extra: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    let version = version
        .map(|version| format!("version: \"{version}\"\n"))
        .unwrap_or_default();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} 描述\n{version}---\n\n{body}\n"),
    )
    .unwrap();
    for (path, content) in extra {
        let target = dir.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, content).unwrap();
    }
}

fn import_dir(fix: &Fixture, dir: &Path, extra_args: &[&str]) -> Output {
    let dir_arg = dir.to_string_lossy().to_string();
    let mut args = vec!["library-import", &dir_arg, "--select", "."];
    args.extend_from_slice(extra_args);
    args.push("--json");
    run(&args, &fix.iso)
}

fn show(fix: &Fixture, name: &str) -> Value {
    let output = run(&["library-show", name, "--json"], &fix.iso);
    json_stdout(&output, "library-show")
}

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("缺少变体 {name}：{show}"))
}

#[test]
fn same_name_import_as_variant_creates_new_variant_and_keeps_original_recommendation() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = fix.iso.join("inbox/pdf-tools");
    write_skill(&base, "pdf-tools", Some("1.0.0"), "原正文", &[]);
    let output = import_dir(&fix, &base, &[]);
    json_stdout(&output, "导入原 pdf-tools");
    let before = show(&fix, "pdf-tools");
    let original_recommended = variant(&before, "general")["recommended"].clone();

    let alt = fix.iso.join("inbox/pdf-tools-alt");
    write_skill(
        &alt,
        "pdf-tools",
        Some("1.0.0"),
        "变体正文",
        &[("notes.txt", "变体笔记\n")],
    );
    let output = import_dir(&fix, &alt, &["--decide", ".=variant"]);
    let outcome = json_stdout(&output, "同名导入为变体");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    assert_eq!(imported.len(), 1, "应恰好导入一项：{outcome}");
    assert_eq!(imported[0]["status"], "added");
    assert_eq!(imported[0]["decision"], "variant");
    assert_eq!(imported[0]["variant"], "pdf-tools-alt");
    assert_eq!(imported[0]["newSkill"], false);

    let after = show(&fix, "pdf-tools");
    let names: Vec<&str> = after["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .map(|variant| variant["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["general", "pdf-tools-alt"]);

    let new_variant = variant(&after, "pdf-tools-alt");
    assert_eq!(new_variant["targets"], serde_json::json!([]));
    let versions = new_variant["versions"]
        .as_array()
        .expect("versions 应为数组");
    assert_eq!(versions.len(), 1, "新变体应只有一个版本：{after}");
    let revisions = versions[0]["revisions"]
        .as_array()
        .expect("revisions 应为数组");
    assert_eq!(revisions.len(), 1, "新变体应只有一个修订：{after}");
    assert_eq!(new_variant["recommended"]["mode"], "auto");
    assert_eq!(
        new_variant["recommended"]["revision"],
        revisions[0]["revision"]
    );
    assert_eq!(
        variant(&after, "general")["recommended"],
        original_recommended,
        "原推荐必须完整不变"
    );
}
