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
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Duration,
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const VARIANT: &str = "skills-manager-variant";
const IMPORT: &str = "skills-manager-import";
const ALL: [&str; 5] = [VARIANT, IMPORT, UPDATE, CLASSIFY, MCP];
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
    assert_eq!(names, ALL);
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
    iso.install(&ALL.map(|name| (name, "cursor")));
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
    for name in ALL.into_iter().chain(["maintenance-skills"]) {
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

/// 预览之后目标目录变了：原来的确认码与预览编号都不能再用。
#[test]
fn a_target_changed_after_the_preview_is_left_alone() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor")]);
    installed_by_other_version(&iso, VARIANT, "cursor", "0.9.0");
    let args = ["maintenance-skills-distribute", "--json"];
    let first = iso.run(&args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    let id = preview["previewId"].as_str().unwrap();
    let code = confirm::code_of(&first);
    // 另一版旧内容：仍可升级，但已不是预览过的那一份。
    installed_by_other_version(&iso, VARIANT, "cursor", "0.8.0");
    let before = iso.snapshot();
    iso.refused(&confirm::with_code(&args, &code));
    let error = iso.refused(&[
        "maintenance-skills-distribute",
        "--preview-id",
        id,
        "--json",
    ]);
    assert!(error.contains("预览"), "{error}");
    assert_same(&before, &iso.snapshot(), "过期预览不得写入");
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

// ── stdio MCP ─────────────────────────────────────────────────────────

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Iso) -> Self {
        let mut session = Self::raw(iso);
        // 首次列出 Harness 时，现有逻辑会把中枢登记进 state.json；先做掉，不算进后面的比较。
        session.ok("list_agents", json!({}));
        session
    }

    fn raw(iso: &Iso) -> Self {
        Self::spawn(iso.command(&["mcp"]))
    }

    fn spawn(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 MCP 失败");
        Self {
            stdin: child.stdin.take().unwrap(),
            stdout: BufReader::new(child.stdout.take().unwrap()),
            child,
            next_id: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
        .unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}：{line}"))
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
    }

    fn ok(&mut self, tool: &str, arguments: Value) -> Value {
        let response = self.call(tool, arguments);
        assert_eq!(response["result"]["isError"], false, "{tool}：{response}");
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    /// 拒绝原因：工具错误结果或 JSON-RPC 错误里的文字。
    fn refused(&mut self, tool: &str, arguments: Value) -> String {
        let response = self.call(tool, arguments);
        if let Some(message) = response["error"]["message"].as_str() {
            return message.to_string();
        }
        assert_eq!(
            response["result"]["isError"], true,
            "{tool} 应被拒绝：{response}"
        );
        response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// 照维护 Skill 的「确认」一节：先预览，用户同意后以同样的参数回传确认码。
    fn confirmed(&mut self, tool: &str, arguments: Value) -> Value {
        let preview = self.ok(tool, arguments.clone());
        assert_eq!(preview["status"], "needsConfirmation", "{tool}：{preview}");
        self.ok(tool, with_mcp_code(&arguments, &preview))
    }

    fn tools(&mut self) -> Vec<String> {
        self.request("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn with_mcp_code(arguments: &Value, preview: &Value) -> Value {
    let mut arguments = arguments.clone();
    let code = preview["confirmation"]["code"].as_str();
    arguments["confirm_code"] = json!(code.unwrap_or_else(|| panic!("应返回确认码：{preview}")));
    arguments
}

#[test]
fn external_agents_install_maintenance_skills_through_the_same_confirmation() {
    let iso = Iso::new();
    let mut mcp = McpSession::start(&iso);
    let before = iso.snapshot();
    assert_eq!(
        mcp.ok("list_maintenance_skills", json!({})),
        iso.json(&["maintenance-skills", "--json"])
    );
    let request = json!({"targets": [format!("{IMPORT}=trae")]});
    let preview = mcp.ok("distribute_maintenance_skills", request.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_same(&before, &iso.snapshot(), "预览不得写入");

    // 换了目标的确认码无效。
    let mut other = with_mcp_code(&request, &preview);
    other["targets"] = json!([format!("{VARIANT}=trae")]);
    mcp.refused("distribute_maintenance_skills", other);
    assert_same(&before, &iso.snapshot(), "换参数不得写入");

    let preview = mcp.ok("distribute_maintenance_skills", request.clone());
    let confirm = with_mcp_code(&request, &preview);
    let done = mcp.ok("distribute_maintenance_skills", confirm.clone());
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    let after = iso.snapshot();
    let reason = mcp.refused("distribute_maintenance_skills", confirm);
    assert!(reason.contains("已使用"), "{reason}");
    assert_same(&after, &iso.snapshot(), "重放不得写入");
}

// ── 内置名称不参与普通 Skill 的管理 ───────────────────────────────────

#[test]
fn maintenance_skills_cannot_enter_the_library_or_the_old_hub_list() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor"), (IMPORT, "cursor")]);
    let library = library_only(&iso);
    let installed = iso.installed("cursor", VARIANT);
    let installed = installed.to_str().unwrap();
    let error = iso.refused(&["library-add", installed, "--json"]);
    assert!(error.contains("内置的维护 Skill"), "{error}");
    let error = iso.refused(&["library-import", installed, "--select", ".", "--json"]);
    assert!(error.contains("内置的维护 Skill"), "{error}");
    // 把已有 Skill 另存成内置名称也不行。
    let same = iso.source("again", "pdf-tools", "9.0.0", "另一份");
    let decide = format!(".=separate:{VARIANT}");
    let error = iso.refused(&[
        "library-import",
        same.to_str().unwrap(),
        "--select",
        ".",
        "--decide",
        &decide,
        "--json",
    ]);
    assert!(error.contains("内置的维护 Skill"), "{error}");
    assert_same(&library, &library_only(&iso), "资源库不得变化");

    let old_list = text(&iso.run(&["list-skills", "--json"]));
    assert!(!old_list.contains(VARIANT), "{old_list}");
    assert!(!old_list.contains(IMPORT), "{old_list}");
}

// ── 按维护 Skill 的正文操作 ───────────────────────────────────────────

/// 外部 Agent 实际读到的正文（装在 Harness 里的那一份）：用到的工具都在「先检查工具」里，
/// 而且真实的 tools/list 全部提供。
fn required_tools(iso: &Iso, mcp: &mut McpSession, skill: &str, target: &str) {
    let available = mcp.tools();
    let text = installed_text(iso, skill, target);
    let section = text
        .split("\n## ")
        .find(|section| section.starts_with("先检查工具"))
        .expect("应先检查工具");
    assert!(section.contains("停止所有写入"), "{section}");
    let listed: Vec<String> = section
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect();
    // 正文其他地方提到的工具也必须在清单里。
    let mut names: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
    names.retain(|name| {
        ["_library_", "_draft", "_change_", "_maintenance_"]
            .iter()
            .any(|part| name.contains(part))
    });
    let used = text.split('`').skip(1).step_by(2);
    names.extend(used.filter(|name| available.iter().any(|tool| tool == name)));
    for name in names {
        assert!(listed.iter().any(|tool| tool == name), "清单缺少 {name}");
    }
    assert!(listed.len() > 3);
    for tool in listed {
        assert!(available.contains(&tool), "MCP 没有 {tool}");
    }
}

fn revision_of(skill: &Value, variant: &str) -> String {
    let versions = find(&skill["variants"], "name", variant)["versions"].clone();
    versions.as_array().unwrap().last().unwrap()["revisions"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["revision"]
        .as_str()
        .unwrap()
        .to_string()
}

fn accept_draft(iso: &Iso, id: &str, target: &str) {
    iso.json(&[
        "draft-verify",
        id,
        "--target",
        target,
        "--manual",
        "passed",
        "--json",
    ]);
}

fn outside_drafts(iso: &Iso) -> BTreeMap<String, Vec<u8>> {
    let mut files = iso.snapshot();
    files.retain(|path, _| !path.starts_with("data/drafts") && !path.starts_with("tmp"));
    files
}

#[test]
fn variant_skill_flow_edits_only_drafts_and_confirms_library_and_install_separately() {
    let iso = Iso::new();
    iso.install(&[(VARIANT, "cursor")]);
    let mut mcp = McpSession::start(&iso);
    required_tools(&iso, &mut mcp, VARIANT, "cursor");

    // 选原版、建草稿、只在草稿里改。
    assert!(mcp
        .ok("list_library_skills", json!({}))
        .to_string()
        .contains("pdf-tools"));
    let skill = mcp.ok("get_library_skill", json!({"name": "pdf-tools"}));
    let original = revision_of(&skill, "general");
    let outside = outside_drafts(&iso);
    let draft = mcp.ok("create_draft", json!({"revision": original}));
    let id = draft["id"].as_str().unwrap().to_string();
    let content = skill_md("pdf-tools", "1.3.0", "给 Cursor 改写的正文");
    mcp.ok(
        "write_draft_file",
        json!({"id": id, "path": "SKILL.md", "content": content}),
    );

    // 逐个目标验证；人工验收由本人完成。验证后再改，结论作废。
    let request = json!({"id": id, "variant": "for-cursor", "targets": ["cursor"]});
    let step = mcp.ok("verify_draft", json!({"id": id, "target": "cursor"}));
    assert_eq!(step["status"], "pending", "{step}");
    mcp.refused("promote_draft", request.clone());
    accept_draft(&iso, &id, "cursor");
    assert_eq!(
        mcp.ok("promote_draft", request.clone())["status"],
        "needsConfirmation"
    );
    let content = content.replace("改写的正文", "再次改写的正文");
    mcp.ok(
        "write_draft_file",
        json!({"id": id, "path": "SKILL.md", "content": content}),
    );
    mcp.refused("promote_draft", request.clone());
    accept_draft(&iso, &id, "cursor");
    let wrong = json!({"id": id, "variant": "for-trae", "targets": ["trae"]});
    mcp.refused("promote_draft", wrong);
    assert_same(&outside, &outside_drafts(&iso), "入库前只能写草稿");

    let promoted = mcp.confirmed("promote_draft", request);
    let revision = promoted["revision"].as_str().unwrap().to_string();
    let skill = mcp.ok("get_library_skill", json!({"name": "pdf-tools"}));
    assert_eq!(revision_of(&skill, "general"), original, "原版修订不变");
    assert_eq!(revision_of(&skill, "for-cursor"), revision);
    for (path, bytes) in outside
        .iter()
        .filter(|(path, _)| path.starts_with("data/library/revisions/"))
    {
        assert_eq!(iso.snapshot().get(path), Some(bytes), "原版被改动：{path}");
    }

    // 入库没有安装；安装另走一次预览与确认，没验证过的目标装不了。
    for target in ["claudeCode", "cursor", "trae"] {
        assert!(!iso.installed(target, "pdf-tools").exists());
    }
    let to = |target: &str| json!({"name": "pdf-tools", "targets": [target]});
    let blocked = mcp.call("distribute_library_skill", to("trae"));
    assert!(!blocked.to_string().contains("needsConfirmation"));
    assert!(!iso.installed("trae", "pdf-tools").exists());
    mcp.confirmed("distribute_library_skill", to("cursor"));
    assert!(
        fs::read_to_string(iso.installed("cursor", "pdf-tools").join("SKILL.md"))
            .unwrap()
            .contains("再次改写的正文")
    );
}

#[test]
fn variant_with_a_script_waits_for_desktop_approval() {
    let iso = Iso::new();
    let mut mcp = McpSession::start(&iso);
    let skill = mcp.ok("get_library_skill", json!({"name": "pdf-tools"}));
    let draft = mcp.ok(
        "create_draft",
        json!({"revision": revision_of(&skill, "general")}),
    );
    let id = draft["id"].as_str().unwrap().to_string();
    for (path, content) in [
        ("SKILL.md", skill_md("pdf-tools", "1.3.0", "带脚本")),
        ("scripts/run.sh", "#!/bin/sh\necho 1\n".to_string()),
    ] {
        mcp.ok(
            "write_draft_file",
            json!({"id": id, "path": path, "content": content}),
        );
    }
    accept_draft(&iso, &id, "cursor");
    let library = library_only(&iso);
    let request = json!({"id": id, "variant": "scripted", "targets": ["cursor"]});
    let response = mcp.call("promote_draft", request.clone());
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    let pending: Value = serde_json::from_str(text).unwrap();
    assert_eq!(pending["status"], "pendingApproval", "{pending}");
    assert!(pending.get("confirmation").is_none());
    // 编造确认码、自己改申请都没有用。
    let mut forged = request;
    forged["confirm_code"] = pending["approval"]["id"].clone();
    mcp.refused("promote_draft", forged);
    assert!(!mcp.tools().iter().any(|tool| tool.contains("approve")));
    assert_same(&library, &library_only(&iso), "未批准前不得入库");

    let done = confirm::approve_mcp(&iso.root, &response["result"]);
    assert_eq!(done["isError"], false, "{done}");
    let state = mcp.ok(
        "get_change_request",
        json!({"id": pending["approval"]["id"]}),
    );
    assert_eq!(state["status"], "approved", "{state}");
    let skill = mcp.ok("get_library_skill", json!({"name": "pdf-tools"}));
    revision_of(&skill, "scripted");
}

#[test]
fn import_skill_flow_returns_differences_and_waits_for_a_choice_per_same_name_item() {
    let iso = Iso::new();
    iso.add("notes", "1.0.0", "笔记");
    iso.install(&[(IMPORT, "claudeCode")]);
    let mut mcp = McpSession::start(&iso);
    required_tools(&iso, &mut mcp, IMPORT, "claudeCode");
    for (name, version) in [
        ("pdf-tools", "1.4.0"),
        ("notes", "2.0.0"),
        ("fresh", "1.0.0"),
    ] {
        iso.source(&format!("batch/{name}"), name, version, "外来的正文");
    }
    let source = iso.root.join("src/batch");
    let originals = |iso: &Iso| {
        let mut files = iso.snapshot();
        files.retain(|path, _| path.starts_with("src/batch"));
        files
    };
    let untouched = originals(&iso);

    let scan = mcp.ok("scan_library_import", json!({"source": source}));
    assert_eq!(scan["skills"].as_array().unwrap().len(), 3, "{scan}");
    let compared = mcp.ok(
        "compare_library_import",
        json!({"source": source, "paths": ["pdf-tools", "notes"]}),
    );
    assert_eq!(compared["items"].as_array().unwrap().len(), 2);
    for item in compared["items"].as_array().unwrap() {
        let changed = &item["comparisons"][0]["modified"];
        assert_eq!(changed.as_array().unwrap().len(), 1, "应给出差异：{item}");
        assert!(changed.to_string().contains("外来的正文"), "{changed}");
        assert_eq!(item["options"], json!(["history", "variant", "separate"]));
    }

    // 只答复了一个：另一个留在待决定，不套用前一个的答复。
    let library = library_only(&iso);
    let one = json!({
        "source": source,
        "select": ["pdf-tools", "notes", "fresh"],
        "decisions": [{"path": "pdf-tools", "choice": "variant", "name": "imported"}],
    });
    let preview = mcp.ok("import_library_skills", one.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_same(&library, &library_only(&iso), "确认前不得入库");
    let done = mcp.ok("import_library_skills", with_mcp_code(&one, &preview));
    let imported: Vec<&str> = done["imported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect();
    assert_eq!(imported.len(), 2, "{done}");
    assert!(!imported.contains(&"notes"));
    assert_eq!(done["pending"].as_array().unwrap().len(), 1);
    assert_eq!(done["pending"][0]["path"], "notes");
    let notes = mcp.ok("get_library_skill", json!({"name": "notes"}));
    assert_eq!(
        find(&notes["variants"], "name", "general")["versions"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "没有答复的不得归并"
    );

    // 第二个单独答复、单独确认。
    mcp.confirmed(
        "import_library_skills",
        json!({
            "source": source,
            "select": ["notes"],
            "decisions": [{"path": "notes", "choice": "separate", "name": "notes-imported"}],
        }),
    );
    let separate = mcp.ok("get_library_skill", json!({"name": "notes-imported"}));
    assert_eq!(
        mcp.ok("get_library_skill", json!({"name": "notes"})),
        notes,
        "同名原有 Skill 不变"
    );
    assert_same(&untouched, &originals(&iso), "来源文件不变");

    // 导入没有安装；验证通过后，安装另走一次确认。
    assert!(!iso.installed("cursor", "notes-imported").exists());
    let revision = revision_of(&separate, "general");
    let to_cursor = json!({"name": "notes-imported", "targets": ["cursor"]});
    let blocked = mcp.call("distribute_library_skill", to_cursor.clone());
    assert!(!blocked.to_string().contains("needsConfirmation"));
    iso.write(&[
        "library-verify",
        &revision,
        "--target",
        "cursor",
        "--manual",
        "passed",
        "--json",
    ]);
    mcp.confirmed("distribute_library_skill", to_cursor);
    assert!(iso
        .installed("cursor", "notes-imported")
        .join("SKILL.md")
        .is_file());
}

/// 只比较文件：首次启动会在隔离根里建好空的用户目录。
fn files_only(iso: &Iso) -> BTreeMap<String, Vec<u8>> {
    let mut files = iso.snapshot();
    files.retain(|path, _| iso.root.join(path).is_file());
    files
}

/// 工具不可用：没迁移时每个工具都报错且什么都不写；没有的工具也不会替换成别的写法。
#[test]
fn unavailable_tools_fail_with_a_reason_and_write_nothing() {
    let iso = Iso::unmigrated();
    fs::write(iso.root.join("hub/old.txt"), "旧版数据").unwrap();
    let source = iso.source("notes", "notes", "1.0.0", "正文");
    let mut mcp = McpSession::raw(&iso);
    let before = files_only(&iso);
    for (tool, arguments) in [
        ("list_library_skills", json!({})),
        ("import_draft", json!({"folder": source})),
        (
            "import_library_skills",
            json!({"source": source, "select": ["."]}),
        ),
        (
            "distribute_maintenance_skills",
            json!({"targets": [format!("{VARIANT}=cursor")]}),
        ),
    ] {
        let reason = mcp.refused(tool, arguments);
        assert!(reason.contains("迁移"), "{tool}：{reason}");
    }
    assert_same(&before, &files_only(&iso), "工具不可用时不得写入");

    let iso = Iso::new();
    let mut mcp = McpSession::start(&iso);
    let before = iso.snapshot();
    let reason = mcp.refused("write_library_file", json!({"path": "x", "content": "y"}));
    assert!(!reason.is_empty());
    assert_same(&before, &iso.snapshot(), "未知工具不得写入");
}

/// 安装记录是新版自己的本机文件：不进旧版备份，也不影响迁移预览的编号。
#[test]
fn install_records_stay_out_of_the_legacy_backup() {
    let iso = Iso::unmigrated();
    fs::write(iso.root.join("hub/old.txt"), "旧版数据").unwrap();
    let id = |iso: &Iso| {
        iso.json(&["migration-preview", "--json"])["previewId"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let before = id(&iso);
    let record = r#"{"formatVersion":1,"installs":[]}"#;
    fs::write(iso.root.join("data/maintenance-skills.json"), record).unwrap();
    assert_eq!(id(&iso), before, "安装记录不应计入旧版数据指纹");
    iso.write(&["migration-confirm", "--preview-id", &before, "--json"]);
    let backups = iso.root.join("data/migration/backups");
    let names: Vec<String> = walkdir::WalkDir::new(backups)
        .into_iter()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        names.iter().any(|name| name == "old.txt"),
        "应有备份：{names:?}"
    );
    assert!(
        !names.iter().any(|name| name == "maintenance-skills.json"),
        "{names:?}"
    );
}

// ── MCP 配置维护 ──────────────────────────────────────────────────────

const MCP: &str = "skills-manager-mcp";
const SECRET: &str = "sk-synthetic-1234567890abcdef";

/// 隔离根里 Claude Code 已配置的一个服务：命令是本机路径，带一个密钥。
fn claude_mcp_config(iso: &Iso) -> PathBuf {
    let path = iso.root.join("home/.claude.json");
    let config = json!({"mcpServers": {"notes": {
        "type": "stdio",
        "command": "C:/tools/notes-old.exe",
        "args": ["--stdio"],
        "env": {"API_KEY": SECRET},
    }}});
    fs::write(&path, config.to_string()).unwrap();
    path
}

fn trae_mcp_config(iso: &Iso) -> String {
    walkdir::WalkDir::new(iso.root.join("home"))
        .into_iter()
        .map(Result::unwrap)
        .find(|entry| {
            let path = entry.path().to_string_lossy().to_lowercase();
            path.contains("trae") && path.ends_with("mcp.json")
        })
        .map(|entry| fs::read_to_string(entry.path()).unwrap())
        .unwrap_or_default()
}

/// 只能提交申请：没有确认码，除登记外什么都没变；返回申请原文供本人批准。
fn only_requested(iso: &Iso, mcp: &mut McpSession, tool: &str, arguments: Value) -> Value {
    let before = iso.snapshot();
    let response = mcp.call(tool, arguments.clone());
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool}：{response}"));
    let pending: Value = serde_json::from_str(text).unwrap_or_else(|_| panic!("{tool}：{text}"));
    assert_eq!(pending["status"], "pendingApproval", "{tool}：{pending}");
    assert!(pending.get("confirmation").is_none(), "不得发确认码");
    assert!(!text.contains(SECRET), "预览不得带密钥：{text}");
    let mut forged = arguments;
    forged["confirm_code"] = pending["approval"]["id"].clone();
    mcp.refused(tool, forged);
    assert_same(&before, &iso.snapshot(), "未批准前不得改动");
    response["result"].clone()
}

fn approve(iso: &Iso, result: &Value) {
    let done = confirm::approve_mcp(&iso.root, result);
    assert_eq!(done["isError"], false, "{done}");
}

/// 首条验收：照 MCP 维护 Skill 导入一个服务、改它的启动命令、写入另一个 Harness；
/// 每一步都只产生待批准申请，批准前配置文件与资源库都不变。
#[test]
fn mcp_skill_flow_can_only_request_launch_command_changes() {
    let iso = Iso::new();
    let claude = claude_mcp_config(&iso);
    let original = fs::read_to_string(&claude).unwrap();
    iso.install(&[(MCP, "cursor")]);
    let mut mcp = McpSession::start(&iso);
    required_tools(&iso, &mut mcp, MCP, "cursor");

    // 扫描只读、不带密钥，与 CLI 给出相同候选。
    let before = iso.snapshot();
    let scan = mcp.ok("scan_mcp_import", json!({}));
    assert_eq!(scan, iso.json(&["scan-mcp", "--json"]));
    assert!(!scan.to_string().contains(SECRET), "{scan}");
    let candidate = find(&scan["candidates"], "name", "notes");
    assert_eq!(candidate["library"], "absent", "{candidate}");
    assert_same(&before, &iso.snapshot(), "扫描不得写入");

    let request = only_requested(
        &iso,
        &mut mcp,
        "import_library_mcp_servers",
        json!({"select": [candidate["id"]]}),
    );
    approve(&iso, &request);
    let listed = mcp.ok("list_library_mcp_servers", json!({}));
    assert_eq!(find(&listed, "name", "notes")["writable"], true, "{listed}");
    assert!(!listed.to_string().contains(SECRET), "{listed}");

    // 改启动命令。
    let request = only_requested(
        &iso,
        &mut mcp,
        "fill_library_mcp_server",
        json!({"name": "notes", "local_paths": {"command": "C:/tools/notes-new.exe"}}),
    );
    approve(&iso, &request);
    assert_eq!(fs::read_to_string(&claude).unwrap(), original);

    // 写入另一个 Harness 另外申请；只写所选的那一个。
    let request = only_requested(
        &iso,
        &mut mcp,
        "distribute_library_mcp",
        json!({"targets": ["notes=trae"]}),
    );
    approve(&iso, &request);
    let trae = trae_mcp_config(&iso);
    assert!(trae.contains("notes-new.exe"), "{trae}");
    assert_eq!(fs::read_to_string(&claude).unwrap(), original);

    // 移出 Harness、从资源库删除同样只能申请。
    only_requested(
        &iso,
        &mut mcp,
        "distribute_library_mcp",
        json!({"removes": ["notes=trae"], "select": ["notes@trae"]}),
    );
    only_requested(
        &iso,
        &mut mcp,
        "remove_library_mcp_server",
        json!({"name": "notes"}),
    );
}

/// 请求本人批准时，要让人看到实际会运行的命令：补填、写入、更新、移出都给出前后对照，不带密钥；
/// 申请之后命令又变了，旧申请作废，不会执行成没看过的命令。
#[test]
fn requests_show_the_launch_command_and_expire_when_it_changes() {
    let iso = Iso::new();
    claude_mcp_config(&iso);
    let mut mcp = McpSession::start(&iso);
    let scan = mcp.ok("scan_mcp_import", json!({}));
    let id = find(&scan["candidates"], "name", "notes")["id"].clone();
    let request = only_requested(
        &iso,
        &mut mcp,
        "import_library_mcp_servers",
        json!({"select": [id]}),
    );
    approve(&iso, &request);
    let shown = |request: &Value| -> (Value, Value) {
        let text = request["content"][0]["text"].as_str().unwrap();
        let pending: Value = serde_json::from_str(text).unwrap();
        let shown = match pending["preview"]["mcpServers"].get(0) {
            Some(server) => server,
            None => &pending["items"][0]["launch"],
        };
        assert!(shown.is_object(), "没有启动命令对照：{pending}");
        let command = |side: &str| shown[side]["command"].clone();
        (command("before"), command("after"))
    };
    let (old, new) = (
        json!("C:/tools/notes-old.exe"),
        json!("C:/tools/notes-new.exe"),
    );
    let write = json!({"targets": ["notes=trae"]});
    let fill = |command: &Value| json!({"name": "notes", "local_paths": {"command": command}});

    let request = only_requested(&iso, &mut mcp, "distribute_library_mcp", write.clone());
    assert_eq!(shown(&request), (Value::Null, old.clone()));
    let stale = request;
    let request = only_requested(&iso, &mut mcp, "fill_library_mcp_server", fill(&new));
    assert_eq!(shown(&request), (old.clone(), new.clone()));
    approve(&iso, &request);
    let done = confirm::approve_mcp(&iso.root, &stale);
    assert_eq!(done["isError"], true, "命令变了，旧申请应作废：{done}");
    assert_eq!(trae_mcp_config(&iso), "", "作废的申请不得写入");

    let request = only_requested(&iso, &mut mcp, "distribute_library_mcp", write.clone());
    assert_eq!(shown(&request), (Value::Null, new.clone()));
    approve(&iso, &request);
    let request = only_requested(&iso, &mut mcp, "fill_library_mcp_server", fill(&old));
    approve(&iso, &request);
    let request = only_requested(&iso, &mut mcp, "distribute_library_mcp", write);
    assert_eq!(shown(&request), (new.clone(), old));
    let request = only_requested(
        &iso,
        &mut mcp,
        "distribute_library_mcp",
        json!({"removes": ["notes=trae"], "select": ["notes@trae"]}),
    );
    assert_eq!(shown(&request), (new, Value::Null));

    // 直接给出配置的服务同样写明本机程序；用途不明的参数只有本人看得到原值。加入与写入两步都一样。
    let config = json!({"mcpServers": {"direct": {"command": "C:/tools/direct.exe", "args": ["C:/data/x", "--api-key", SECRET]}}});
    for (tool, arguments) in [
        ("add_library_mcp_servers", json!({"config": config})),
        ("distribute_library_mcp", json!({"targets": ["direct=trae"]})),
    ] {
        let request = only_requested(&iso, &mut mcp, tool, arguments);
        let text = request["content"][0]["text"].as_str().unwrap();
        let pending: Value = serde_json::from_str(text).unwrap();
        let after = |view: &Value| match tool {
            "distribute_library_mcp" => view["items"][0]["launch"]["after"].clone(),
            _ => view["mcpServers"][0]["after"].clone(),
        };
        let shown = after(if pending["preview"].is_null() { &pending } else { &pending["preview"] });
        assert_eq!(shown["command"], "C:/tools/direct.exe", "{tool}：{pending}");
        assert_eq!(shown["args"][0], "<local:args[0]>", "{tool}：{pending}");
        assert!(!text.contains("C:/data/x"), "{tool}：{text}");
        let id = pending["approval"]["id"].as_str().unwrap();
        let own = desktop_requests(&iso).to_string();
        assert!(own.contains("C:/data/x"), "本人看不到真实参数：{own}");
        assert!(!own.contains(SECRET), "密钥对本人也只给占位：{own}");
        let cli = iso.json(&["change-request", id, "--json"]);
        assert_eq!(after(&cli["preview"])["args"][0], "<local:args[0]>", "{cli}");
        approve(&iso, &request);
    }
    let written: Value = serde_json::from_str(&trae_mcp_config(&iso)).unwrap();
    assert_eq!(
        written["mcpServers"]["direct"]["args"],
        json!(["C:/data/x", "--api-key", SECRET]),
        "批准后写入的真实参数一字不差"
    );
}

/// 同名不同配置不覆盖；直接改写已入库的定义会被拒绝，只能换新名称。
#[test]
fn mcp_skill_flow_never_overwrites_a_stored_service() {
    let iso = Iso::new();
    claude_mcp_config(&iso);
    let mut mcp = McpSession::start(&iso);
    let service = |name: &str, args: &[&str]| json!({"config": {"mcpServers": {name: {"command": "npx", "args": args}}}});
    let request = only_requested(
        &iso,
        &mut mcp,
        "add_library_mcp_servers",
        service("notes", &["-y", "notes-server"]),
    );
    approve(&iso, &request);
    let before = iso.snapshot();
    let reason = mcp.refused(
        "add_library_mcp_servers",
        service("notes", &["-y", "other"]),
    );
    assert!(reason.contains("配置不同"), "{reason}");
    let scan = mcp.ok("scan_mcp_import", json!({}));
    let candidate = find(&scan["candidates"], "name", "notes");
    assert_eq!(candidate["library"], "conflict", "{candidate}");
    let id = candidate["id"].as_str().unwrap();
    let reason = mcp.refused("import_library_mcp_servers", json!({"select": [id]}));
    assert!(reason.contains("配置不同"), "{reason}");
    assert_same(&before, &iso.snapshot(), "同名冲突不得写入");

    let request = only_requested(
        &iso,
        &mut mcp,
        "import_library_mcp_servers",
        json!({"select": [id], "renames": {id: "notes-claude"}}),
    );
    approve(&iso, &request);
    let listed = mcp.ok("list_library_mcp_servers", json!({}));
    assert_eq!(
        find(&listed, "name", "notes")["args"],
        json!(["-y", "notes-server"])
    );
    find(&listed, "name", "notes-claude");
}

/// 待补填的服务（例如刚从别的电脑同步来）不能写入；密钥只从环境变量名读取，不经过参数。
#[test]
fn mcp_skill_flow_fills_missing_values_without_seeing_secrets() {
    let iso = Iso::new();
    let dir = iso.root.join("data/library/mcp/servers");
    fs::create_dir_all(&dir).unwrap();
    let stored = json!({
        "formatVersion": 1, "name": "notes", "transport": "stdio",
        "command": "<local:command>", "args": [], "env": {"API_KEY": "<secret:env.API_KEY>"},
        "headers": {}, "secrets": ["env.API_KEY"], "localPaths": ["command"],
        "origin": "manual", "addedAt": "2026-01-01T00:00:00.000Z",
    });
    fs::write(dir.join("notes.json"), stored.to_string()).unwrap();
    let mut command = iso.command(&["mcp"]);
    command.env("P30_NOTES_KEY", SECRET);
    let mut mcp = McpSession::spawn(command);
    mcp.ok("list_agents", json!({}));

    let listed = mcp.ok("list_library_mcp_servers", json!({}));
    let notes = find(&listed, "name", "notes");
    assert_eq!(notes["writable"], false, "{notes}");
    assert_eq!(notes["missingSecrets"], json!(["env.API_KEY"]));
    assert_eq!(notes["missingLocalPaths"], json!(["command"]));

    let before = iso.snapshot();
    let targets = json!({"targets": ["notes=trae"]});
    let preview = mcp.ok("preview_mcp_distribution", targets.clone());
    assert_eq!(preview["items"][0]["status"], "pendingFill", "{preview}");
    let blocked = mcp.ok("distribute_library_mcp", targets.clone());
    assert_eq!(blocked["status"], "previewOnly", "{blocked}");
    let reason = mcp.refused(
        "fill_library_mcp_server",
        json!({"name": "notes", "secret_envs": {"env.API_KEY": "P30_MISSING"}}),
    );
    assert!(reason.contains("P30_MISSING"), "{reason}");
    assert_same(&before, &iso.snapshot(), "待补填时不得写入");

    // 只填密钥：给确认码，预览里没有密钥；填好仍不写 Harness。
    let fill = json!({"name": "notes", "secret_envs": {"env.API_KEY": "P30_NOTES_KEY"}});
    let preview = mcp.ok("fill_library_mcp_server", fill.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert!(!preview.to_string().contains(SECRET), "{preview}");
    let done = mcp.ok("fill_library_mcp_server", with_mcp_code(&fill, &preview));
    assert!(!done.to_string().contains(SECRET), "{done}");
    // 本机路径就是启动命令：只能申请。
    let request = only_requested(
        &iso,
        &mut mcp,
        "fill_library_mcp_server",
        json!({"name": "notes", "local_paths": {"command": "C:/tools/notes.exe"}}),
    );
    approve(&iso, &request);
    let listed = mcp.ok("list_library_mcp_servers", json!({}));
    assert_eq!(find(&listed, "name", "notes")["writable"], true, "{listed}");
    assert_eq!(trae_mcp_config(&iso), "", "填写不会写入 Harness");

    let request = only_requested(&iso, &mut mcp, "distribute_library_mcp", targets);
    approve(&iso, &request);
    let written = trae_mcp_config(&iso);
    assert!(written.contains("notes.exe"), "{written}");
    assert!(written.contains(SECRET), "密钥由程序在本机写入");
}

// ── 更新与回退 ────────────────────────────────────────────────────────

const UPDATE: &str = "skills-manager-update";

/// 隔离根里的本地 Git 上游，提交一个版本。
fn publish(iso: &Iso, version: &str, extra: &[(&str, &str)]) -> PathBuf {
    let repo = iso.root.join("src/upstream");
    let skill = repo.join("skills/kit");
    fs::create_dir_all(skill.join("scripts")).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        skill_md("kit", version, &format!("上游 {version}")),
    )
    .unwrap();
    for (path, content) in extra {
        fs::write(skill.join(path), content).unwrap();
    }
    let git = |args: &[&str]| {
        let config = iso.root.join("src/gitconfig");
        fs::write(&config, "").unwrap();
        let output = Command::new("git")
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&repo)
            .env("HOME", iso.root.join("src"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &config)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
    };
    if !repo.join(".git").exists() {
        git(&["init"]);
    }
    git(&["add", "."]);
    git(&["commit", "-m", version]);
    repo
}

fn accept_revision(iso: &Iso, revision: &str, target: &str) {
    iso.write(&[
        "library-verify",
        revision,
        "--target",
        target,
        "--manual",
        "passed",
        "--json",
    ]);
}

/// 从上游导入 kit 1.0.0，装到 cursor（跟随）与 trae（固定）。
fn installed_from_upstream(iso: &Iso) -> String {
    let repo = publish(iso, "1.0.0", &[]);
    let path = repo.to_string_lossy().replace('\\', "/");
    let url = format!(
        "file://{}{path}/tree/main/skills",
        if path.starts_with('/') { "" } else { "/" }
    );
    let done = iso.write(&["library-import", &url, "--select", "kit", "--json"]);
    let revision = done["imported"][0]["revision"]
        .as_str()
        .unwrap()
        .to_string();
    for target in ["cursor", "trae"] {
        accept_revision(iso, &revision, target);
        iso.write(&["library-distribute", "kit", "--target", target, "--json"]);
    }
    iso.write(&["library-pin", "kit", "--target", "trae", "--json"]);
    revision
}

fn kit_version(iso: &Iso, target: &str) -> String {
    fs::read_to_string(iso.installed(target, "kit").join("SKILL.md")).unwrap()
}

/// 检查上游 → 入库 → 逐个目标验证 → 推进推荐 → 批量更新（跳过固定）→ 回退并固定 → 取消固定。
#[test]
fn update_skill_flow_skips_pinned_installs_and_confirms_every_step() {
    let iso = Iso::new();
    iso.install(&[(UPDATE, "cursor")]);
    let old = installed_from_upstream(&iso);
    publish(&iso, "1.1.0", &[]);
    let mut mcp = McpSession::start(&iso);
    required_tools(&iso, &mut mcp, UPDATE, "cursor");

    // 没有更新时也只读。
    let before = iso.snapshot();
    let check = mcp.ok("check_library_upstream", json!({"skills": ["kit"]}));
    assert_eq!(check["items"][0]["status"], "updateAvailable", "{check}");
    assert_same(&before, &iso.snapshot(), "检查上游不得写入");

    let only_kit = json!({"skills": ["kit"]});
    let stored = mcp.confirmed("apply_library_upstream", only_kit.clone());
    assert_eq!(
        stored["items"][0]["result"]["status"], "imported",
        "{stored}"
    );
    let new = check["items"][0]["upstream"]["revision"].as_str().unwrap();
    assert!(kit_version(&iso, "cursor").contains("上游 1.0.0"));
    // 新修订没有验证：不能推进推荐，也没有可更新的安装。
    let early = mcp.ok("update_library_installs", only_kit.clone());
    assert_eq!(early["status"], "previewOnly", "{early}");
    let request = json!({"revision": new, "target": "cursor"});
    let step = mcp.ok("verify_library_revision", request);
    assert_eq!(step["status"], "pending", "人工验收由本人完成：{step}");
    accept_revision(&iso, new, "cursor");
    accept_revision(&iso, new, "trae");
    let advanced = mcp.confirmed("apply_library_upstream", only_kit.clone());
    assert_eq!(
        advanced["items"][0]["result"]["status"], "advanced",
        "{advanced}"
    );

    // 批量更新：固定的那一处列为跳过；确认前两处都不变。
    let before = iso.snapshot();
    let preview = mcp.ok("preview_library_update", only_kit.clone());
    let pinned = find(&preview["items"], "target", "trae");
    assert_eq!(pinned["selectable"], false, "{pinned}");
    let preview = mcp.ok("update_library_installs", only_kit.clone());
    assert_eq!(preview["selected"], json!(["kit@cursor"]), "{preview}");
    assert_same(&before, &iso.snapshot(), "确认前不得更新");
    let mut forced = only_kit.clone();
    forced["select"] = json!(["kit@trae"]);
    let reason = mcp.refused("update_library_installs", forced);
    assert!(reason.contains("不可执行"), "{reason}");
    let confirm = with_mcp_code(&only_kit, &preview);
    let done = mcp.ok("update_library_installs", confirm.clone());
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    assert!(kit_version(&iso, "cursor").contains("上游 1.1.0"));
    assert!(
        kit_version(&iso, "trae").contains("上游 1.0.0"),
        "固定的不动"
    );
    mcp.refused("update_library_installs", confirm);

    // 回退：只动所选目标，回退后自动固定，批量更新不再碰它；取消固定也要确认。
    let history = mcp.ok("get_library_skill_history", json!({"name": "kit"}));
    assert!(history.to_string().contains(&old), "{history}");
    let content = || {
        let mut files = library_only(&iso);
        files.retain(|path, _| path.starts_with("data/library/"));
        files
    };
    let library = content();
    let back = json!({"name": "kit", "targets": ["cursor"], "version": "1.0.0"});
    mcp.confirmed("rollback_library_install", back);
    assert!(kit_version(&iso, "cursor").contains("上游 1.0.0"));
    let mode = |mcp: &mut McpSession| {
        let installs = mcp.ok("list_library_installs", json!({"skill": "kit"}));
        find(&installs["installs"], "target", "cursor")["mode"].clone()
    };
    assert_eq!(mode(&mut mcp), "pinned");
    let none = mcp.ok("update_library_installs", only_kit.clone());
    assert_eq!(none["status"], "previewOnly", "{none}");
    let release = json!({"name": "kit", "targets": ["cursor"]});
    mcp.confirmed("unpin_library_install", release.clone());
    assert_ne!(mode(&mut mcp), "pinned");
    mcp.confirmed("pin_library_install", release);
    assert_eq!(mode(&mut mcp), "pinned");
    assert_same(&library, &content(), "安装操作不改资源库");
}

/// 上游新增脚本：入库只能申请；本机改过的安装不会被批量更新覆盖。
#[test]
fn update_skill_flow_requests_approval_for_scripts_and_keeps_local_edits() {
    let iso = Iso::new();
    installed_from_upstream(&iso);
    publish(&iso, "1.1.0", &[("scripts/run.sh", "#!/bin/sh\necho 1\n")]);
    let mut mcp = McpSession::start(&iso);
    let request = only_requested(
        &iso,
        &mut mcp,
        "apply_library_upstream",
        json!({"skills": ["kit"]}),
    );
    approve(&iso, &request);

    let check = mcp.ok("check_library_upstream", json!({"skills": ["kit"]}));
    let new = check["items"][0]["upstream"]["revision"].as_str().unwrap();
    for target in ["cursor", "trae"] {
        accept_revision(&iso, new, target);
    }
    mcp.confirmed("apply_library_upstream", json!({"skills": ["kit"]}));
    // 换上带脚本的内容同样只能申请。
    let update = json!({"skills": ["kit"]});
    only_requested(&iso, &mut mcp, "update_library_installs", update.clone());

    let copy = iso.installed("cursor", "kit");
    let edited = skill_md("kit", "1.0.0", "我在本机改过");
    if fs::read_link(&copy).is_ok() {
        // 链接安装指向只读修订：换成内容相同、改过的本机副本。
        skill_sync_manager_lib::hash::remove_dir_or_symlink(&copy).unwrap();
        fs::create_dir_all(&copy).unwrap();
    }
    fs::write(copy.join("SKILL.md"), &edited).unwrap();
    let edits = mcp.ok("list_local_edits", json!({}));
    assert!(edits.to_string().contains("kit"), "{edits}");
    let preview = mcp.ok("update_library_installs", update);
    assert_eq!(preview["status"], "previewOnly", "{preview}");
    assert_eq!(kit_version(&iso, "cursor"), edited);
}

// ── 分类与分发 ────────────────────────────────────────────────────────

const CLASSIFY: &str = "skills-manager-classify";

/// 查看待分类与待审 → 只能提议 → 用户采用后，按 Harness 与分类的关联分发，单独确认。
#[test]
fn classify_skill_flow_only_proposes_and_distributes_after_confirmation() {
    let iso = Iso::new();
    let locked = iso.add("notes", "1.0.0", "笔记");
    iso.write(&[
        "library-category-set",
        "notes",
        "--category",
        "文档",
        "--json",
    ]);
    iso.install(&[(CLASSIFY, "claudeCode")]);
    let mut mcp = McpSession::start(&iso);
    required_tools(&iso, &mut mcp, CLASSIFY, "claudeCode");

    // 待分类里只有普通 Skill，没有维护 Skill。
    let waiting = mcp.ok("list_library_skills", json!({"uncategorized": true}));
    let names: Vec<&str> = waiting["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["pdf-tools"]);
    let categories = mcp.ok("list_library_categories", json!({}));

    // 锁定的 Skill 不能提议；提议只进待审，不改分类、不建分类、不碰 Harness。
    let before = outside_reviews(&iso);
    let reason = mcp.refused(
        "propose_skill_categories",
        json!({"skill": "notes", "categories": ["设计"], "reason": "试试"}),
    );
    assert!(reason.contains("锁定"), "{reason}");
    let proposed = mcp.ok(
        "propose_skill_categories",
        json!({"skill": "pdf-tools", "categories": ["文档", "办公"], "reason": "处理 PDF"}),
    );
    assert_eq!(proposed["status"], "proposed", "{proposed}");
    assert_eq!(proposed["review"]["suggestedCategories"], json!(["文档"]));
    assert_eq!(proposed["review"]["proposedCategories"], json!(["办公"]));
    let reviews = mcp.ok("list_ai_classify_reviews", json!({}));
    assert_eq!(reviews["items"][0]["skill"], "pdf-tools", "{reviews}");
    assert_eq!(mcp.ok("list_library_categories", json!({})), categories);
    assert_same(&before, &outside_reviews(&iso), "提议只能登记待审");
    // 没有任何工具能替用户采用建议、改分类、解锁或建分类。
    for tool in mcp.tools() {
        assert!(
            ![
                "approve",
                "unlock",
                "set_categ",
                "add_categ",
                "category_add"
            ]
            .iter()
            .any(|part| tool.contains(part)),
            "不应提供 {tool}"
        );
    }

    // 关联由用户自己设置。待分类的 Skill 不会随关联分发。
    iso.write(&["harness-category-link", "cursor", "文档", "--json"]);
    accept_revision(&iso, &locked, "cursor");
    let links = mcp.ok("list_harness_links", json!({"target": "cursor"}));
    assert!(links.to_string().contains("文档"), "{links}");
    let targets = json!({"targets": ["cursor"]});
    let preview = mcp.ok("preview_link_distribution", targets.clone());
    let items = preview["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "只有已分类的那一个：{preview}");
    assert_eq!(items[0]["skill"], "notes");

    let before = iso.snapshot();
    let preview = mcp.ok("distribute_library_links", targets.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_same(&before, &iso.snapshot(), "确认前不得分发");
    mcp.ok(
        "distribute_library_links",
        with_mcp_code(&targets, &preview),
    );
    assert!(iso.installed("cursor", "notes").join("SKILL.md").is_file());
    assert!(!iso.installed("cursor", "pdf-tools").exists());
    assert!(!iso.installed("trae", "notes").exists());

    // 用户采用建议后才有分类，并从待审里消失。
    iso.write(&["library-ai-approve", "pdf-tools", "--json"]);
    let reviews = mcp.ok("list_ai_classify_reviews", json!({}));
    assert_eq!(reviews["items"], json!([]));
    let reason = mcp.refused(
        "propose_skill_categories",
        json!({"skill": "pdf-tools", "categories": ["设计"], "reason": "再改"}),
    );
    assert!(reason.contains("锁定"), "用户采用后即锁定：{reason}");
}

/// 除待审登记外的全部内容。
fn outside_reviews(iso: &Iso) -> BTreeMap<String, Vec<u8>> {
    let mut files = iso.snapshot();
    files.retain(|path, _| path != "data/library-ai.json");
    files
}

// ── 五份共同的规则 ────────────────────────────────────────────────────

/// 五份都装上：真实 Harness 全部识别；资源库、分类、待分类、接管、旧列表里一份都没有，
/// 也不能经任何入库途径混进去。
#[test]
fn all_five_load_in_the_real_harness_and_never_become_library_skills() {
    let iso = Iso::new();
    iso.install(&ALL.map(|name| (name, "claudeCode")));
    let library = library_only(&iso);
    for args in [
        vec!["library-list", "--json"],
        vec!["library-list", "--uncategorized", "--json"],
        vec!["library-categories", "--json"],
        vec!["library-ai-review", "--json"],
        vec!["harness-scan", "--json"],
        vec!["library-installs", "--json"],
        vec!["list-skills", "--json"],
    ] {
        let output = text(&iso.run(&args));
        // 扫描结果里会有技能目录的路径，只看名称。
        for name in ALL {
            assert!(!output.contains(name), "{args:?} 不应出现 {name}：{output}");
        }
    }
    let mut mcp = McpSession::start(&iso);
    for name in ALL {
        let copy = iso.installed("claudeCode", name);
        let reason = mcp.refused("add_library_skill", json!({"source": copy}));
        assert!(reason.contains("内置的维护 Skill"), "{name}：{reason}");
        // 经草稿入库也一样。
        let draft = mcp.ok("import_draft", json!({"folder": copy}));
        let id = draft["id"].as_str().unwrap();
        accept_draft(&iso, id, "cursor");
        let reason = mcp.refused("promote_draft", json!({"id": id}));
        assert!(reason.contains("内置的维护 Skill"), "{name}：{reason}");
        // 接管要指定修订编号；扫描已不列出，编造的编号也会被拒绝。
        iso.refused(&["harness-takeover", "--select", name, "--json"]);
    }
    assert_same(&library, &library_only(&iso), "资源库不得变化");
    match claude_skills(&iso) {
        Some(skills) => {
            for name in ALL {
                assert!(skills.iter().any(|skill| skill == name), "{skills:?}");
            }
        }
        None => eprintln!("T4 未验证：本机没有 claude"),
    }
}

/// 五份正文里列出的每一个工具，在资源库不可用时都报错并说明原因，什么都不写。
#[test]
fn every_tool_the_skills_rely_on_stops_when_the_library_is_unavailable() {
    let iso = Iso::unmigrated();
    fs::write(iso.root.join("hub/old.txt"), "旧版数据").unwrap();
    let mut mcp = McpSession::raw(&iso);
    let before = files_only(&iso);
    let mut checked = 0;
    for name in ALL {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("maintenance-skills")
            .join(name)
            .join("SKILL.md");
        let text = fs::read_to_string(path).unwrap();
        let section = text.split("\n## ").nth(1).unwrap();
        assert!(section.starts_with("先检查工具"), "{name}：{section}");
        assert!(section.contains("停止所有写入"), "{name}");
        assert!(section.contains("把原因原样告诉用户"), "{name}");
        for tool in section.split('`').skip(1).step_by(2) {
            let reason = mcp.refused(tool, json!({}));
            assert!(reason.contains("迁移"), "{tool}：{reason}");
            checked += 1;
        }
    }
    assert!(checked > 40, "{checked}");
    assert_same(&before, &files_only(&iso), "工具不可用时不得写入");
}

/// 五份一起升级：只列可升级的，已是最新的不动，可以只选其中几份。
#[test]
fn upgrades_cover_all_five_and_can_be_picked_one_by_one() {
    let iso = Iso::new();
    iso.install(&ALL.map(|name| (name, "cursor")));
    for name in [UPDATE, CLASSIFY, MCP] {
        installed_by_other_version(&iso, name, "cursor", "0.9.0");
    }
    let skip = format!("{MCP}@cursor");
    let args = [
        "maintenance-skills-distribute",
        "--deselect",
        &skip,
        "--json",
    ];
    let first = iso.run(&args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    let items = preview["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{preview}");
    assert!(items.iter().all(|item| item["action"] == "update"));
    let done = iso.json(&confirm::with_code(&args, &confirm::code_of(&first)));
    assert_eq!(done["summary"]["succeeded"], 2, "{done}");
    for name in ALL {
        let wanted = if name == MCP { "upgradable" } else { "current" };
        assert_eq!(iso.status(name, "cursor")["status"], wanted, "{name}");
    }
}

/// 旧的列表工具也不能把 Harness 配置里的密钥交给外部 Agent；其余内容照旧给出。
#[test]
fn listing_harness_mcp_servers_over_mcp_masks_secrets() {
    let iso = Iso::new();
    let path = iso.root.join("home/.claude.json");
    let config = json!({"mcpServers": {"notes": {
        "type": "stdio",
        "command": "C:/tools/notes.exe",
        "args": ["--stdio", "--token", SECRET],
        "env": {"API_KEY": SECRET, "LOG_LEVEL": "info"},
    }}});
    fs::write(&path, config.to_string()).unwrap();
    let mut mcp = McpSession::start(&iso);
    let text = mcp.ok("list_mcp_servers", json!({})).to_string();
    assert!(!text.contains(SECRET), "{text}");
    for kept in [
        "notes",
        "C:/tools/notes.exe",
        "--stdio",
        "LOG_LEVEL",
        "info",
        "<secret:env.API_KEY>",
        "<secret:args[2]>",
    ] {
        assert!(text.contains(kept), "应保留 {kept}：{text}");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), config.to_string());
}

// ── 未确认安全的启动参数默认遮盖 ──────────────────────────────────────

/// 形状各异、程序无法确认安全的合成敏感值。
const BARE: &str = "hunter2-bare-9fQx";
const PAIRED: &str = "kv-4Zp9-workspace";
const FOLLOWING: &str = "acct-77Xy-value";
const NUMBER: &str = "829104";
const IN_PATH: &str = "/9j/slash-token-3Lm";
const IN_URL: &str = "path-88Tk-capability";
const ENV_STYLE: &str = "team-55Qz-value";
const IN_SCRIPT: &str = "inline-61Wd-code";
const HIDDEN: [&str; 8] = [
    BARE, PAIRED, FOLLOWING, NUMBER, IN_PATH, IN_URL, ENV_STYLE, IN_SCRIPT,
];

fn unclear_args() -> Vec<String> {
    [
        "-y",
        "@demo/notes-server@1.2.0",
        "--stdio",
        "--port",
        "8080",
        "--log-level=debug",
        BARE,
        &format!("--workspace={PAIRED}"),
        "--account",
        FOLLOWING,
        NUMBER,
        IN_PATH,
        &format!("--endpoint=https://mcp.example.invalid/s/{IN_URL}/mcp"),
        &format!("TEAM={ENV_STYLE}"),
        &format!("-c{IN_SCRIPT}"),
    ]
    .map(ToString::to_string)
    .to_vec()
}

/// 参数里仍然能看到的安全项。
const VISIBLE: [&str; 9] = [
    "npx",
    "-y",
    "@demo/notes-server@1.2.0",
    "--stdio",
    "--port",
    "8080",
    "--log-level=debug",
    "--workspace=<hidden:args[7]>",
    "<hidden:args[6]>",
];

fn unclear_service() -> Value {
    json!({
        "type": "stdio", "command": "npx", "args": unclear_args(),
        "env": {"LOG_LEVEL": "info", "HOOK_URL": format!("https://hooks.example.invalid/services/{IN_URL}")},
    })
}

fn claude_config(iso: &Iso, servers: Value) -> (PathBuf, String) {
    let path = iso.root.join("home/.claude.json");
    let text = json!({ "mcpServers": servers }).to_string();
    fs::write(&path, &text).unwrap();
    (path, text)
}

fn assert_hidden(value: &impl ToString, place: &str) {
    let text = value.to_string();
    for secret in HIDDEN {
        assert!(!text.contains(secret), "{place} 交出了 {secret}：{text}");
    }
}

/// 外部 Agent 列出 Harness 里的 MCP 服务：看不懂的参数一律遮盖，只留明确安全的；配置文件不变。
#[test]
fn listing_mcp_servers_hides_every_argument_not_known_to_be_safe() {
    let iso = Iso::new();
    let http =
        json!({"type": "http", "url": format!("https://mcp.example.invalid/s/{IN_URL}/mcp")});
    let plain = json!({"type": "http", "url": "https://mcp.example.invalid/mcp"});
    let (path, original) = claude_config(
        &iso,
        json!({"notes": unclear_service(), "remote": http, "open": plain}),
    );
    let mut mcp = McpSession::start(&iso);
    let text = mcp.ok("list_mcp_servers", json!({}));
    let text = text.as_str().unwrap();
    assert_hidden(&text, "list_mcp_servers");
    for kept in VISIBLE.into_iter().chain([
        "LOG_LEVEL",
        "https://mcp.example.invalid/<hidden:url>",
        "\"https://mcp.example.invalid/mcp\"",
    ]) {
        assert!(text.contains(kept), "应保留 {kept}：{text}");
    }
    assert!(
        !text.contains("fingerprint"),
        "含原值的指纹也不外发：{text}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

/// 只有位置或写法能确定含义的参数才给出；拿不准时宁可遮盖。
#[test]
fn only_arguments_with_a_certain_meaning_are_listed() {
    let cases = json!({
        "cmd /c npx -y pkg --stdio": "cmd /c npx -y pkg --stdio",
        "npx hunter": "npx hunter",
        "npx -y pkg hunter": "npx -y pkg <hidden:args[2]>",
        "npx --registry hunter pkg": "npx --registry <hidden:args[1]> <hidden:args[2]>",
        "npx --token hunter pkg": "npx --token <secret:args[1]> <hidden:args[2]>",
        "npx --api-key=hunter": "npx <secret:args[0]>",
        "python -u -m notes.server hunter": "python -u -m notes.server <hidden:args[3]>",
        "python hunter": "python <hidden:args[0]>",
        "uvx mcp-server-time==1.2 --timeout 30": "uvx mcp-server-time==1.2 --timeout 30",
        "docker run -i --rm mcp/notes:1.0 hunter": "docker run -i --rm mcp/notes:1.0 <hidden:args[4]>",
        "docker run -i -e KEY=hunter mcp/notes": "docker run -i -e <hidden:args[3]> <hidden:args[4]>",
        "npm exec -y pkg": "npm exec -y pkg",
        "npm hunter": "npm <hidden:args[0]>",
        "node hunter.js -- hunter": "node <hidden:args[0]> -- <hidden:args[2]>",
        "node ./hunter.js": "node <local:args[0]>",
        "node -phunter -hunter --hunter42": "node <hidden:args[0]> <hidden:args[1]> <hidden:args[2]>",
        "node --pin 4242 --port 4242 4242": "node --pin <hidden:args[1]> --port 4242 <hidden:args[4]>",
        "node --verbose=true --mode hunter": "node --verbose=true --mode <hidden:args[2]>",
        "node ${API_TOKEN_REF} $hunter": "node ${API_TOKEN_REF} <hidden:args[1]>",
        "node http://localhost:3000/mcp": "node http://localhost:3000/mcp",
        "node https://u:hunter@x.invalid/mcp": "node <hidden:args[0]>",
        "node https://x.invalid/mcp?k=hunter": "node <hidden:args[0]>",
        "node --url https://x.invalid/hunter": "node --url https://x.invalid/<hidden:args[1]>",
    });
    let iso = Iso::new();
    let mut servers = json!({"packed": {"command": "node server.js --key hunter"}});
    for line in cases.as_object().unwrap().keys() {
        let mut words = line.split(' ');
        servers[line] = json!({"command": words.next(), "args": words.collect::<Vec<_>>()});
    }
    claude_config(&iso, servers);
    let mut mcp = McpSession::start(&iso);
    let text = mcp.ok("list_mcp_servers", json!({}));
    let text = text.as_str().unwrap();
    let list: Value =
        serde_json::from_str(&text[text.find('[').unwrap()..=text.rfind(']').unwrap()]).unwrap();
    let shown = |name: &str| -> String {
        let config = &find(&list, "name", name)["copies"][0]["config"];
        [&config["command"]]
            .into_iter()
            .chain(config["args"].as_array().unwrap())
            .map(|word| word.as_str().unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    };
    for (line, wanted) in cases.as_object().unwrap() {
        assert_eq!(shown(line), wanted.as_str().unwrap(), "{line}");
    }
    assert_eq!(shown("packed"), "<hidden:command>");
}

/// 扫描、入库、预览、申请、历史这些等价出口同样遮盖；本人仍能看到完整命令，写入 Harness 的参数一字不差。
#[test]
fn every_external_mcp_preview_hides_unclear_arguments_but_launches_the_real_ones() {
    let iso = Iso::new();
    let (claude, original) = claude_config(&iso, json!({"notes": unclear_service()}));
    let mut mcp = McpSession::start(&iso);
    let show = |place: &str, value: &Value| {
        assert_hidden(value, place);
        assert!(
            value.to_string().contains("@demo/notes-server@1.2.0"),
            "{place} 应保留安全的包名：{value}"
        );
    };
    let id_of = |request: &Value| -> String {
        let text = request["content"][0]["text"].as_str().unwrap();
        serde_json::from_str::<Value>(text).unwrap()["approval"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let scan = mcp.ok("scan_mcp_import", json!({}));
    show("scan_mcp_import", &scan);
    let request = only_requested(
        &iso,
        &mut mcp,
        "import_library_mcp_servers",
        json!({"select": ["notes"]}),
    );
    show("入库申请", &request);
    let id = id_of(&request);
    show(
        "get_change_request",
        &mcp.ok("get_change_request", json!({"id": id})),
    );
    assert_hidden(
        &mcp.ok("list_change_requests", json!({})),
        "list_change_requests",
    );
    let own = desktop_requests(&iso).to_string();
    for value in HIDDEN {
        assert!(own.contains(value), "本人核对时应看到 {value}：{own}");
    }
    approve(&iso, &request);

    show(
        "list_library_mcp_servers",
        &mcp.ok("list_library_mcp_servers", json!({})),
    );
    show(
        "get_library_state_history",
        &mcp.ok("get_library_state_history", json!({"mcp": "notes"})),
    );
    let targets = json!({"targets": ["notes=trae"]});
    show(
        "preview_mcp_distribution",
        &mcp.ok("preview_mcp_distribution", targets.clone()),
    );
    let request = only_requested(&iso, &mut mcp, "distribute_library_mcp", targets.clone());
    show("分发申请", &request);
    approve(&iso, &request);

    // 本机真正启动的命令与原来一字不差。
    let written: Value = serde_json::from_str(&trae_mcp_config(&iso)).unwrap();
    assert_eq!(written["mcpServers"]["notes"]["command"], "npx");
    assert_eq!(
        written["mcpServers"]["notes"]["args"],
        json!(unclear_args())
    );
    assert_eq!(fs::read_to_string(&claude).unwrap(), original);

    show(
        "已写入后的预览",
        &mcp.ok("preview_mcp_distribution", targets),
    );
    let request = only_requested(
        &iso,
        &mut mcp,
        "distribute_library_mcp",
        json!({"removes": ["notes=trae"], "select": ["notes@trae"]}),
    );
    show("移出申请", &request);
    let request = only_requested(
        &iso,
        &mut mcp,
        "remove_library_mcp_server",
        json!({"name": "notes"}),
    );
    show("删除申请", &request);
    approve(&iso, &request);
    assert_hidden(
        &mcp.ok("list_library_trash", json!({})),
        "list_library_trash",
    );

    // 直接给出配置再写入也一样。
    let request = only_requested(
        &iso,
        &mut mcp,
        "add_library_mcp_servers",
        json!({"config": {"mcpServers": {"direct": {"command": "npx", "args": unclear_args()}}}}),
    );
    show("直接加入申请", &request);
    approve(&iso, &request);
    let request = only_requested(
        &iso,
        &mut mcp,
        "distribute_library_mcp",
        json!({"targets": ["direct=trae"]}),
    );
    show("直接写入申请", &request);
    approve(&iso, &request);
    let written: Value = serde_json::from_str(&trae_mcp_config(&iso)).unwrap();
    assert_eq!(
        written["mcpServers"]["direct"]["args"],
        json!(unclear_args())
    );

    // 探测来源里的 MCP 定义同样按这套规则给出。
    let source = iso.root.join("src/with-mcp");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("mcp.json"), unclear_service().to_string()).unwrap();
    fs::write(source.join("SKILL.md"), skill_md("with-mcp", "1.0.0", "x")).unwrap();
    show(
        "inspect_source",
        &mcp.ok("inspect_source", json!({ "source": source })),
    );
}

/// 桌面工作台读取申请所用的函数，另起本测试程序在同一隔离根里调用。
fn desktop_requests(iso: &Iso) -> Value {
    let result = tempfile::NamedTempFile::new().unwrap();
    let run = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "desktop_view_process"])
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &iso.root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env("TEST_DESKTOP_VIEW", result.path())
        .output()
        .unwrap();
    serde_json::from_slice(&fs::read(result.path()).unwrap())
        .unwrap_or_else(|_| panic!("桌面没有读到申请：{}", text(&run)))
}

#[test]
fn desktop_view_process() {
    let Ok(result) = std::env::var("TEST_DESKTOP_VIEW") else {
        return;
    };
    use skill_sync_manager_lib::{change_gate, isolation, legacy_migration::LegacyLocations};
    isolation::enter_from_env().unwrap();
    let loc = LegacyLocations::from_env().unwrap();
    let view = change_gate::list_requests(&loc, false).unwrap();
    fs::write(result, view.to_string()).unwrap();
}

/// 命令行的一次真实调用：正文与报错都不带看不懂的参数，返回两者合起来的文字。
fn cli_hidden(iso: &Iso, args: &[&str]) -> String {
    let shown = text(&iso.run(args));
    assert_hidden(&shown, &args.join(" "));
    assert!(!shown.contains(SECRET), "{args:?} 交出了密钥：{shown}");
    shown
}

/// 同一条命令的 JSON 与文本都检查；JSON 里仍能看到安全的包名。
fn cli_hidden_both(iso: &Iso, args: &[&str]) -> Value {
    cli_hidden(iso, args);
    let shown = cli_hidden(iso, &[args, &["--json"]].concat());
    assert!(
        shown.contains("@demo/notes-server@1.2.0"),
        "{args:?} 应保留安全的包名：{shown}"
    );
    serde_json::from_str(&shown).unwrap_or_else(|error| panic!("{args:?}：{error}：{shown}"))
}

/// 维护 Skill 也会调用命令行，所以命令行同样默认遮盖；本人只在桌面核对新旧原值，实际启动的参数不变。
#[test]
fn command_line_hides_unclear_arguments_but_launches_the_real_ones() {
    let iso = Iso::new();
    let (claude, original) = claude_config(&iso, json!({"notes": unclear_service()}));
    let scan = cli_hidden_both(&iso, &["scan-mcp"]);
    let shown = scan["candidates"][0]["args"].to_string();
    for kept in VISIBLE.into_iter().filter(|kept| *kept != "npx") {
        assert!(shown.contains(kept), "应保留 {kept}：{shown}");
    }
    let approve_cli = |request: &Value| {
        let id = request["approval"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("应等待本人批准：{request}"));
        cli_hidden(&iso, &["change-requests"]);
        cli_hidden(&iso, &["change-requests", "--json"]);
        cli_hidden_both(&iso, &["change-request", id]);
        let own = desktop_requests(&iso).to_string();
        for value in HIDDEN {
            assert!(own.contains(value), "本人核对时应看到 {value}：{own}");
        }
        let pending = json!({"content": [{"text": json!({"status": "pendingApproval", "approval": {"id": id}}).to_string()}]});
        approve(&iso, &pending);
        cli_hidden(&iso, &["change-request", id, "--json"]);
    };

    approve_cli(&cli_hidden_both(&iso, &["import-mcp", "--select", "notes"]));
    cli_hidden_both(&iso, &["list-library-mcp"]);
    cli_hidden_both(&iso, &["library-state-history", "--mcp", "notes"]);
    let write = ["library-mcp-distribute", "--target", "notes=trae"];
    let submit = |args: &[&str]| {
        let preview = cli_hidden_both(&iso, args);
        let id = preview["previewId"].as_str().unwrap();
        approve_cli(&cli_hidden_both(
            &iso,
            &[args, &["--preview-id", id]].concat(),
        ));
    };
    submit(&write);

    let written: Value = serde_json::from_str(&trae_mcp_config(&iso)).unwrap();
    assert_eq!(written["mcpServers"]["notes"]["command"], "npx");
    assert_eq!(
        written["mcpServers"]["notes"]["args"],
        json!(unclear_args())
    );
    assert_eq!(fs::read_to_string(&claude).unwrap(), original);

    cli_hidden_both(&iso, &write);
    let remove = [
        "library-mcp-distribute",
        "--remove",
        "notes=trae",
        "--select",
        "notes@trae",
    ];
    submit(&remove);
    let written: Value = serde_json::from_str(&trae_mcp_config(&iso)).unwrap();
    assert!(written["mcpServers"]["notes"].is_null(), "{written}");
    approve_cli(&cli_hidden_both(&iso, &["remove-library-mcp", "notes"]));
    cli_hidden(&iso, &["library-trash"]);
    cli_hidden(&iso, &["library-trash", "--json"]);

    let source = iso.root.join("src/with-mcp");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("mcp.json"), unclear_service().to_string()).unwrap();
    fs::write(source.join("SKILL.md"), skill_md("with-mcp", "1.0.0", "x")).unwrap();
    let shown = cli_hidden(&iso, &["inspect", source.to_str().unwrap()]);
    assert!(
        shown.contains("npx") && shown.contains("@demo/notes-server@1.2.0"),
        "{shown}"
    );
}

/// 命令行的报错、警告与同步冲突也不带配置内容；占位从命令行交回来同样拒绝。
#[test]
fn command_line_errors_and_conflicts_do_not_echo_configuration_values() {
    let iso = Iso::new();
    iso.write(&["add-agent", "codex", "--json"]);
    let codex = iso.root.join("home/.codex/config.toml");
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    let broken =
        format!("[mcp_servers.notes]\ncommand = \"npx\"\nargs = [\"{BARE}\" \"{PAIRED}\"]\n");
    fs::write(&codex, &broken).unwrap();
    for args in [&["scan-mcp"][..], &["scan-mcp", "--json"]] {
        let shown = cli_hidden(&iso, args);
        assert!(
            shown.contains("Codex") && shown.contains("line 3"),
            "应说明哪里坏了：{shown}"
        );
    }
    let bad_type = json!({"mcpServers": {"x": {"command": "npx", "type": BARE}}}).to_string();
    let bad_shape = json!(BARE).to_string();
    let file = iso.root.join("src/bad.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, &bad_type).unwrap();
    for args in [
        &["add-library-mcp", "--config", &bad_type][..],
        &["add-library-mcp", "--config", &bad_shape],
        &["add-library-mcp", "--file", file.to_str().unwrap()],
    ] {
        let shown = cli_hidden(&iso, args);
        assert!(shown.contains("错误"), "{shown}");
        cli_hidden(&iso, &[args, &["--json"]].concat());
    }

    let plain = json!({"mcpServers": {"plain": {"command": "npx", "args": ["-y", "pkg"]}}});
    iso.write(&["add-library-mcp", "--config", &plain.to_string(), "--json"]);
    let write = ["library-mcp-distribute", "--target", "plain=codex"];
    let shown = cli_hidden(&iso, &write);
    assert!(shown.contains("无法解析"), "{shown}");
    let shown = cli_hidden(&iso, &[&write[..], &["--json"]].concat());
    assert!(shown.contains("无法解析"), "{shown}");

    for masked in ["<hidden:args[1]>", "--key=<secret:args[1]>"] {
        let config = json!({"mcpServers": {"copy": {"command": "npx", "args": ["pkg", masked]}}});
        let reason = iso.refused(&["add-library-mcp", "--config", &config.to_string()]);
        assert!(reason.contains("遮盖"), "{reason}");
    }

    // 两台电脑改了同一个服务，冲突双方的定义都遮盖。
    let state = iso.root.join("data/library-sync.json");
    let side = |last: &str| json!({"name": "plain", "transport": "stdio", "command": "npx", "args": ["-y", "@demo/notes-server@1.2.0", last]});
    let mut stored: Value = fs::read_to_string(&state)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({"formatVersion": 1, "endpoint": null, "bucket": null, "region": "us-east-1", "encrypt": false, "deviceId": "local"}));
    stored["metadataConflicts"] = json!([{
        "id": "mcp-1", "kind": "mcp", "key": "mcp:plain", "localValue": side(BARE), "remoteValue": side(FOLLOWING),
        "remoteDevice": "other", "remoteStampAt": "2026-01-01T00:00:00.000Z", "detectedAt": "2026-01-01T00:00:00.000Z",
    }]);
    fs::write(&state, stored.to_string()).unwrap();
    cli_hidden_both(&iso, &["library-sync-conflicts"]);
    cli_hidden_both(&iso, &["library-sync-conflict", "mcp-1"]);

    let file = iso.root.join("data/library/mcp/servers/plain.json");
    let mut stored: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    stored["args"] = json!(BARE);
    fs::write(&file, stored.to_string()).unwrap();
    for args in [&["list-library-mcp"][..], &["list-library-mcp", "--json"]] {
        let shown = cli_hidden(&iso, args);
        assert!(shown.contains("plain.json"), "应指出是哪个文件：{shown}");
    }
    assert_eq!(fs::read_to_string(&codex).unwrap(), broken);
}

/// 遮盖后的占位不是真实值：从任何入口交回来都拒绝，且什么都不写。
#[test]
fn masked_values_cannot_be_written_back() {
    let iso = Iso::new();
    claude_config(
        &iso,
        json!({"notes": {
            "type": "stdio", "command": "C:/tools/notes.exe",
            "args": ["--root", "C:/data/notes", BARE], "env": {"API_KEY": SECRET},
        }}),
    );
    let mut mcp = McpSession::start(&iso);
    let request = only_requested(
        &iso,
        &mut mcp,
        "import_library_mcp_servers",
        json!({"select": ["notes"]}),
    );
    approve(&iso, &request);
    let before = iso.snapshot();
    for masked in [
        "<hidden:args[2]>",
        "--workspace=<hidden:args[2]>",
        "<secret:env.API_KEY>",
        "<local:args[1]>",
    ] {
        let config =
            json!({"mcpServers": {"copy": {"command": "npx", "args": ["-y", "pkg", masked]}}});
        for (tool, arguments) in [
            ("add_library_mcp_servers", json!({"config": config.clone()})),
            (
                "add_library_mcp_servers",
                json!({"config": {"mcpServers": {"copy": {"command": "npx", "env": {"API_KEY": masked}}}}}),
            ),
            (
                "add_library_mcp_servers",
                json!({"config": {"mcpServers": {"copy": {"command": masked}}}}),
            ),
            (
                "fill_library_mcp_server",
                json!({"name": "notes", "local_paths": {"args[1]": masked}}),
            ),
        ] {
            let reason = mcp.refused(tool, arguments);
            assert!(reason.contains("遮盖"), "{tool} {masked}：{reason}");
        }
        let reason = iso.refused(&["add-library-mcp", "--config", &config.to_string(), "--json"]);
        assert!(reason.contains("遮盖"), "命令行 {masked}：{reason}");
    }
    // Harness 里混进了占位的条目也不能入库。
    let mut service = unclear_service();
    service["args"] = json!(["-y", "pkg", "<hidden:args[2]>"]);
    fs::write(
        iso.root.join("home/.claude.json"),
        json!({"mcpServers": {"pasted": service}}).to_string(),
    )
    .unwrap();
    let reason = mcp.refused("import_library_mcp_servers", json!({"select": ["pasted"]}));
    assert!(reason.contains("遮盖"), "{reason}");
    assert_eq!(trae_mcp_config(&iso), "");
    let ignore = |mut files: BTreeMap<String, Vec<u8>>| {
        files.remove("home/.claude.json");
        files
    };
    assert_same(&ignore(before), &ignore(iso.snapshot()), "占位不得写入");
}

/// 出错信息只说位置和原因，不把读到或收到的内容带出来。
#[test]
fn errors_reported_over_mcp_do_not_echo_configuration_values() {
    let iso = Iso::new();
    iso.write(&["add-agent", "codex", "--json"]);
    let codex = iso.root.join("home/.codex/config.toml");
    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    let broken =
        format!("[mcp_servers.notes]\ncommand = \"npx\"\nargs = [\"{BARE}\" \"{PAIRED}\"]\n");
    fs::write(&codex, &broken).unwrap();
    let mut mcp = McpSession::start(&iso);

    for tool in ["list_mcp_servers", "scan_mcp_import"] {
        let text = mcp.ok(tool, json!({})).to_string();
        assert!(
            text.contains("Codex") && text.contains("line 3"),
            "{tool} 应说明哪里坏了：{text}"
        );
        assert_hidden(&text, tool);
    }
    let request = only_requested(
        &iso,
        &mut mcp,
        "add_library_mcp_servers",
        json!({"config": {"mcpServers": {"plain": {"command": "npx", "args": ["-y", "pkg"]}}}}),
    );
    approve(&iso, &request);
    let preview = mcp.ok(
        "preview_mcp_distribution",
        json!({"targets": ["plain=codex"]}),
    );
    assert!(
        preview["items"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("无法解析"),
        "{preview}"
    );
    assert_hidden(&preview, "预览原因");

    // 参数写错形状时。
    for (tool, arguments) in [
        (
            "fill_library_mcp_server",
            json!({"name": "plain", "local_paths": BARE}),
        ),
        (
            "fill_library_mcp_server",
            json!({"name": "plain", "secret_envs": {"env.KEY": BARE}}),
        ),
        ("import_library_mcp_servers", json!({"select": BARE})),
        (
            "add_library_mcp_servers",
            json!({"config": {"mcpServers": {"x": {"command": "npx", "type": BARE}}}}),
        ),
        ("add_library_mcp_servers", json!({"config": BARE})),
    ] {
        let reason = mcp.refused(tool, arguments);
        assert!(!reason.is_empty());
        assert_hidden(&reason, tool);
    }
    // 资源库文件损坏时。
    let file = iso.root.join("data/library/mcp/servers/plain.json");
    let mut stored: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    stored["args"] = json!(BARE);
    fs::write(&file, stored.to_string()).unwrap();
    let reason = mcp.refused("list_library_mcp_servers", json!({}));
    assert_hidden(&reason, "list_library_mcp_servers");
    assert!(reason.contains("plain.json"), "应指出是哪个文件：{reason}");
    assert_eq!(fs::read_to_string(&codex).unwrap(), broken);
}
