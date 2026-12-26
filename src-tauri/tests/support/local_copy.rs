//! 本地副本与批量登记用例共用的隔离环境：每个用例一份临时目录，绝不碰真实 Harness。
#![allow(dead_code)]

use crate::{
    confirm::{self, Entry},
    native_path::native,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");

pub struct Iso {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Iso {
    pub fn new() -> Self {
        let iso = Self::bare();
        fs::create_dir_all(iso.path("home/.claude/skills")).unwrap();
        fs::create_dir_all(iso.path("home/.cursor/skills")).unwrap();
        iso
    }

    /// 没有任何工具痕迹的隔离环境。
    pub fn bare() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = native(temp.path().join("iso"));
        for dir in [
            "home/.config",
            "home/.local/share",
            "home/.cache",
            "home/AppData/Roaming",
            "home/AppData/Local",
            "data/webview",
            "hub",
            "tmp",
            "secrets",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join(".skills-manager-isolation"), "").unwrap();
        Self { _temp: temp, root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        native(self.root.join(relative))
    }

    pub fn home(&self, relative: &str) -> PathBuf {
        self.path(&format!("home/{relative}"))
    }

    pub fn claude(&self, name: &str) -> PathBuf {
        self.home(&format!(".claude/skills/{name}"))
    }

    pub fn cursor(&self, name: &str) -> PathBuf {
        self.home(&format!(".cursor/skills/{name}"))
    }

    pub fn write_skill(&self, dir: &Path, name: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: {name} 描述\nversion: \"1.0.0\"\n---\n\n{body}\n"
            ),
        )
        .unwrap();
    }

    pub fn run_with(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        Command::new(BIN)
            .args(args)
            .env("SKILLS_MANAGER_ISOLATION_ROOT", &self.root)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
            .envs(envs.iter().copied())
            .entry_output()
            .expect("启动程序失败")
    }

    pub fn text(&self, args: &[&str]) -> String {
        let output = self.run_with(args, &[]);
        assert!(output.status.success(), "{args:?}：{}", stderr(&output));
        String::from_utf8_lossy(&output.stdout).to_string()
    }

    pub fn json(&self, args: &[&str]) -> Value {
        parse(&self.run_with(args, &[]), args)
    }

    /// 预期成功的写入：预览后由本人确认，再真正执行。
    pub fn write_json(&self, args: &[&str], envs: &[(&str, &str)]) -> Value {
        parse(&confirm::write(|| self.run_with(args, envs)), args)
    }

    pub fn refused(&self, args: &[&str]) -> String {
        let output = self.run_with(args, &[]);
        assert!(!output.status.success(), "{args:?} 应被拒绝");
        stderr(&output)
    }

    pub fn installs(&self) -> Value {
        self.json(&["library-installs", "--json"])
    }

    pub fn copies(&self, listing: &Value) -> Vec<Value> {
        listing["localCopies"]
            .as_array()
            .unwrap_or_else(|| panic!("缺少 localCopies：{listing}"))
            .clone()
    }

    pub fn copy(&self, listing: &Value, path: &Path) -> Value {
        self.copies(listing)
            .into_iter()
            .find(|copy| copy["path"].as_str() == Some(path.to_string_lossy().as_ref()))
            .unwrap_or_else(|| panic!("没有列出 {}：{listing}", path.display()))
    }

    pub fn scan(&self) -> Value {
        self.json(&["harness-scan", "--json"])
    }

    pub fn take_over_all(&self) {
        let scan = self.scan();
        let mut args = vec!["harness-takeover"];
        for skill in scan["skills"].as_array().unwrap() {
            args.extend(["--select", skill["id"].as_str().unwrap()]);
        }
        args.push("--json");
        assert!(args.len() > 2, "没有扫描到可接管的：{scan}");
        self.write_json(&args, &[]);
    }

    /// 把某个同名副本接管成独立 Skill。
    pub fn take_over_as(&self, path: &Path, name: &str) {
        let scan = self.scan();
        let id = scan["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|skill| {
                skill["copies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|copy| copy["path"].as_str() == Some(path.to_string_lossy().as_ref()))
            })
            .unwrap_or_else(|| panic!("没有扫描到 {}：{scan}", path.display()))["id"]
            .as_str()
            .unwrap()
            .to_string();
        let decision = format!("{id}=separate:{name}");
        self.write_json(
            &[
                "harness-takeover",
                "--select",
                &id,
                "--decide",
                &decision,
                "--json",
            ],
            &[],
        );
    }

    pub fn migrate(&self) {
        let preview = self.json(&["migration-preview", "--json"]);
        let id = preview["previewId"].as_str().unwrap();
        self.write_json(&["migration-confirm", "--preview-id", id, "--json"], &[]);
    }

    pub fn hide(&self, target: &str) {
        let listing = self.installs();
        let id = listing["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|harness| harness["target"] == target)
            .unwrap()["agentId"]
            .as_str()
            .unwrap()
            .to_string();
        confirm::write(|| self.run_with(&["hide-agent", &id], &[]));
    }

    /// 直接写进本机设置：用来造出命令行不会接受的坏目录。
    pub fn add_custom_harness(&self, id: &str, name: &str, skills_path: &Path) {
        let file = self.path("data/state.json");
        let mut state: Value = fs::read(&file)
            .ok()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .unwrap_or_else(|| json!({}));
        if !state["agents"].is_array() {
            state["agents"] = json!([]);
        }
        state["agents"].as_array_mut().unwrap().push(json!({
            "id": id,
            "name": name,
            "type": "custom",
            "skillsPath": skills_path.to_string_lossy(),
        }));
        fs::write(file, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    }

    /// 接管登记表里每个目录名的状态。
    pub fn takeover_states(&self) -> BTreeMap<String, String> {
        let registry: Value =
            serde_json::from_slice(&fs::read(self.path("data/harness-takeovers.json")).unwrap())
                .unwrap();
        registry["copies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|copy| {
                let dir = Path::new(copy["path"].as_str().unwrap())
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string();
                (dir, copy["status"].as_str().unwrap().to_string())
            })
            .collect()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn parse(output: &Output, args: &[&str]) -> Value {
    assert!(
        output.status.success(),
        "{args:?} 应成功：{}",
        stderr(output)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{args:?}：{error}\n{}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

/// 全部文件内容与链接指向；链接只记目标，不跟随。
pub fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap();
                out.insert(path, target.to_string_lossy().as_bytes().to_vec());
            } else if meta.is_dir() {
                out.insert(path.clone(), b"dir".to_vec());
                stack.push(path);
            } else {
                out.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[cfg(unix)]
pub fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Windows 上一律用目录联接：和负责人机器上的情形一致，也不需要额外权限。
#[cfg(windows)]
pub fn link_dir(target: &Path, link: &Path) {
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(native(link.to_path_buf()))
        .arg(native(target.to_path_buf()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "建立目录联接失败：{}",
        link.display()
    );
}
