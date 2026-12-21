//! 集成 12（Win2）：没有符号链接权限时改建目录联接，联接工具自己的提示不得混进程序输出。
//! 只驱动真实程序子进程；全部路径在测试临时目录的隔离根内。
#![cfg(windows)]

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
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", "distribution:link")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .entry_output()
        .expect("启动程序失败")
}

fn json(output: &Output, label: &str) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{label} 应成功：{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("{label} 的标准输出应只有 JSON：{error}\n{stdout}"))
}

/// 在 trae 上安装 notes-kit，返回确认结果里的唯一一项。
fn install_on_trae(add_agent: &[&str]) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    let source = iso.join("inbox").join("notes-kit");
    fs::create_dir_all(&source).unwrap();
    fs::write(iso.join(".skills-manager-isolation"), "").unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: notes-kit\ndescription: 合成技能\nversion: \"1.0.0\"\n---\n\n正文\n",
    )
    .unwrap();

    json(&run(&["library-list", "--json"], &iso), "library-list");
    assert!(confirm::write(|| run(add_agent, &iso)).status.success());
    json(
        &confirm::write(|| run(&["library-add", &source.to_string_lossy(), "--json"], &iso)),
        "library-add",
    );
    let shown = json(
        &run(&["library-show", "notes-kit", "--json"], &iso),
        "library-show",
    );
    let revision = shown["variants"][0]["recommended"]["revision"]
        .as_str()
        .unwrap_or_else(|| panic!("应有推荐修订：{shown}"));
    json(
        &confirm::write(|| {
            run(
                &[
                    "library-verify",
                    revision,
                    "--target",
                    "trae",
                    "--manual",
                    "passed",
                    "--json",
                ],
                &iso,
            )
        }),
        "library-verify",
    );

    let install = ["library-install", "notes-kit", "--target", "trae"];
    let preview = json(
        &run(&[&install[..], &["--json"]].concat(), &iso),
        "library-install 预览",
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirmed = json(
        &confirm::write(|| {
            run(
                &[&install[..], &["--preview-id", preview_id, "--json"]].concat(),
                &iso,
            )
        }),
        "library-install 确认",
    );
    confirmed["items"][0].clone()
}

#[test]
fn junction_install_keeps_json_output_clean() {
    let item = install_on_trae(&["add-agent", "trae"]);
    assert_eq!(item["method"], "junction", "{item}");
    assert_eq!(item["result"], "succeeded", "{item}");
}

/// mklink 会把路径里的 /skills 当成开关；换写法不得悄悄退成复制安装。
#[test]
fn forward_slashes_in_harness_path_still_install_by_junction() {
    let item = install_on_trae(&["add-agent", "trae", "--path", "~/.trae/skills"]);
    assert_eq!(item["method"], "junction", "{item}");
    assert_eq!(item["result"], "succeeded", "{item}");
}
