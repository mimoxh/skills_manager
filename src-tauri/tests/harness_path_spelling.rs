//! 集成 12（Win2）：同一技能目录换一种写法添加，不得被当成第二个 Harness。
//! 只驱动真实程序子进程；全部路径在测试临时目录的隔离根内。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .entry_output()
        .expect("启动程序失败")
}

fn json(args: &[&str], iso: &Path) -> Value {
    let output = run(args, iso);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{args:?} 应成功：{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{args:?}：{error}\n{stdout}"))
}

/// 先由检测得到 Cursor，再用另一种写法手动添加同一目录。
fn assert_single_cursor(spelling: impl Fn(&Path) -> String) {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    let home = iso.join("home");
    let skills = home.join(".cursor").join("skills");
    fs::create_dir_all(skills.join("hand-made")).unwrap();
    fs::write(iso.join(".skills-manager-isolation"), "").unwrap();
    fs::write(
        skills.join("hand-made").join("SKILL.md"),
        "---\nname: hand-made\ndescription: 手放技能\nversion: \"1.0.0\"\n---\n\n正文\n",
    )
    .unwrap();
    let source = iso.join("inbox").join("notes-kit");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: notes-kit\ndescription: 合成技能\nversion: \"1.0.0\"\n---\n\n正文\n",
    )
    .unwrap();

    let path = spelling(&home);
    confirm::write(|| json(&["add-agent", "cursor", "--path", &path, "--json"], &iso));

    let agents = json(&["list-agents", "--json"], &iso);
    let cursors: Vec<_> = agents
        .as_array()
        .expect("list-agents 应为数组")
        .iter()
        .filter(|agent| agent["type"] == "cursor")
        .collect();
    assert_eq!(cursors.len(), 1, "{path} 与检测结果是同一目录：{agents}");
    assert_eq!(cursors[0]["skillsPath"], path_as_saved(&home, &path));

    let scan = json(&["harness-scan", "--json"], &iso);
    let scanned = scan["harnesses"]
        .as_array()
        .expect("harnesses 应为数组")
        .iter()
        .filter(|harness| harness["type"] == "cursor")
        .count();
    assert_eq!(scanned, 1, "接管扫描不得重复列出：{scan}");
    let copies: usize = scan["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .filter(|skill| skill["name"] == "hand-made")
        .map(|skill| skill["copies"].as_array().unwrap().len())
        .sum();
    assert_eq!(copies, 1, "同一副本不得列两次：{scan}");

    confirm::write(|| json(&["library-add", &source.to_string_lossy(), "--json"], &iso));
    let shown = json(&["library-show", "notes-kit", "--json"], &iso);
    let revision = shown["variants"][0]["recommended"]["revision"]
        .as_str()
        .unwrap_or_else(|| panic!("应有推荐修订：{shown}"));
    confirm::write(|| {
        json(
            &[
                "library-verify",
                revision,
                "--target",
                "cursor",
                "--manual",
                "passed",
                "--json",
            ],
            &iso,
        )
    });
    let preview = json(
        &[
            "library-install",
            "notes-kit",
            "--target",
            "cursor",
            "--json",
        ],
        &iso,
    );
    assert_eq!(
        preview["items"][0]["status"], "ready",
        "唯一的 Cursor 应可安装：{preview}"
    );
}

fn path_as_saved(home: &Path, path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest).to_string_lossy().to_string(),
        None => path.to_string(),
    }
}

#[test]
fn tilde_path_is_the_detected_harness() {
    assert_single_cursor(|_| "~/.cursor/skills".to_string());
}

#[test]
fn trailing_separator_is_the_detected_harness() {
    assert_single_cursor(|home| {
        format!(
            "{}{}",
            home.join(".cursor").join("skills").display(),
            std::path::MAIN_SEPARATOR
        )
    });
}

#[cfg(windows)]
#[test]
fn forward_slashes_are_the_detected_harness() {
    assert_single_cursor(|home| {
        home.join(".cursor")
            .join("skills")
            .to_string_lossy()
            .replace('\\', "/")
    });
}

#[test]
fn another_directory_stays_a_separate_harness() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(iso.join("home").join(".cursor").join("skills")).unwrap();
    fs::write(iso.join(".skills-manager-isolation"), "").unwrap();
    let other = iso.join("home").join("work").join("skills");
    fs::create_dir_all(&other).unwrap();
    confirm::write(|| {
        json(
            &[
                "add-agent",
                "cursor",
                "--path",
                &other.to_string_lossy(),
                "--json",
            ],
            &iso,
        )
    });
    let agents = json(&["list-agents", "--json"], &iso);
    let cursors = agents
        .as_array()
        .unwrap()
        .iter()
        .filter(|agent| agent["type"] == "cursor")
        .count();
    assert_eq!(cursors, 2, "不同目录仍是两个 Harness：{agents}");
}
