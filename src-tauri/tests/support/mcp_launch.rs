//! 命令行只给出遮盖后的 MCP 参数，资源库里的真实值要从「本人确认后 Harness 会读到什么」来核对。
//!
//! 在整份隔离根的副本里，用正式分发把服务写进一个空白 Harness；原隔离根只读，不影响正在验证的同步过程。
#![allow(dead_code)]

use crate::confirm::{self, Entry};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// `server` 写进空白 Harness 后，客户端配置里的启动参数。
pub fn launched_args(iso: &Path, server: &str) -> Vec<String> {
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("iso");
    copy_tree(iso, &copy);
    let probe = copy.join("home/probe");
    fs::create_dir_all(probe.join("skills")).unwrap();
    let config = probe.join("mcp.json");
    let run = |args: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"))
            .args(args)
            .env("SKILLS_MANAGER_ISOLATION_ROOT", &copy)
            .env("PATH", "/usr/bin:/bin")
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
            .entry_output()
            .expect("启动程序失败");
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        assert!(
            output.status.success(),
            "{args:?}：{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{args:?}：{error}：{stdout}"))
    };
    let harness = confirm::write(|| {
        run(&[
            "add-agent",
            "custom",
            "--name",
            "Probe",
            "--path",
            &probe.join("skills").to_string_lossy(),
            "--mcp-config",
            &config.to_string_lossy(),
            "--mcp-format",
            "claude",
            "--json",
        ])
    });
    assert!(!config.exists(), "核对用的 Harness 应是空白的");
    let pair = format!("{server}=custom:{}", harness["id"].as_str().unwrap());
    let args = ["library-mcp-distribute", "--target", &pair, "--json"];
    let preview = run(&args);
    assert_eq!(
        preview["items"].as_array().map(Vec::len),
        Some(1),
        "{preview}"
    );
    let id = preview["previewId"].as_str().unwrap();
    let done = confirm::write(|| run(&[&args[..], &["--preview-id", id]].concat()));
    assert_eq!(done["items"][0]["result"], "succeeded", "{done}");
    let written: Value = serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    serde_json::from_value(written["mcpServers"][server]["args"].clone())
        .unwrap_or_else(|_| panic!("Harness 里应有 {server}：{written}"))
}

/// 命令行列出这个服务时：调用成功、服务在列、`args[index]` 是占位，正文和报错里都没有原值。
pub fn assert_listed_masked(iso: &Path, server: &str, index: usize, raw: &str) {
    for json in [true, false] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"));
        command
            .arg("list-library-mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR");
        if json {
            command.arg("--json");
        }
        let output = command.entry_output().expect("启动程序失败");
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let all = format!("{stdout}{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{all}");
        assert!(stdout.contains(server), "应列出 {server}：{all}");
        assert!(!all.contains(raw), "命令行交出了 {server} 的原值：{all}");
        if json {
            let list: Value = serde_json::from_str(&stdout).unwrap();
            let entry = list
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == server)
                .unwrap();
            assert_eq!(entry["args"][index], format!("<hidden:args[{index}]>"));
        }
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (source, target): (PathBuf, PathBuf) = (entry.path(), to.join(entry.file_name()));
        let kind = fs::symlink_metadata(&source).unwrap().file_type();
        assert!(
            !kind.is_symlink(),
            "副本里不应有链接：{}",
            source.display()
        );
        if kind.is_dir() {
            copy_tree(&source, &target);
        } else {
            fs::copy(&source, &target).unwrap();
        }
    }
}
