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

    /// 除确认登记与登记所用的加密密钥（假钥匙串）外，整个隔离根的内容。
    fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        walkdir::WalkDir::new(&self.root)
            .into_iter()
            .map(Result::unwrap)
            .filter(|entry| !confirm::is_registry(entry.path()))
            .filter(|entry| !entry.path().starts_with(self.root.join("secrets")))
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

// ── 升级预览 ──────────────────────────────────────────────────────────

/// 换成另一个应用版本装下的样子：内容与安装记录都是那一版的。
fn installed_by_other_version(iso: &Iso, skill: &str, target: &str, version: &str) -> String {
    use sha2::{Digest, Sha256};
    let content = skill_md(skill, version, "另一版的说明");
    fs::write(iso.installed(target, skill).join("SKILL.md"), &content).unwrap();
    let path = iso.root.join("data/maintenance-skills.json");
    let mut store: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let record = store["installs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|record| record["skill"] == skill && record["target"] == target)
        .unwrap();
    record["version"] = json!(version);
    record["files"] = json!({"SKILL.md": format!("{:x}", Sha256::digest(content.as_bytes()))});
    fs::write(&path, store.to_string()).unwrap();
    content
}

fn installed_text(iso: &Iso, skill: &str, target: &str) -> String {
    fs::read_to_string(iso.installed(target, skill).join("SKILL.md")).unwrap()
}

#[test]
fn upgrade_is_previewed_then_applied_only_after_confirmation() {
    let iso = Iso::new();
    iso.install(&[
        (VARIANT, "claudeCode"),
        (VARIANT, "cursor"),
        (IMPORT, "cursor"),
    ]);
    let version = iso.json(&["maintenance-skills", "--json"])["skills"][0]["version"].clone();
    let old = installed_by_other_version(&iso, VARIANT, "claudeCode", "0.9.0");
    let status = iso.status(VARIANT, "claudeCode");
    assert_eq!(status["status"], "upgradable", "{status}");
    assert_eq!(status["installedVersion"], "0.9.0");

    // 不带目标：只列出可升级的那一项，给出版本与文件差异。
    let args = ["maintenance-skills-distribute", "--json"];
    let before = iso.snapshot();
    let first = iso.run(&args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_eq!(preview["items"].as_array().unwrap().len(), 1, "{preview}");
    let item = &preview["items"][0];
    assert_eq!(item["id"], format!("{VARIANT}@claudeCode"));
    assert_eq!(item["action"], "update");
    assert_eq!(item["fromVersion"], "0.9.0");
    assert_eq!(item["toVersion"], version);
    assert_eq!(item["diff"]["modified"], json!(["SKILL.md"]));
    assert_same(&before, &iso.snapshot(), "升级预览不得写入");
    assert_eq!(installed_text(&iso, VARIANT, "claudeCode"), old);

    let done = iso.json(&confirm::with_code(&args, &confirm::code_of(&first)));
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    assert_eq!(iso.status(VARIANT, "claudeCode")["status"], "current");
    assert_eq!(
        installed_text(&iso, VARIANT, "claudeCode"),
        installed_text(&iso, VARIANT, "cursor")
    );
    let names: Vec<_> = fs::read_dir(iso.skills_dir("claudeCode"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [VARIANT], "不得留下临时目录");
    // 没有可升级的项：说明清楚，不发确认码。
    let none = iso.json(&args);
    assert_eq!(none["status"], "previewOnly", "{none}");
    assert_eq!(none["items"], json!([]));
}

#[test]
fn newer_install_is_not_downgraded() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor")]);
    let newer = installed_by_other_version(&iso, VARIANT, "cursor", "99.0.0");
    let pair = format!("{VARIANT}=cursor");
    let preview = iso.json(&["maintenance-skills-distribute", "--target", &pair, "--json"]);
    assert_eq!(preview["status"], "previewOnly", "{preview}");
    assert_eq!(preview["items"][0]["action"], "keep");
    assert!(preview["items"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("不会降级"));
    assert_eq!(installed_text(&iso, VARIANT, "cursor"), newer);
}

/// 本机改过的安装与别人放的同名目录：默认不动；明确勾选后先备份再换。
#[test]
fn local_edits_and_foreign_directories_are_kept_unless_chosen_and_then_backed_up() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor")]);
    fs::write(
        iso.installed("cursor", VARIANT).join("SKILL.md"),
        "我改过的说明",
    )
    .unwrap();
    let foreign = iso.installed("trae", VARIANT);
    fs::create_dir_all(&foreign).unwrap();
    fs::write(
        foreign.join("SKILL.md"),
        skill_md(VARIANT, "3.0.0", "别人的"),
    )
    .unwrap();
    assert_eq!(iso.status(VARIANT, "cursor")["status"], "modified");
    assert_eq!(iso.status(VARIANT, "trae")["status"], "occupied");

    let pairs = [format!("{VARIANT}=cursor"), format!("{VARIANT}=trae")];
    let base = [
        "maintenance-skills-distribute",
        "--target",
        &pairs[0],
        "--target",
        &pairs[1],
        "--json",
    ];
    let preview = iso.json(&base);
    assert_eq!(preview["status"], "previewOnly", "默认不勾选：{preview}");
    for item in preview["items"].as_array().unwrap() {
        assert_eq!(item["action"], "replace");
        assert_eq!(item["defaultSelected"], false);
        assert_eq!(item["selectable"], true);
    }

    let id = format!("{VARIANT}@cursor");
    let mut args = base.to_vec();
    args.extend(["--select", &id]);
    let done = iso.write(&args);
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    let item = find(&done["items"], "id", &id);
    let backup = PathBuf::from(item["backup"].as_str().expect("应给出备份位置"));
    let saved: Vec<String> = walkdir::WalkDir::new(&backup)
        .into_iter()
        .filter_map(|entry| fs::read_to_string(entry.unwrap().path()).ok())
        .collect();
    assert!(saved.iter().any(|text| text == "我改过的说明"), "{saved:?}");
    assert_eq!(iso.status(VARIANT, "cursor")["status"], "current");
    assert_eq!(iso.status(VARIANT, "trae")["status"], "occupied");
    assert!(fs::read_to_string(foreign.join("SKILL.md"))
        .unwrap()
        .contains("别人的"));
}

/// 会换掉的本机目录里有可执行文件：外部入口只能提交申请。
#[test]
fn replacing_a_directory_with_executables_needs_desktop_approval() {
    let iso = Iso::new();
    let foreign = iso.installed("cursor", IMPORT);
    fs::create_dir_all(foreign.join("scripts")).unwrap();
    fs::write(foreign.join("SKILL.md"), skill_md(IMPORT, "1.0.0", "别的")).unwrap();
    fs::write(foreign.join("scripts/run.sh"), "#!/bin/sh\necho 1\n").unwrap();
    let before = iso.snapshot();
    let (pair, id) = (format!("{IMPORT}=cursor"), format!("{IMPORT}@cursor"));
    let args = [
        "maintenance-skills-distribute",
        "--target",
        &pair,
        "--select",
        &id,
        "--json",
    ];
    let first = iso.run(&args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(preview["status"], "needsApproval", "{preview}");
    assert!(
        preview["approval"]["reasons"]
            .to_string()
            .contains("run.sh"),
        "{preview}"
    );
    let mut submit = args.to_vec();
    submit.extend(["--preview-id", preview["previewId"].as_str().unwrap()]);
    let submitted: Value = serde_json::from_slice(&iso.run(&submit).stdout).unwrap();
    assert_eq!(submitted["status"], "pendingApproval", "{submitted}");
    assert!(submitted.get("confirmation").is_none(), "不得发确认码");
    assert_same(&before, &iso.snapshot(), "未批准前不得写入");
}

/// 写安装记录失败：那一项恢复原样，不留临时目录。
#[cfg(debug_assertions)]
#[test]
fn failed_upgrade_restores_the_previous_install() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor")]);
    let old = installed_by_other_version(&iso, VARIANT, "cursor", "0.9.0");
    let args = ["maintenance-skills-distribute", "--json"];
    let code = confirm::code_of(&iso.run(&args));
    let before = iso.snapshot();
    let output = iso
        .command(&confirm::with_code(&args, &code))
        .env(
            "SKILLS_MANAGER_TEST_FAIL_POINT",
            "maintenance-skills:record",
        )
        .output()
        .unwrap();
    assert!(!output.status.success(), "{}", text(&output));
    assert_same(&before, &iso.snapshot(), "失败后应恢复原样");
    assert_eq!(installed_text(&iso, VARIANT, "cursor"), old);
    assert_eq!(iso.status(VARIANT, "cursor")["status"], "upgradable");
}

// ── 移除 ──────────────────────────────────────────────────────────────

fn library_only(iso: &Iso) -> BTreeMap<String, Vec<u8>> {
    let mut files = iso.snapshot();
    files.retain(|path, _| path.starts_with("data/library"));
    assert!(!files.is_empty());
    files
}

#[test]
fn removing_only_uninstalls_the_chosen_copy() {
    let iso = Iso::new();
    iso.install(&[
        (VARIANT, "claudeCode"),
        (VARIANT, "cursor"),
        (IMPORT, "cursor"),
    ]);
    let user_skill = iso.skills_dir("cursor").join("my-own");
    fs::create_dir_all(&user_skill).unwrap();
    fs::write(
        user_skill.join("SKILL.md"),
        skill_md("my-own", "1.0.0", "自己的"),
    )
    .unwrap();
    let before = iso.snapshot();
    let library = library_only(&iso);
    let pair = format!("{VARIANT}=cursor");
    let args = ["maintenance-skills-distribute", "--remove", &pair, "--json"];
    let first = iso.run(&args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(preview["items"][0]["action"], "remove", "{preview}");
    assert_eq!(
        preview["items"][0]["defaultSelected"], false,
        "移除不默认勾选"
    );
    assert_eq!(preview["status"], "previewOnly", "{preview}");
    assert_same(&before, &iso.snapshot(), "预览不得写入");

    let id = format!("{VARIANT}@cursor");
    let mut chosen = args.to_vec();
    chosen.extend(["--select", &id]);
    let done = iso.write(&chosen);
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    assert_eq!(iso.status(VARIANT, "cursor")["status"], "notInstalled");
    assert!(!iso.installed("cursor", VARIANT).exists());
    assert_eq!(iso.status(VARIANT, "claudeCode")["status"], "current");
    assert_eq!(iso.status(IMPORT, "cursor")["status"], "current");
    assert_same(&library, &library_only(&iso), "移除不得影响资源库");
    // 只少了这一份与它的安装记录。
    let after = iso.snapshot();
    let changed: Vec<&String> = before
        .keys()
        .chain(after.keys().filter(|path| !before.contains_key(*path)))
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert_eq!(
        changed,
        [
            "data/maintenance-skills.json",
            &format!("home/.cursor/skills/{VARIANT}"),
            &format!("home/.cursor/skills/{VARIANT}/SKILL.md"),
        ]
    );
    let again = iso.json(&args);
    assert_eq!(again["items"][0]["action"], "keep", "{again}");
    assert_eq!(again["items"][0]["selectable"], false);
}

#[test]
fn removing_an_edited_copy_backs_it_up_and_foreign_directories_are_never_removed() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor")]);
    let edited = iso.installed("cursor", VARIANT);
    fs::write(edited.join("SKILL.md"), "我改过的说明").unwrap();
    let foreign = iso.installed("trae", VARIANT);
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("SKILL.md"), "别人的").unwrap();
    let pairs = [format!("{VARIANT}=cursor"), format!("{VARIANT}=trae")];
    let ids = [format!("{VARIANT}@cursor"), format!("{VARIANT}@trae")];
    let refused = iso.refused(&[
        "maintenance-skills-distribute",
        "--remove",
        &pairs[1],
        "--select",
        &ids[1],
        "--json",
    ]);
    assert!(refused.contains("不可执行"), "{refused}");
    let done = iso.write(&[
        "maintenance-skills-distribute",
        "--remove",
        &pairs[0],
        "--select",
        &ids[0],
        "--json",
    ]);
    let backup = PathBuf::from(done["items"][0]["backup"].as_str().unwrap());
    let kept = walkdir::WalkDir::new(backup)
        .into_iter()
        .filter_map(|entry| fs::read_to_string(entry.unwrap().path()).ok())
        .any(|text| text == "我改过的说明");
    assert!(kept, "移除前应先备份：{done}");
    assert!(!edited.exists());
    assert_eq!(
        fs::read_to_string(foreign.join("SKILL.md")).unwrap(),
        "别人的"
    );
}

/// 回退不动 Harness：回退前列出仍装着的维护 Skill 与移除命令；回退后迁移保护照旧拒绝写入。
#[test]
fn rollback_lists_the_leftover_installs_and_migration_protection_still_holds() {
    let iso = Iso::new();
    iso.install(&[(IMPORT, "cursor"), (VARIANT, "trae")]);
    let plan = iso.json(&["migration-rollback", "--json"]);
    let left = find(&plan["harnessInstalls"], "skill", IMPORT);
    assert_eq!(left["target"], "cursor", "{plan}");
    assert_eq!(left["linked"], false);
    let next = left["next"].as_str().unwrap();
    assert_eq!(
        next,
        format!("maintenance-skills-distribute --remove {IMPORT}=cursor")
    );
    // 列出的命令确实能移除它。
    let id = format!("{IMPORT}@cursor");
    let mut args: Vec<&str> = next.split(' ').collect();
    args.extend(["--select", &id, "--json"]);
    assert_eq!(iso.write(&args)["summary"]["succeeded"], 1);

    iso.write(&["migration-rollback", "--yes", "--json"]);
    let before = iso.snapshot();
    for (flag, pair) in [
        ("--target", format!("{IMPORT}=cursor")),
        ("--remove", format!("{VARIANT}=trae")),
    ] {
        let error = iso.refused(&["maintenance-skills-distribute", flag, &pair, "--json"]);
        assert!(error.contains("请先完成迁移"), "{error}");
    }
    assert_same(&before, &iso.snapshot(), "未迁移时不得写入");
    assert!(iso.installed("trae", VARIANT).join("SKILL.md").is_file());
}
