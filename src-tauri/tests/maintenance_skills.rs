//! 工单 29：内置维护 Skill（创建变体、导入归并）的安装、升级与引导流程。
//! 全部经真实程序操作，只用临时隔离根里的合成数据。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_s3.rs"]
mod local_s3;

use confirm::Entry;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const VARIANT: &str = "skills-manager-variant";
const IMPORT: &str = "skills-manager-import";
const TARGETS: [(&str, &str, &str); 3] = [
    ("claudeCode", "Claude Code", ".claude"),
    ("cursor", "Cursor", ".cursor"),
    ("trae", "Trae", ".trae"),
];

struct Iso {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Iso {
    /// Claude Code、Cursor、Trae 三个 Harness；资源库已初始化，内有一个 pdf-tools。
    fn new() -> Self {
        let iso = Self::unmigrated();
        let preview = iso.json(&["migration-preview", "--json"]);
        let id = preview["previewId"].as_str().unwrap().to_string();
        iso.write(&["migration-confirm", "--preview-id", &id, "--json"]);
        iso.add("pdf-tools", "1.2.0", "正文");
        iso
    }

    fn unmigrated() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("iso");
        for dir in ["data", "hub", "src", "work", "tmp"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join(".skills-manager-isolation"), "").unwrap();
        let agents: Vec<Value> = TARGETS
            .iter()
            .map(|(target, name, dir)| {
                let skills = root.join("home").join(dir).join("skills");
                fs::create_dir_all(&skills).unwrap();
                json!({
                    "id": format!("{target}:{}", skills.display()),
                    "name": name,
                    "type": target,
                    "skillsPath": skills.to_string_lossy(),
                })
            })
            .collect();
        fs::write(
            root.join("data/state.json"),
            json!({ "agents": agents }).to_string(),
        )
        .unwrap();
        Self { _temp: temp, root }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .env("SKILLS_MANAGER_ISOLATION_ROOT", &self.root)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
            .env_remove("SKILLS_MANAGER_TEST_NOW");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).entry_output().expect("启动程序失败")
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}：{}", text(&output));
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?} 应输出 JSON：{error}"))
    }

    fn refused(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success(), "{args:?} 应被拒绝");
        text(&output)
    }

    /// 预期成功的业务写入：走完预览与确认。
    fn write(&self, args: &[&str]) -> Value {
        confirm::write(|| self.json(args))
    }

    fn source(&self, dir: &str, name: &str, version: &str, body: &str) -> PathBuf {
        let path = self.root.join("src").join(dir);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("SKILL.md"), skill_md(name, version, body)).unwrap();
        path
    }

    fn add(&self, name: &str, version: &str, body: &str) -> String {
        let source = self.source(&format!("{name}-{version}"), name, version, body);
        let added = self.write(&["library-add", source.to_str().unwrap(), "--json"]);
        added["revision"].as_str().unwrap().to_string()
    }

    fn skills_dir(&self, target: &str) -> PathBuf {
        let (_, _, dir) = TARGETS.iter().find(|(id, _, _)| *id == target).unwrap();
        self.root.join("home").join(dir).join("skills")
    }

    fn installed(&self, target: &str, skill: &str) -> PathBuf {
        self.skills_dir(target).join(skill)
    }

    fn install(&self, pairs: &[(&str, &str)]) -> Value {
        let pairs: Vec<String> = pairs.iter().map(|(s, t)| format!("{s}={t}")).collect();
        let mut args = vec!["maintenance-skills-distribute"];
        for pair in &pairs {
            args.extend(["--target", pair]);
        }
        args.push("--json");
        self.write(&args)
    }

    fn status(&self, skill: &str, target: &str) -> Value {
        let list = self.json(&["maintenance-skills", "--json"]);
        find(&list["skills"], "name", skill)["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["target"] == target)
            .unwrap_or_else(|| panic!("缺少 {target}：{list}"))
            .clone()
    }

    /// 除确认登记外整个隔离根的内容。
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        walkdir::WalkDir::new(&self.root)
            .into_iter()
            .map(Result::unwrap)
            .filter(|entry| !confirm::is_registry(entry.path()))
            .filter(|entry| !entry.path().ends_with("secrets"))
            .map(|entry| {
                let path = entry.path().strip_prefix(&self.root).unwrap();
                let bytes = fs::read(entry.path()).unwrap_or_default();
                (path.to_string_lossy().replace('\\', "/"), bytes)
            })
            .collect()
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn skill_md(name: &str, version: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: 合成技能\nversion: \"{version}\"\n---\n\n{body}\n")
}

fn find<'a>(list: &'a Value, key: &str, value: &str) -> &'a Value {
    list.as_array()
        .unwrap_or_else(|| panic!("应为数组：{list}"))
        .iter()
        .find(|item| item[key] == value)
        .unwrap_or_else(|| panic!("找不到 {key}={value}：{list}"))
}

fn assert_same(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>, why: &str) {
    let changed: Vec<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(changed.is_empty(), "{why}；发生变化的路径：{changed:?}");
}

/// 真实 Claude Code 在隔离用户目录里实际加载到的 Skill 名；本机没有时返回 None。
fn claude_skills(iso: &Iso) -> Option<Vec<String>> {
    let name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::env::var_os("SM_TEST_CLAUDE")
        .map(PathBuf::from)
        .into_iter()
        .chain(std::env::split_paths(&path).map(|dir| dir.join(name)));
    let binary = paths.into_iter().find(|path| path.is_file())?;
    let args = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--tools",
        "",
        "--strict-mcp-config",
        "--no-session-persistence",
        "noop",
    ];
    let mut command =
        skill_sync_manager_lib::variant_verification::isolated_command(&binary, &args, &iso.root)
            .unwrap();
    let mut child = command
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动隔离 Claude Code 失败");
    let stdout = BufReader::new(child.stdout.take().unwrap());
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in stdout.lines().map_while(Result::ok) {
            let value: Value = serde_json::from_str(&line).unwrap_or_default();
            if value["subtype"] == "init" {
                let _ = send.send(value);
                return;
            }
        }
    });
    let init = receive.recv_timeout(Duration::from_secs(90));
    let _ = child.kill();
    let _ = child.wait();
    let init = init.expect("Claude Code 应输出 system init");
    Some(
        init["skills"]
            .as_array()
            .expect("init.skills")
            .iter()
            .map(|skill| skill.as_str().unwrap().to_string())
            .collect(),
    )
}

/// 首条验收：勾选安装后被真实 Harness 识别，显示已安装版本，且不进资源库、分类与同步。
#[test]
fn chosen_skill_is_installed_recognized_and_stays_out_of_the_library_and_sync() {
    let iso = Iso::new();
    let before = iso.snapshot();
    let list = iso.json(&["maintenance-skills", "--json"]);
    let names: Vec<&str> = list["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [VARIANT, IMPORT]);
    assert_eq!(iso.status(VARIANT, "claudeCode")["status"], "notInstalled");

    let pair = format!("{VARIANT}=claudeCode");
    let args = ["maintenance-skills-distribute", "--target", &pair, "--json"];
    let first = iso.run(&args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_eq!(preview["items"][0]["action"], "install");
    assert_same(&before, &iso.snapshot(), "未确认前不得写入");
    let code = confirm::code_of(&first);
    let done = iso.json(&confirm::with_code(&args, &code));
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");

    let status = iso.status(VARIANT, "claudeCode");
    let version = find(&list["skills"], "name", VARIANT)["version"].clone();
    assert_eq!(status["status"], "current", "{status}");
    assert_eq!(status["installedVersion"], version);
    assert!(iso
        .installed("claudeCode", VARIANT)
        .join("SKILL.md")
        .is_file());
    assert_eq!(iso.status(IMPORT, "claudeCode")["status"], "notInstalled");
    assert_eq!(iso.status(VARIANT, "cursor")["status"], "notInstalled");
    // 除了 Harness 里的这一份和本机安装记录，其他都没变。
    let after = iso.snapshot();
    let touched: Vec<&String> = after
        .iter()
        .filter(|(path, bytes)| before.get(*path) != Some(bytes))
        .map(|(path, _)| path)
        .collect();
    assert_eq!(
        touched,
        [
            "data/maintenance-skills.json",
            &format!("home/.claude/skills/{VARIANT}"),
            &format!("home/.claude/skills/{VARIANT}/SKILL.md"),
        ]
    );
    // 资源库、待分类、接管扫描里都没有它。
    for args in [
        vec!["library-list", "--json"],
        vec!["library-list", "--uncategorized", "--json"],
        vec!["library-categories", "--json"],
        vec!["harness-scan", "--json"],
        vec!["library-installs", "--json"],
    ] {
        let value = iso.json(&args);
        let skills = value["skills"].to_string() + &value["installs"].to_string();
        assert!(!skills.contains(VARIANT), "{args:?} 不应出现：{value}");
    }
    match claude_skills(&iso) {
        Some(skills) => assert!(skills.iter().any(|skill| skill == VARIANT), "{skills:?}"),
        None => eprintln!("T4 未验证：本机没有 claude"),
    }
}

/// 真实同步一次：远端只有资源库内容，没有维护 Skill 与它的安装记录。
#[test]
fn maintenance_skills_are_not_synced() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor"), (IMPORT, "cursor")]);
    let s3 = local_s3::LocalS3::start(
        &iso.root.join("../s3"),
        &["demo"],
        &[("p29-ak", "p29-sk")],
        local_s3::Policy::default(),
    );
    let with_keys = |args: &[&str]| {
        let mut command = iso.command(args);
        command.env("P29_AK", "p29-ak").env("P29_SK", "p29-sk");
        command
    };
    let config = [
        "library-sync-config",
        "--endpoint",
        &s3.endpoint,
        "--bucket",
        "demo",
        "--encrypt",
        "off",
        "--access-key-id-env",
        "P29_AK",
        "--secret-access-key-env",
        "P29_SK",
        "--json",
    ];
    confirm::write(|| with_keys(&config).entry_output()).unwrap();
    let output = with_keys(&["library-sync", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let mut remote = String::new();
    for entry in walkdir::WalkDir::new(s3.bucket_dir("demo")) {
        let entry = entry.unwrap();
        remote.push_str(&entry.path().to_string_lossy());
        remote.push_str(&String::from_utf8_lossy(
            &fs::read(entry.path()).unwrap_or_default(),
        ));
    }
    assert!(remote.contains("pdf-tools"), "资源库内容应已同步");
    for name in [VARIANT, IMPORT, "maintenance-skills"] {
        assert!(!remote.contains(name), "远端不应出现 {name}");
    }
}
