//! 工单 8：统一技能导入入口。只通过真实程序调用；子进程只设置隔离根目录。

use serde_json::{json, Value};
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
    three: PathBuf,
}

fn three_skill_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let three = iso.join("inbox/three");
    let alpha = three.join("alpha");
    fs::create_dir_all(alpha.join("scripts")).unwrap();
    fs::write(
        alpha.join("SKILL.md"),
        "---\nname: alpha\ndescription: Alpha 技能\nversion: \"1.0.0\"\n---\n\nAlpha 正文。\n",
    )
    .unwrap();
    fs::write(alpha.join("scripts/run.sh"), "#!/bin/sh\necho alpha\n").unwrap();

    let beta = three.join("beta");
    fs::create_dir_all(&beta).unwrap();
    fs::write(
        beta.join("SKILL.md"),
        "---\nname: beta\ndescription: Beta 技能\n---\n\nBeta 正文。\n",
    )
    .unwrap();

    let gamma = three.join("nested/gamma");
    fs::create_dir_all(&gamma).unwrap();
    fs::write(
        gamma.join("SKILL.md"),
        "---\nname: gamma\n---\n\nGamma 正文。\n",
    )
    .unwrap();

    Fixture {
        iso,
        three,
        _temp: temp,
    }
}

fn general_variant<'a>(show: &'a Value) -> &'a Value {
    let variants = show["variants"].as_array().expect("variants 应为数组");
    assert_eq!(variants.len(), 1, "应只有一个变体：{show}");
    let variant = &variants[0];
    assert_eq!(variant["name"], "general");
    variant
}

fn assert_single_revision_show(show: &Value, version: &str, version_inferred: bool) -> Value {
    let variant = general_variant(show);
    let versions = variant["versions"].as_array().expect("versions 应为数组");
    assert_eq!(versions.len(), 1, "应只有一个版本：{show}");
    assert_eq!(versions[0]["version"], version);
    assert_eq!(versions[0]["versionInferred"], version_inferred);
    let revisions = versions[0]["revisions"]
        .as_array()
        .expect("revisions 应为数组");
    assert_eq!(revisions.len(), 1, "应只有一个修订：{show}");
    revisions[0].clone()
}

#[test]
fn folder_import_takes_only_selected_skills_keeps_source_bytes_and_recommends_first_version() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let before = full_snapshot(&fix.three, &[]);
    let three_arg = fix.three.to_string_lossy().to_string();

    let output = run(
        &[
            "library-import",
            &three_arg,
            "--select",
            "alpha",
            "--select",
            "nested/gamma",
            "--json",
        ],
        &fix.iso,
    );
    let outcome = json_stdout(&output, "library-import selected");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    assert_eq!(imported.len(), 2, "应恰好导入两项：{outcome}");
    assert_eq!(
        imported
            .iter()
            .map(|item| item["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["alpha", "nested/gamma"]
    );
    for item in imported {
        assert_eq!(item["status"], "added");
        assert_eq!(item["newSkill"], true);
        assert_eq!(item["variant"], "general");
    }

    assert_eq!(
        before,
        full_snapshot(&fix.three, &[]),
        "导入后来源文件夹必须逐字节不变"
    );

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "导入后 library-list");
    let names: Vec<&str> = list["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "gamma"], "beta 不应入库：{list}");

    let output = run(&["library-show", "alpha", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show alpha");
    let revision = assert_single_revision_show(&show, "1.0.0", false);
    let alpha_folder = fix.three.join("alpha").to_string_lossy().to_string();
    assert_eq!(
        revision["origins"],
        json!([{ "folder": alpha_folder, "source": null }])
    );
    let recommended = &general_variant(&show)["recommended"];
    assert_eq!(recommended["version"], "1.0.0");
    assert_eq!(recommended["revision"], revision["revision"]);
    assert_eq!(recommended["mode"], "auto");

    let output = run(&["library-show", "gamma", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show gamma");
    let revision = assert_single_revision_show(&show, "1.0.0", true);
    let recommended = &general_variant(&show)["recommended"];
    assert_eq!(recommended["version"], "1.0.0");
    assert_eq!(recommended["revision"], revision["revision"]);
    assert_eq!(recommended["mode"], "auto");
}
