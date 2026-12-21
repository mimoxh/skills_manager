//! 集成 12（Win2）：没有符号链接权限时改建目录联接，联接工具自己的提示不得混进程序输出。
//! 只驱动真实程序子进程；全部路径在测试临时目录的隔离根内。
#![cfg(windows)]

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
        .output()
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

#[test]
fn junction_install_keeps_json_output_clean() {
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
    assert!(run(&["add-agent", "trae"], &iso).status.success());
    json(
        &run(&["library-add", &source.to_string_lossy(), "--json"], &iso),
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
        &run(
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
        ),
        "library-verify",
    );

    let install = ["library-install", "notes-kit", "--target", "trae"];
    let preview = json(
        &run(&[&install[..], &["--json"]].concat(), &iso),
        "library-install 预览",
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirmed = json(
        &run(
            &[&install[..], &["--preview-id", preview_id, "--json"]].concat(),
            &iso,
        ),
        "library-install 确认",
    );
    let item = &confirmed["items"][0];
    assert_eq!(item["method"], "junction", "{confirmed}");
    assert_eq!(item["result"], "succeeded", "{confirmed}");
}
