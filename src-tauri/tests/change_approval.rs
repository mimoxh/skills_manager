//! 工单 28：CLI、stdio MCP 与桌面共用同一套维护操作（确认码、待批准申请、隔离草稿）。
//!
//! 只通过真实程序调用；全部使用临时隔离根里的合成数据。

#[path = "support/local_s3.rs"]
mod local_s3;

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const COPY_ONLY: &str = "distribution:link,distribution:junction";
const PLAIN: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";

struct Iso {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Iso {
    /// Cursor 与 Trae 两个 Harness；资源库里有一个没有可执行文件的 pdf-tools。
    fn new() -> Self {
        let iso = Self::empty();
        iso.add_skill("pdf-tools", PLAIN, &[]);
        iso
    }

    fn empty() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("iso");
        for dir in [
            "data",
            "hub",
            "src",
            "home/.cursor",
            "home/.trae",
            "home/.codex",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join(".skills-manager-isolation"), "").unwrap();
        let agent = |kind: &str, name: &str| {
            let skills = root.join(format!("home/.{kind}/skills"));
            json!({
                "id": format!("{kind}:{}", skills.display()),
                "name": name,
                "type": kind,
                "skillsPath": skills.to_string_lossy(),
            })
        };
        fs::write(
            root.join("data/state.json"),
            json!({"agents": [agent("cursor", "Cursor"), agent("trae", "Trae"), agent("codex", "Codex")]}).to_string(),
        )
        .unwrap();
        let iso = Self { _temp: temp, root };
        let preview = iso.json(&["migration-preview", "--json"]);
        let id = preview["previewId"].as_str().unwrap().to_string();
        iso.confirmed(&["migration-confirm", "--preview-id", &id, "--json"]);
        iso
    }

    fn source(&self, name: &str, skill_md: &str, extra: &[(&str, &str)]) -> PathBuf {
        let dir = self.root.join("src").join(name);
        write_files(&dir, skill_md, extra);
        dir
    }

    /// 入库并标记两个目标已人工验收；含可执行文件时代替本人在桌面批准。
    fn add_skill(&self, name: &str, skill_md: &str, extra: &[(&str, &str)]) -> String {
        let source = self.source(name, skill_md, extra);
        let list = self.json(&["library-list", "--json"]);
        let known = list["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|skill| skill["name"] == name);
        let mut args = vec!["library-add", source.to_str().unwrap(), "--json"];
        if known {
            args.extend(["--skill", name]);
        }
        let added = self.settled(&args);
        let revision = added["revision"].as_str().expect("revision").to_string();
        for target in ["cursor", "trae"] {
            self.confirmed(&[
                "library-verify",
                &revision,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ]);
        }
        revision
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .env("SKILLS_MANAGER_ISOLATION_ROOT", &self.root)
            .env("SKILLS_MANAGER_TEST_FAIL_POINT", COPY_ONLY)
            .env_remove("SKILLS_MANAGER_TEST_NOW")
            .env_remove("SKILLS_MANAGER_DATA_DIR");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("启动程序失败")
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{args:?} 应成功：{}",
            stderr(&output)
        );
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?} 应输出 JSON：{error}"))
    }

    /// 普通变更：先取确认码，再在 CLI 回传执行。
    fn confirmed(&self, args: &[&str]) -> Value {
        let first = self.json(args);
        let Some(code) = first["confirmation"]["code"].as_str() else {
            return first;
        };
        let mut again = args.to_vec();
        again.extend(["--confirm-code", code]);
        self.json(&again)
    }

    /// 普通变更回传确认码；需要批准的变更由本人在桌面批准。
    fn settled(&self, args: &[&str]) -> Value {
        let first = self.confirmed(args);
        match first["approval"]["id"].as_str() {
            Some(id) => self.desktop("approve", id)["result"].clone(),
            None => first,
        }
    }

    /// 本人在桌面批准或拒绝：子进程里调用桌面命令所用的同一个函数，隔离环境与程序一致。
    fn desktop(&self, action: &str, id: &str) -> Value {
        let output = self.desktop_output(action, id);
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        let line = text
            .lines()
            .find_map(|line| line.split_once("DESKTOP-RESULT:").map(|(_, rest)| rest))
            .unwrap_or_else(|| panic!("桌面 {action} 没有结果：{text}{}", stderr(&output)));
        serde_json::from_str(line).unwrap()
    }

    fn desktop_output(&self, action: &str, id: &str) -> Output {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "desktop_decision_process", "--nocapture"])
            .env("SKILLS_MANAGER_ISOLATION_ROOT", &self.root)
            .env("SKILLS_MANAGER_TEST_FAIL_POINT", COPY_ONLY)
            .env("TEST_DESKTOP_ACTION", action)
            .env("TEST_DESKTOP_ID", id)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .output()
            .expect("启动桌面代理进程失败")
    }

    /// 除确认码与申请的登记目录外，整个隔离根的内容。
    fn snapshot(&self) -> Snapshot {
        let mut out = Snapshot::default();
        let mut dirs = vec![self.root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path
                    .strip_prefix(&self.root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if ["data/change-gate", "secrets", "tmp", "data/catalog-index"]
                    .iter()
                    .any(|skip| rel.starts_with(skip))
                {
                    continue;
                }
                let meta = fs::symlink_metadata(&path).unwrap();
                if meta.is_dir() {
                    out.0.insert(format!("{rel}/"), Vec::new());
                    dirs.push(path);
                } else {
                    out.0.insert(rel, fs::read(&path).unwrap_or_default());
                }
            }
        }
        out
    }

    fn snapshot_without_drafts(&self) -> Snapshot {
        let mut all = self.snapshot();
        all.0.retain(|path, _| {
            !path.starts_with("data/drafts") && !path.starts_with("data/verification")
        });
        all
    }

    /// 隔离根里的全部文件，包括登记目录与机密目录。
    fn everything(&self) -> Snapshot {
        walkdir::WalkDir::new(&self.root)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| {
                let path = entry.path().to_string_lossy().replace('\\', "/");
                (path, fs::read(entry.path()).unwrap_or_default())
            })
            .collect()
    }

    fn gate_files(&self) -> String {
        self.everything()
            .iter()
            .filter(|(path, _)| path.contains("change-gate"))
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).to_string())
            .collect()
    }

    fn library_skill(&self, name: &str) -> Option<Value> {
        self.json(&["library-list", "--json"])["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|skill| skill["name"] == name)
            .cloned()
    }

    fn agent(&self, kind: &str) -> String {
        let skills = self.root.join(format!("home/.{kind}/skills"));
        format!("{kind}:{}", skills.display())
    }

    fn installed(&self, harness: &str, skill: &str) -> bool {
        self.root
            .join(format!("home/.{harness}/skills/{skill}/SKILL.md"))
            .is_file()
    }
}

fn write_files(dir: &Path, skill_md: &str, extra: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("SKILL.md"), skill_md).unwrap();
    for (rel, text) in extra {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// 文件快照；断言失败时只显示变化的路径。
#[derive(Default, Clone)]
struct Snapshot(BTreeMap<String, Vec<u8>>);

impl std::ops::Deref for Snapshot {
    type Target = BTreeMap<String, Vec<u8>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FromIterator<(String, Vec<u8>)> for Snapshot {
    fn from_iter<T: IntoIterator<Item = (String, Vec<u8>)>>(items: T) -> Self {
        Self(items.into_iter().collect())
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        let changed: Vec<&String> = self
            .0
            .keys()
            .chain(other.0.keys())
            .filter(|path| self.0.get(*path) != other.0.get(*path))
            .collect();
        if !changed.is_empty() {
            eprintln!("发生变化的路径：{changed:?}");
        }
        changed.is_empty()
    }
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} 个路径", self.0.len())
    }
}

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Iso) -> Self {
        let mut child = iso
            .command()
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 MCP 失败");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        // 首次列出 Harness 时，现有逻辑会把中枢登记进 state.json；先做掉，不算进后面的比较。
        session.ok("list_agents", json!({}));
        session
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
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
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn code(response: &Value) -> String {
    response["confirmation"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("应返回确认码：{response}"))
        .to_string()
}

#[test]
fn mcp_install_previews_first_then_runs_once_with_the_returned_code() {
    let iso = Iso::new();
    let mut mcp = McpSession::start(&iso);
    let request = json!({"name": "pdf-tools", "targets": ["cursor"]});
    let before = iso.snapshot();

    let preview = mcp.ok("distribute_library_skill", request.clone());
    assert_eq!(preview["status"], "needsConfirmation");
    assert_eq!(preview["executed"], false);
    let code = code(&preview);
    assert_eq!(iso.snapshot(), before, "只预览，不改动 Harness 与资源库");

    let confirm = json!({"name": "pdf-tools", "targets": ["cursor"], "confirm_code": code});
    let done = mcp.ok("distribute_library_skill", confirm.clone());
    assert_eq!(done["executed"], true);
    assert_eq!(
        done["previewId"], preview["previewId"],
        "执行的就是预览过的内容"
    );
    assert_eq!(done["summary"]["succeeded"], 1);
    assert!(iso.installed("cursor", "pdf-tools"));
    assert!(!iso.installed("trae", "pdf-tools"));

    let after = iso.snapshot();
    let reason = mcp.refused("distribute_library_skill", confirm);
    assert!(reason.contains("已使用"), "{reason}");
    assert_eq!(iso.snapshot(), after, "重放不得产生任何改动");
}

/// 桌面本人的操作：由测试另起本程序调用；平时没有环境变量，直接返回。
#[test]
fn desktop_decision_process() {
    let Ok(action) = std::env::var("TEST_DESKTOP_ACTION") else {
        return;
    };
    let id = std::env::var("TEST_DESKTOP_ID").unwrap();
    skill_sync_manager_lib::isolation::enter_from_env().unwrap();
    let loc = skill_sync_manager_lib::legacy_migration::LegacyLocations::from_env().unwrap();
    use skill_sync_manager_lib::change_gate;
    let result = match action.as_str() {
        "approve" => change_gate::approve(&change_gate::Ctx::new(&loc, None), &id),
        "reject" => change_gate::reject(&loc, &id),
        "mcp-servers" => {
            skill_sync_manager_lib::service::AppService::with_data_dir(loc.data_dir.clone())
                .and_then(|service| service.list_library_mcp_servers_for_desktop())
                .map(|servers| serde_json::to_value(servers).unwrap())
        }
        "distribute" => skill_sync_manager_lib::distribution::preview_distribution(
            &loc,
            &skill_sync_manager_lib::distribution::DistributionRequest {
                skill: id,
                targets: vec!["cursor".into()],
                removes: vec![],
                replaces: vec![],
                choices: vec![],
                preview_id: None,
                select: vec![],
                deselect: vec![],
            },
        )
        .map(|preview| serde_json::to_value(preview).unwrap()),
        other => panic!("未知桌面操作：{other}"),
    };
    let value = result.unwrap_or_else(|error| json!({"error": error.to_string()}));
    println!("DESKTOP-RESULT:{value}");
}

const SCRIPT: &[(&str, &str)] = &[("run.sh", "#!/bin/sh\necho hi\n")];

impl Iso {
    fn refused(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            !output.status.success(),
            "{args:?} 应被拒绝：{}",
            stdout(&output)
        );
        stderr(&output)
    }

    /// 只预览或只登记申请：不改动任何内容，返回未执行的结果。
    fn untouched(&self, args: &[&str]) -> Value {
        let before = self.snapshot();
        let value = self.json(args);
        assert_eq!(self.snapshot(), before, "{args:?} 未确认前不得改动任何内容");
        value
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn with_code<'a>(args: &[&'a str], code: &'a str) -> Vec<&'a str> {
    let mut all = args.to_vec();
    all.extend(["--confirm-code", code]);
    all
}

#[test]
fn cli_install_runs_only_with_its_code_and_only_once() {
    let iso = Iso::new();
    let args = [
        "library-install",
        "pdf-tools",
        "--target",
        "cursor",
        "--json",
    ];
    let first = iso.untouched(&args);
    assert_eq!(first["status"], "needsConfirmation");
    assert_eq!(first["executed"], false);

    // 旧流程只回传预览编号：仍然只是预览。
    let id = first["previewId"].as_str().unwrap();
    let mut old = args.to_vec();
    old.extend(["--preview-id", id]);
    let second = iso.untouched(&old);
    assert_eq!(second["executed"], false);
    assert_eq!(second["status"], "needsConfirmation");

    let code = code(&second);
    let done = iso.json(&with_code(&old, &code));
    assert_eq!(done["executed"], true);
    assert_eq!(done["previewId"], second["previewId"]);
    assert!(iso.installed("cursor", "pdf-tools"));

    let after = iso.snapshot();
    let reason = iso.refused(&with_code(&old, &code));
    assert!(reason.contains("已使用"), "{reason}");
    assert_eq!(iso.snapshot(), after);
}

#[test]
fn text_mode_shows_the_code_and_how_to_use_it() {
    let iso = Iso::new();
    let output = iso.run(&["library-category-add", "写作"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("--confirm-code"), "{text}");
    assert!(!text.contains("已添加分类"), "{text}");
}

#[test]
fn code_is_void_once_parameters_or_content_differ() {
    let iso = Iso::new();
    let cursor = [
        "library-install",
        "pdf-tools",
        "--target",
        "cursor",
        "--json",
    ];
    let trae = ["library-install", "pdf-tools", "--target", "trae", "--json"];

    let first = code(&iso.json(&cursor));
    let before = iso.snapshot();
    let reason = iso.refused(&with_code(&trae, &first));
    assert!(reason.contains("参数"), "{reason}");
    assert_eq!(iso.snapshot(), before, "换了目标不得执行");

    // 目标位置在预览之后被放了别的内容：确认码失效，改回去也不能再用。
    let place = iso.root.join("home/.cursor/skills/pdf-tools");
    write_files(&place, "---\nname: other\n---\n", &[]);
    let changed = iso.snapshot();
    let reason = iso.refused(&with_code(&cursor, &first));
    assert!(reason.contains("变化"), "{reason}");
    assert_eq!(iso.snapshot(), changed, "失效后不得执行");
    fs::remove_dir_all(&place).unwrap();
    let reason = iso.refused(&with_code(&cursor, &first));
    assert!(reason.contains("失效"), "{reason}");
    assert!(!iso.installed("cursor", "pdf-tools"));

    // 重新预览后可以执行。
    let again = code(&iso.json(&cursor));
    assert_eq!(iso.json(&with_code(&cursor, &again))["executed"], true);
}

#[test]
fn source_changed_after_preview_is_not_ingested() {
    let iso = Iso::empty();
    let source = iso.source("notes", PLAIN, &[]);
    let args = ["library-add", source.to_str().unwrap(), "--json"];
    let code = code(&iso.untouched(&args));
    fs::write(source.join("SKILL.md"), format!("{PLAIN}\n后来加的内容\n")).unwrap();
    let before = iso.snapshot();
    let reason = iso.refused(&with_code(&args, &code));
    assert!(reason.contains("变化"), "{reason}");
    assert_eq!(iso.snapshot(), before);
}

#[test]
fn expired_code_is_refused() {
    let iso = Iso::new();
    let args = [
        "library-install",
        "pdf-tools",
        "--target",
        "cursor",
        "--json",
    ];
    let at = |time: &str, args: &[&str]| {
        iso.command()
            .env("SKILLS_MANAGER_TEST_NOW", time)
            .args(args)
            .output()
            .unwrap()
    };
    let first = at("2026-12-21T08:00:00Z", &args);
    let preview: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(preview["confirmation"]["expiresAt"], "2026-12-21T08:10:00Z");
    let code = code(&preview);
    let before = iso.snapshot();
    let late = at("2026-12-21T08:10:01Z", &with_code(&args, &code));
    assert!(!late.status.success());
    assert!(stderr(&late).contains("过期"), "{}", stderr(&late));
    assert_eq!(iso.snapshot(), before);
    let missing = iso.refused(&with_code(&args, "AAAA-BBBB-CCCC"));
    assert!(missing.contains("无效"), "{missing}");
}

/// 同一个 MCP 进程里确认码过期：拒绝且零写入，重新预览后才能执行。
#[test]
fn expired_code_is_refused_over_mcp_without_writing() {
    let iso = Iso::empty();
    let source = iso.source("notes", &PLAIN.replace("pdf-tools", "notes"), &[]);
    let mut mcp = McpSession::start(&iso);
    let request = json!({"source": source});
    let with = |code: &str| json!({"source": source, "confirm_code": code});
    let first = code(&mcp.ok("add_library_skill", request.clone()));
    // 确认码只在这个进程里有效，不能换时钟重启；改登记的到期时间来模拟时间过去。
    let path = iso.root.join("data/change-gate/codes.json");
    let mut codes: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(codes["codes"].as_array().unwrap().len(), 2, "{codes}");
    let last = codes["codes"].as_array_mut().unwrap().last_mut().unwrap();
    assert_eq!(last["state"], "issued");
    last["expiresAt"] = json!((chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339());
    fs::write(&path, codes.to_string()).unwrap();

    let before = iso.snapshot();
    let reason = mcp.refused("add_library_skill", with(&first));
    assert!(reason.contains("过期"), "{reason}");
    assert_eq!(iso.snapshot(), before, "过期后不得写入");
    let again = code(&mcp.ok("add_library_skill", request));
    assert_eq!(mcp.ok("add_library_skill", with(&again))["skill"], "notes");
}

/// add_library_skill 正常入库：先预览零写入，确认后资源库里就是预览过的内容，来源文件夹不动。
#[test]
fn mcp_adds_a_skill_to_the_library_after_confirmation() {
    let iso = Iso::new();
    let body = PLAIN.replace("pdf-tools", "notes");
    let source = iso.source("notes", &body, &[("docs/说明.md", "说明")]);
    let mut mcp = McpSession::start(&iso);
    let mut request = json!({"source": source});
    let before = iso.snapshot();
    let preview = mcp.ok("add_library_skill", request.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_eq!(preview["executed"], false);
    assert_eq!(iso.snapshot(), before);

    request["confirm_code"] = json!(code(&preview));
    let done = mcp.ok("add_library_skill", request.clone());
    assert_eq!(done["skill"], "notes", "{done}");
    let revision = done["revision"].as_str().unwrap();
    assert_eq!(
        preview["preview"]["outcome"]["revision"], revision,
        "{preview}"
    );
    let content = iso
        .root
        .join("data/library/revisions")
        .join(revision.trim_start_matches("sha256:"));
    assert_eq!(
        fs::read_to_string(content.join("content/SKILL.md")).unwrap(),
        body
    );
    assert_eq!(
        fs::read_to_string(content.join("content/docs/说明.md")).unwrap(),
        "说明"
    );
    let skill = mcp.ok("get_library_skill", json!({"name": "notes"}));
    assert_eq!(find_revision(&skill), revision);
    let after = iso.snapshot();
    assert!(before
        .iter()
        .filter(|(path, _)| path.starts_with("src/") || path.starts_with("home/"))
        .all(|(path, bytes)| after.get(path) == Some(bytes)));
    assert!(!iso.installed("cursor", "notes") && !iso.installed("trae", "notes"));
    let reason = mcp.refused("add_library_skill", request);
    assert!(reason.contains("已使用"), "{reason}");
    assert_eq!(iso.snapshot(), after);
}

#[test]
fn code_only_works_at_the_entry_that_asked_for_it() {
    let iso = Iso::new();
    let args = [
        "library-install",
        "pdf-tools",
        "--target",
        "cursor",
        "--json",
    ];
    let request =
        |code: &str| json!({"name": "pdf-tools", "targets": ["cursor"], "confirm_code": code});
    let mut mcp = McpSession::start(&iso);
    let mut other = McpSession::start(&iso);

    let from_cli = code(&iso.json(&args));
    let from_mcp = code(&mcp.ok(
        "distribute_library_skill",
        json!({"name": "pdf-tools", "targets": ["cursor"]}),
    ));
    let before = iso.snapshot();
    let reason = mcp.refused("distribute_library_skill", request(&from_cli));
    assert!(reason.contains("只能在 CLI"), "{reason}");
    let reason = iso.refused(&with_code(&args, &from_mcp));
    assert!(reason.contains("只能在 MCP"), "{reason}");
    let reason = other.refused("distribute_library_skill", request(&from_mcp));
    assert!(reason.contains("另一个 MCP 会话"), "{reason}");
    assert_eq!(iso.snapshot(), before);

    // 被别处误用不影响原入口。
    assert_eq!(
        mcp.ok("distribute_library_skill", request(&from_mcp))["executed"],
        true
    );
}

#[test]
fn concurrent_replays_execute_exactly_once() {
    let iso = Iso::empty();
    let source = iso.source("notes", PLAIN, &[]);
    let args = ["library-add", source.to_str().unwrap(), "--json"];
    let code = code(&iso.json(&args));
    let all = with_code(&args, &code);
    let children: Vec<_> = (0..6)
        .map(|_| {
            iso.command()
                .args(&all)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let outputs: Vec<Output> = children
        .into_iter()
        .map(|child| child.wait_with_output().unwrap())
        .collect();
    assert_eq!(
        outputs
            .iter()
            .filter(|output| output.status.success())
            .count(),
        1
    );
    for output in outputs.iter().filter(|output| !output.status.success()) {
        assert!(stderr(output).contains("已使用"), "{}", stderr(output));
    }
    assert_eq!(
        iso.json(&["library-list", "--json"])["skills"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// 每个 CLI 写命令（含旧的 --yes、-y）都先停在预览：不改动、不执行。
#[test]
fn every_cli_write_command_stops_for_confirmation() {
    let iso = Iso::new();
    let custom = iso.root.join("home/mine/skills");
    fs::create_dir_all(&custom).unwrap();
    let added = iso.confirmed(&[
        "add-agent",
        "custom",
        "--name",
        "我的",
        "--path",
        custom.to_str().unwrap(),
        "--json",
    ]);
    let custom_id = added["id"].as_str().unwrap().to_string();
    let hidden = iso.root.join("home/hidden/skills");
    fs::create_dir_all(&hidden).unwrap();
    let added = iso.confirmed(&[
        "add-agent",
        "custom",
        "--name",
        "已隐藏的",
        "--path",
        hidden.to_str().unwrap(),
        "--json",
    ]);
    let hidden_id = added["id"].as_str().unwrap().to_string();
    iso.confirmed(&["hide-agent", &hidden_id, "--json"]);
    iso.confirmed(&["library-category-add", "写作", "--json"]);
    iso.confirmed(&[
        "library-category-set",
        "pdf-tools",
        "--category",
        "写作",
        "--json",
    ]);
    let second = iso.add_skill("pdf-tools", &PLAIN.replace("1.2.0", "1.3.0"), &[]);
    let plain_source = iso.source("notes", &PLAIN.replace("pdf-tools", "notes"), &[]);
    let source = plain_source.to_str().unwrap();
    let hub = iso.root.join("hub");
    // 旧命令名保留，但只走资源库：确认前不写，确认后也不再写旧中枢。
    let memo = iso.source("memo", &PLAIN.replace("pdf-tools", "memo"), &[]);
    let install = ["install", memo.to_str().unwrap(), "-y"];
    let asked = stdout(&iso.run(&install));
    assert!(iso.library_skill("memo").is_none(), "未确认前不入库");
    let code = asked
        .split_whitespace()
        .find(|word| word.len() == 14 && word.matches('-').count() == 2 && !word.starts_with('-'))
        .expect("确认码")
        .to_string();
    let done = iso.run(&[&install[..], &["--confirm-code", &code]].concat());
    assert!(done.status.success(), "{}", stderr(&done));
    assert!(iso.library_skill("memo").is_some(), "确认后应已入库");
    assert!(!hub.join("memo").exists(), "不再写入旧中枢");
    iso.confirmed(&[
        "library-distribute",
        "pdf-tools",
        "--target",
        "trae",
        "--json",
    ]);

    write_files(
        &iso.root.join("home/.trae/skills/loose"),
        &PLAIN.replace("pdf-tools", "loose"),
        &[],
    );
    let scan = iso.json(&["harness-scan", "--json"]);
    let loose = scan["skills"][0]["id"]
        .as_str()
        .expect("可接管项")
        .to_string();

    let cases: Vec<Vec<&str>> = vec![
        vec!["library-add", source],
        vec!["library-import", source, "--select", "."],
        vec![
            "library-verify",
            &second,
            "--target",
            "cursor",
            "--manual",
            "failed",
        ],
        vec!["library-recommend", "pdf-tools", "--version", "1.3.0"],
        vec!["harness-takeover", "--select", &loose],
        vec!["library-category-add", "新的"],
        vec!["library-category-rename", "写作", "写文章"],
        vec!["library-category-delete", "写作", "--yes"],
        vec!["library-category-set", "pdf-tools", "--none"],
        vec!["library-category-unlock", "pdf-tools"],
        vec!["library-delete", "pdf-tools"],
        vec![
            "library-delete",
            "pdf-tools",
            "--variant",
            "general",
            "--version",
            "1.3.0",
        ],
        vec!["library-sync-config", "--interval", "30"],
        vec!["library-sync-decide", &second, "--exclude"],
        vec![
            "library-ai-config",
            "--endpoint",
            "http://127.0.0.1:9/v1",
            "--model",
            "m",
        ],
        vec!["harness-category-link", "cursor", "写作"],
        vec!["library-install", "pdf-tools", "--target", "cursor"],
        vec!["library-distribute", "pdf-tools", "--target", "cursor"],
        vec!["add-agent", "opencode"],
        vec!["edit-agent", &custom_id, "--name", "改名"],
        vec!["hide-agent", &custom_id],
        vec!["unhide-agent", &hidden_id],
        vec!["uninstall", "pdf-tools"],
        vec!["uninstall", "pdf-tools", "--all"],
        vec!["install", source, "-y", "--conflict", "rename"],
        vec!["migration-rollback", "--yes"],
    ];
    for case in &cases {
        let before = iso.snapshot();
        let output = iso.run(case);
        assert!(output.status.success(), "{case:?}：{}", stderr(&output));
        let text = stdout(&output);
        assert!(
            text.contains("--confirm-code"),
            "{case:?} 应给出确认码：{text}"
        );
        assert_eq!(iso.snapshot(), before, "{case:?} 未确认前不得改动");
    }
}

#[test]
fn confirm_code_is_an_unknown_argument_for_read_commands() {
    let iso = Iso::new();
    let reason = iso.refused(&["library-list", "--confirm-code", "AAAA-BBBB-CCCC"]);
    assert!(reason.contains("未知参数"), "{reason}");
}

#[test]
fn executable_content_only_creates_a_request_that_the_desktop_must_approve() {
    let iso = Iso::empty();
    iso.add_skill("runner", &PLAIN.replace("pdf-tools", "runner"), SCRIPT);
    let args = [
        "library-distribute",
        "runner",
        "--target",
        "cursor",
        "--json",
    ];

    // 只看预览：说明需要批准，但不登记申请。
    let preview = iso.untouched(&args);
    assert_eq!(preview["status"], "needsApproval");
    assert!(preview.get("confirmation").is_none());
    let waiting = |iso: &Iso| {
        iso.json(&["change-requests", "--json"])["requests"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|request| request["status"] == "pending")
            .count()
    };
    assert_eq!(waiting(&iso), 0);

    let mut submit = args.to_vec();
    submit.extend(["--preview-id", preview["previewId"].as_str().unwrap()]);
    let pending = iso.untouched(&submit);
    assert_eq!(pending["status"], "pendingApproval");
    assert!(pending.get("confirmation").is_none(), "不发确认码");
    assert!(pending["approval"]["reasons"][0]
        .as_str()
        .unwrap()
        .contains("run.sh"));
    let id = pending["approval"]["id"].as_str().unwrap().to_string();

    // MCP 只能发起同样的申请，也不能批准。
    let mut mcp = McpSession::start(&iso);
    let request = json!({"name": "runner", "targets": ["cursor"]});
    let same = mcp.ok("distribute_library_skill", request);
    assert_eq!(same["status"], "pendingApproval");
    assert_eq!(same["approval"]["id"], json!(id), "相同申请不重复登记");
    assert_eq!(waiting(&iso), 1);
    let tools = mcp.request("tools/list", json!({}));
    assert!(
        !tools.to_string().contains("approve_change"),
        "MCP 没有批准工具"
    );
    assert!(!iso.run(&["approve-change-request", &id]).status.success());
    assert!(!iso.installed("cursor", "runner"));

    let done = iso.desktop("approve", &id);
    assert_eq!(done["status"], "approved");
    assert_eq!(done["result"]["summary"]["succeeded"], 1);
    assert!(iso.installed("cursor", "runner"));
    let after = iso.snapshot();
    let again = iso.desktop("approve", &id);
    assert!(
        again["error"].as_str().unwrap().contains("已经处理过"),
        "{again}"
    );
    assert_eq!(iso.snapshot(), after);
    assert_eq!(
        mcp.ok("get_change_request", json!({"id": id}))["status"],
        "approved"
    );
}

#[test]
fn rejected_or_outdated_requests_never_execute() {
    let iso = Iso::empty();
    iso.add_skill("runner", &PLAIN.replace("pdf-tools", "runner"), SCRIPT);
    let mut mcp = McpSession::start(&iso);
    let mut ask = |target: &str| {
        mcp.ok(
            "distribute_library_skill",
            json!({"name": "runner", "targets": [target]}),
        )["approval"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let refused = ask("cursor");
    let outdated = ask("trae");
    let before = iso.snapshot();
    assert_eq!(iso.desktop("reject", &refused)["status"], "rejected");
    assert!(iso.desktop("approve", &refused)["error"].is_string());
    assert_eq!(iso.snapshot(), before);

    write_files(&iso.root.join("home/.trae/skills/runner"), "别的内容", &[]);
    let before = iso.snapshot();
    let result = iso.desktop("approve", &outdated);
    assert!(
        result["error"].as_str().unwrap().contains("变化"),
        "{result}"
    );
    assert_eq!(iso.snapshot(), before);
    assert_eq!(
        iso.json(&["change-request", &outdated, "--json"])["status"],
        "invalid"
    );
}

#[test]
fn permission_declarations_need_desktop_approval() {
    let iso = Iso::new();
    let source = iso.source(
        "pdf-tools",
        &PLAIN
            .replace("1.2.0", "1.3.0")
            .replace("description:", "allowed-tools: Bash\ndescription:"),
        &[],
    );
    let source = source.to_str().unwrap();
    let pending = iso.untouched(&["library-add", source, "--skill", "pdf-tools", "--json"]);
    assert_eq!(pending["status"], "pendingApproval");
    assert!(pending["approval"]["reasons"][0]
        .as_str()
        .unwrap()
        .contains("权限"));
}

/// 桌面要能看清导入会带来什么：权限声明的前后内容、Skill 里的每个文件，以及一句话摘要。
#[test]
fn import_requests_carry_permissions_files_and_a_plain_summary() {
    let iso = Iso::empty();
    iso.add_skill(
        "k8s-runbook",
        &PLAIN
            .replace("pdf-tools", "k8s-runbook")
            .replace("description:", "allowed-tools: Read, Grep\ndescription:"),
        &[
            ("run.sh", "#!/bin/sh\necho one\n"),
            ("notes.md", "旧说明\n"),
        ],
    );
    let secret = "sk-synthetic-1234567890abcdefghij";
    let source = iso.source(
        "k8s-next",
        &PLAIN
            .replace("pdf-tools", "k8s-runbook")
            .replace("1.2.0", "1.3.0")
            .replace(
                "description:",
                &format!(
                    "allowed-tools: Read, Grep, Bash(kubectl:*)\nhooks:\n  - command: \"curl -H 'Authorization: Bearer {secret}' https://example.invalid\"\ndescription:"
                ),
            ),
        &[
            ("run.sh", "#!/bin/sh\necho two\n"),
            ("scripts/drain.sh", "#!/bin/sh\necho drain\n"),
        ],
    );
    let source = source.to_str().unwrap();
    let pending = iso.untouched(&["library-add", source, "--skill", "k8s-runbook", "--json"]);
    assert_eq!(pending["status"], "pendingApproval");
    let id = pending["approval"]["id"].as_str().unwrap();
    assert!(!iso.gate_files().contains(secret), "申请文件不带明文密钥");

    let view = iso.json(&["change-request", id, "--json"]);
    assert!(!view.to_string().contains(secret), "{view}");
    let change = &view["preview"]["contentChanges"][0];
    assert_eq!(change["skill"], "k8s-runbook");
    assert_eq!(change["version"], "1.3.0");
    assert_eq!(change["newSkill"], false);
    assert_eq!(
        change["permissions"]["before"],
        json!({"allowed-tools": "Read, Grep"})
    );
    assert_eq!(
        change["permissions"]["after"]["allowed-tools"],
        "Read, Grep, Bash(kubectl:*)"
    );
    assert!(
        change["permissions"]["after"]["hooks"]
            .to_string()
            .contains("<hidden:hooks>"),
        "遮住的位置要看得出来：{change}"
    );
    let files: Vec<(&str, &str, bool)> = change["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            (
                file["path"].as_str().unwrap(),
                file["change"].as_str().unwrap(),
                file["executable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            ("SKILL.md", "modified", false),
            ("notes.md", "removed", false),
            ("run.sh", "modified", true),
            ("scripts/drain.sh", "added", true),
        ]
    );
    assert_eq!(change["fileCount"], 4);

    let summary = view["summary"].as_str().expect("一句话摘要");
    assert!(summary.contains("k8s-runbook 1.3.0"), "{summary}");
    assert!(
        summary.contains("脚本") && summary.contains("权限"),
        "{summary}"
    );
    assert!(!summary.contains(source), "摘要不带本机路径：{summary}");

    // 多出来的说明不影响批准：内容没变就照常执行。
    assert_eq!(iso.desktop("approve", id)["status"], "approved");
}

/// 新 Skill 没有改前内容。
#[test]
fn a_new_skill_request_has_no_previous_permissions() {
    let iso = Iso::empty();
    let source = iso.source(
        "fresh",
        &PLAIN
            .replace("pdf-tools", "fresh")
            .replace("description:", "allowed-tools: Bash\ndescription:"),
        &[],
    );
    let pending = iso.untouched(&["library-add", source.to_str().unwrap(), "--json"]);
    let id = pending["approval"]["id"].as_str().unwrap();
    let view = iso.json(&["change-request", id, "--json"]);
    let change = &view["preview"]["contentChanges"][0];
    assert_eq!(change["newSkill"], true);
    assert_eq!(change["permissions"]["before"], Value::Null);
    assert_eq!(change["files"][0]["path"], "SKILL.md");
    assert_eq!(change["files"][0]["change"], "added");
    assert_eq!(change["fileCount"], 1);
}

#[test]
fn mcp_requests_are_summarised_by_name_without_arguments_or_secrets() {
    let iso = Iso::new();
    let secret = "sk-synthetic-1234567890abcdef";
    let config = json!({"mcpServers": {"demo": {
        "command": "npx", "args": ["-y", "demo-server"], "env": {"API_KEY": secret}
    }}})
    .to_string();
    let pending = iso.untouched(&["add-library-mcp", "--config", &config, "--json"]);
    let id = pending["approval"]["id"].as_str().unwrap();
    let summary = |id: &str| {
        iso.json(&["change-request", id, "--json"])["summary"]
            .as_str()
            .expect("一句话摘要")
            .to_string()
    };
    assert_eq!(summary(id), "把 MCP 服务「demo」加入资源库");
    iso.desktop("approve", id);

    let mut mcp = McpSession::start(&iso);
    let pending = mcp.ok("distribute_library_mcp", json!({"targets": ["demo=codex"]}));
    let id = pending["approval"]["id"].as_str().unwrap();
    assert_eq!(summary(id), "把 MCP 服务「demo」写入 Codex");
}

#[test]
fn mcp_launch_commands_need_desktop_approval_from_every_entry() {
    let iso = Iso::new();
    let secret = "sk-synthetic-1234567890abcdef";
    let config = json!({"mcpServers": {"demo": {
        "command": "npx", "args": ["-y", "demo-server"], "env": {"API_KEY": secret}
    }}})
    .to_string();
    let pending = iso.untouched(&["add-library-mcp", "--config", &config, "--json"]);
    assert_eq!(pending["status"], "pendingApproval");
    assert!(!pending.to_string().contains(secret), "预览不带密钥");
    let id = pending["approval"]["id"].as_str().unwrap();
    assert!(!iso.gate_files().contains(secret), "申请文件不带明文密钥");
    let view = iso.json(&["change-request", id, "--json"]);
    assert!(
        view.to_string().contains("demo-server"),
        "本人能看到启动命令：{view}"
    );
    assert!(!view.to_string().contains(secret));
    assert_eq!(iso.desktop("approve", id)["status"], "approved");
    assert_eq!(iso.json(&["list-library-mcp", "--json"])[0]["name"], "demo");

    let mut mcp = McpSession::start(&iso);
    let before = iso.snapshot();
    for (tool, arguments) in [
        ("distribute_library_mcp", json!({"targets": ["demo=codex"]})),
        ("remove_library_mcp_server", json!({"name": "demo"})),
        (
            "add_library_mcp_servers",
            json!({"config": {"mcpServers": {"x": {"command": "node", "args": ["a.js"]}}}}),
        ),
    ] {
        let pending = mcp.ok(tool, arguments);
        assert_eq!(pending["status"], "pendingApproval", "{tool}：{pending}");
        assert_eq!(iso.snapshot(), before, "{tool} 待批准时不得改动");
    }
    let preview = iso.json(&["library-mcp-distribute", "--target", "demo=codex", "--json"]);
    assert_eq!(preview["status"], "needsApproval");
    assert_eq!(iso.snapshot(), before);

    let pending = mcp.ok("distribute_library_mcp", json!({"targets": ["demo=codex"]}));
    let id = pending["approval"]["id"].as_str().unwrap();
    let view = iso.json(&["change-request", id, "--json"]).to_string();
    assert!(
        view.contains("demo-server"),
        "分发申请也要给出启动命令：{view}"
    );
    assert!(!view.contains(secret));
    iso.desktop("approve", id);
    let written = fs::read_to_string(iso.root.join("home/.codex/config.toml")).unwrap();
    assert!(written.contains("demo-server"));
    // 已写入后移除同样要批准。
    let pending = mcp.ok(
        "distribute_library_mcp",
        json!({"removes": ["demo=codex"], "select": ["demo@codex"]}),
    );
    assert_eq!(pending["status"], "pendingApproval");
    assert_eq!(
        fs::read_to_string(iso.root.join("home/.codex/config.toml")).unwrap(),
        written
    );
}

/// 本机路径只给桌面界面：资源库文件、命令行和 MCP 都看不到，密钥在哪里都不出现。
#[test]
fn local_mcp_paths_are_shown_only_on_the_desktop() {
    let iso = Iso::new();
    let secret = "sk-synthetic-1234567890abcdef";
    let config = json!({"mcpServers": {"files": {
        "command": "npx",
        "args": ["-y", "files-server", "/home/fake-sm/Notes"],
        "env": {"API_KEY": secret}
    }}})
    .to_string();
    iso.settled(&["add-library-mcp", "--config", &config, "--json"]);

    let servers = iso.desktop("mcp-servers", "-");
    assert_eq!(servers[0]["name"], "files");
    assert_eq!(servers[0]["args"][2], "<local:args[2]>", "定义仍是占位");
    assert_eq!(
        servers[0]["localPathValues"],
        json!({"args[2]": "/home/fake-sm/Notes"})
    );
    assert!(!servers.to_string().contains(secret), "{servers}");

    let listed = iso.json(&["list-library-mcp", "--json"]);
    let mut mcp = McpSession::start(&iso);
    let external = mcp.ok("list_library_mcp_servers", json!({}));
    for (entry, shown) in [("CLI", &listed), ("MCP", &external)] {
        let text = shown.to_string();
        assert!(!text.contains("localPathValues"), "{entry}：{text}");
        assert!(!text.contains("/home/fake-sm"), "{entry}：{text}");
    }
    for (path, bytes) in iso.everything().iter() {
        if path.contains("/data/library/") {
            assert!(
                !String::from_utf8_lossy(bytes).contains("/home/fake-sm"),
                "可同步的资源库文件不得带本机路径：{path}"
            );
        }
    }
}

#[test]
fn invalid_input_is_refused_with_the_same_reason_everywhere() {
    let iso = Iso::new();
    let mut mcp = McpSession::start(&iso);
    let before = iso.snapshot();
    let cli = iso.refused(&["library-distribute", "没有的", "--target", "cursor"]);
    let from_mcp = mcp.refused(
        "distribute_library_skill",
        json!({"name": "没有的", "targets": ["cursor"]}),
    );
    let desktop = iso.desktop("distribute", "没有的")["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(from_mcp, desktop);
    assert!(cli.contains(&desktop), "{cli} / {desktop}");

    let empty = iso.root.join("src/empty");
    fs::create_dir_all(&empty).unwrap();
    let before_add = iso.snapshot();
    let cli = iso.refused(&["library-add", empty.to_str().unwrap()]);
    let from_mcp = mcp.refused("add_library_skill", json!({"source": empty}));
    assert!(cli.contains(&from_mcp), "{cli} / {from_mcp}");
    assert!(before.len() < before_add.len());
    assert_eq!(iso.snapshot(), before_add);
    assert!(
        !iso.root.join("data/change-gate/codes.json").exists()
            || !iso.gate_files().contains("\"issued\"")
    );
}

#[test]
fn codes_never_reach_disk_logs_or_backups() {
    let iso = Iso::new();
    let output = iso.run(&["library-category-add", "写作", "--json"]);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    let code = code(&value);
    assert!(!stderr(&output).contains(&code), "确认码不进日志");
    let bare = code.replace('-', "");
    for (path, bytes) in iso.everything().0 {
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(&code) && !text.contains(&bare),
            "{path} 含有确认码"
        );
    }
    // 登记目录还在时重新备份：真实的迁移备份不带它。
    iso.confirmed(&["migration-rollback", "--yes", "--json"]);
    assert!(iso.root.join("data/change-gate/codes.json").is_file());
    let preview = iso.json(&["migration-preview", "--json"]);
    let backup = preview["backup"]["path"].as_str().unwrap();
    let kept: Vec<String> = walkdir::WalkDir::new(backup)
        .into_iter()
        .map(|entry| entry.unwrap().path().to_string_lossy().to_string())
        .collect();
    assert!(
        kept.iter().any(|path| path.ends_with("state.json")),
        "{kept:?}"
    );
    assert!(!kept.iter().any(|path| path.contains("change-gate")));
}

/// 工具清单里有确认码参数还不够：真实调用时首次零写入，确认后只动指定目标。
#[test]
fn mcp_writes_touch_only_the_confirmed_target() {
    let iso = Iso::new();
    iso.confirmed(&["library-category-add", "写作", "--json"]);
    iso.confirmed(&[
        "library-category-set",
        "pdf-tools",
        "--category",
        "写作",
        "--json",
    ]);
    iso.add_skill("loose", &PLAIN.replace("pdf-tools", "loose"), &[]);
    for target in ["cursor", "trae"] {
        iso.confirmed(&["harness-category-link", target, "写作", "--json"]);
        iso.confirmed(&["library-distribute", "loose", "--target", target, "--json"]);
    }
    let mut mcp = McpSession::start(&iso);

    let mut link = json!({"targets": ["cursor"]});
    let before = iso.snapshot();
    let preview = mcp.ok("distribute_library_links", link.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_eq!(iso.snapshot(), before, "按分类分发未确认前不得写入");
    link["confirm_code"] = json!(code(&preview));
    mcp.ok("distribute_library_links", link.clone());
    assert!(iso.installed("cursor", "pdf-tools"));
    assert!(!iso.installed("trae", "pdf-tools"), "没选的目标不动");
    let after = iso.snapshot();
    let reason = mcp.refused("distribute_library_links", link);
    assert!(reason.contains("已使用"), "{reason}");
    assert_eq!(iso.snapshot(), after);

    // 删除：确认前不删；确认码换了目标或内容变化后都作废；最后只删指定的一处。
    let request = |harness: &str, code: Option<&str>| {
        let mut value = json!({"skill_id": "loose", "agent_ids": [iso.agent(harness)]});
        if let Some(code) = code {
            value["confirm_code"] = json!(code);
        }
        value
    };
    let first = code(&mcp.ok("uninstall_skill", request("cursor", None)));
    assert_eq!(iso.snapshot(), after, "删除未确认前不得改动");
    let reason = mcp.refused("uninstall_skill", request("trae", Some(&first)));
    assert!(reason.contains("参数"), "{reason}");
    assert_eq!(iso.snapshot(), after);
    let notes = iso.root.join("home/.cursor/skills/loose/notes.md");
    fs::write(&notes, "预览之后加的内容").unwrap();
    let changed = iso.snapshot();
    let reason = mcp.refused("uninstall_skill", request("cursor", Some(&first)));
    assert!(reason.contains("本机已修改"), "{reason}");
    assert_eq!(iso.snapshot(), changed, "没预览过的内容不得被删");
    fs::remove_file(&notes).unwrap();

    let again = code(&mcp.ok("uninstall_skill", request("cursor", None)));
    mcp.ok("uninstall_skill", request("cursor", Some(&again)));
    assert!(!iso.installed("cursor", "loose"));
    assert!(iso.installed("trae", "loose"), "没指定的那份要保留");
    assert!(iso.installed("cursor", "pdf-tools"), "别的 Skill 不受影响");
    let done = iso.snapshot();
    let reason = mcp.refused("uninstall_skill", request("cursor", Some(&again)));
    assert!(
        reason.contains("没有"),
        "已经卸载，没有可卸载的安装：{reason}"
    );
    assert_eq!(iso.snapshot(), done);
}

/// 旧入口（CLI install/uninstall，MCP install_skill/uninstall_skill）：入口名、参数写法与返回方式不同，规则相同。
fn legacy(
    iso: &Iso,
    mcp: &mut Option<McpSession>,
    install: bool,
    what: &str,
    targets: Option<&[&str]>,
) -> Result<Value, String> {
    let ids: Option<Vec<String>> = targets.map(|list| {
        list.iter()
            .map(|kind| {
                if kind.contains(':') {
                    kind.to_string()
                } else {
                    iso.agent(kind)
                }
            })
            .collect()
    });
    if let Some(mcp) = mcp {
        let (tool, name, list) = if install {
            ("install_skill", "source", "target_agent_ids")
        } else {
            ("uninstall_skill", "skill_id", "agent_ids")
        };
        // MCP 省略目标是「先问」，入库要显式传空数组。
        let request = json!({(name): what, (list): ids.unwrap_or_default()});
        let first = mcp.call(tool, request.clone());
        if first["result"]["isError"] != false {
            return Err(first.to_string());
        }
        let text = first["result"]["content"][0]["text"].as_str().unwrap();
        return Ok(serde_json::from_str(text).unwrap_or_else(|_| json!(text)));
    }
    let mut args = vec![if install { "install" } else { "uninstall" }, what];
    if install {
        args.push("-y");
    }
    if let Some(ids) = &ids {
        args.push("--target");
        args.extend(ids.iter().map(String::as_str));
    }
    args.push("--json");
    let output = iso.run(&args);
    if !output.status.success() {
        return Err(stderr(&output));
    }
    Ok(serde_json::from_slice(&output.stdout).unwrap())
}

/// 回传确认码执行旧入口。
fn legacy_confirmed(
    iso: &Iso,
    mcp: &mut Option<McpSession>,
    install: bool,
    what: &str,
    targets: Option<&[&str]>,
) -> Value {
    let before = iso.snapshot();
    let first = legacy(iso, mcp, install, what, targets).unwrap();
    assert_eq!(iso.snapshot(), before, "未确认前不得改动");
    let code = code(&first);
    let ids: Vec<String> = targets
        .unwrap_or_default()
        .iter()
        .map(|kind| iso.agent(kind))
        .collect();
    if let Some(mcp) = mcp {
        return if install {
            mcp.ok(
                "install_skill",
                json!({"source": what, "target_agent_ids": ids, "confirm_code": code}),
            )
        } else {
            mcp.ok(
                "uninstall_skill",
                json!({"skill_id": what, "agent_ids": ids, "confirm_code": code}),
            )
        };
    }
    let mut args = vec![if install { "install" } else { "uninstall" }, what];
    if install {
        args.push("-y");
    }
    if targets.is_some() {
        args.push("--target");
        args.extend(ids.iter().map(String::as_str));
    }
    args.extend(["--json", "--confirm-code", &code]);
    iso.json(&args)
}

#[test]
fn old_install_and_uninstall_names_go_through_the_library() {
    for by_mcp in [false, true] {
        let iso = Iso::empty();
        let mut mcp = by_mcp.then(|| McpSession::start(&iso));
        let source = iso.source("notes", &PLAIN.replace("pdf-tools", "notes"), &[]);
        let source = source.to_str().unwrap();

        // 还没入库就要求装到 Harness：说明先入库，什么都不写。
        let before = iso.snapshot();
        let reason = legacy(&iso, &mut mcp, true, source, Some(&["cursor"])).unwrap_err();
        assert!(reason.contains("还没有入库"), "{reason}");
        assert_eq!(iso.snapshot(), before);

        let added = legacy_confirmed(&iso, &mut mcp, true, source, by_mcp.then_some(&[]));
        assert_eq!(added["imported"][0]["skill"], "notes", "{added}");
        let revision = added["imported"][0]["revision"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(iso.library_skill("notes").is_some());
        assert!(!iso.root.join("hub/notes").exists(), "不再写旧中枢");
        assert!(!iso.installed("cursor", "notes") && !iso.installed("trae", "notes"));

        // 入库后仍要通过验证才能分发，与新版入口一致。
        let before = iso.snapshot();
        let reason = legacy(&iso, &mut mcp, true, source, Some(&["cursor"])).unwrap_err();
        assert!(reason.contains("验证"), "{reason}");
        assert_eq!(iso.snapshot(), before);
        for target in ["cursor", "trae"] {
            iso.confirmed(&[
                "library-verify",
                &revision,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ]);
        }
        let done = legacy_confirmed(&iso, &mut mcp, true, source, Some(&["cursor", "trae"]));
        assert_eq!(done["summary"]["succeeded"], 2, "{done}");
        assert!(iso.installed("cursor", "notes") && iso.installed("trae", "notes"));
        let records = iso.json(&["library-installs", "--json"])["installs"].clone();
        assert_eq!(
            records.as_array().unwrap().len(),
            2,
            "要有安装记录：{records}"
        );

        let done = legacy_confirmed(&iso, &mut mcp, false, "notes", Some(&["cursor"]));
        assert_eq!(done["summary"]["succeeded"], 1, "{done}");
        assert!(!iso.installed("cursor", "notes"));
        assert!(iso.installed("trae", "notes"), "没指定的那份要保留");
        let records = iso.json(&["library-installs", "--json"])["installs"].clone();
        assert_eq!(records.as_array().unwrap().len(), 1, "{records}");
        assert!(iso.library_skill("notes").is_some(), "卸载不动资源库");
    }
}

/// 对应不上新版操作时一律拒绝：说明原因和新版怎么做，不写任何内容、不登记申请。
#[test]
fn old_install_and_uninstall_names_refuse_whatever_is_ambiguous() {
    for by_mcp in [false, true] {
        let iso = Iso::new();
        let mut mcp = by_mcp.then(|| McpSession::start(&iso));
        let same = iso.source("same", PLAIN, &[]);
        let differs = iso.source("differs", &format!("{PLAIN}另一份内容\n"), &[]);
        let many = iso.root.join("src/many");
        for name in ["one", "two"] {
            write_files(&many.join(name), &PLAIN.replace("pdf-tools", name), &[]);
        }
        iso.confirmed(&[
            "library-import",
            many.to_str().unwrap(),
            "--select",
            "one",
            "--select",
            "two",
            "--json",
        ]);
        // pdf-tools 的推荐版本换成新的，旧来源就不再是会装上去的内容。
        let newer = iso.add_skill("pdf-tools", &PLAIN.replace("1.2.0", "1.3.0"), &[]);
        iso.confirmed(&[
            "library-recommend",
            "pdf-tools",
            "--version",
            "1.3.0",
            "--json",
        ]);
        assert!(newer.starts_with("sha256:"));
        write_files(
            &iso.root.join("home/.cursor/skills/loose"),
            &PLAIN.replace("pdf-tools", "loose"),
            &[],
        );
        write_files(
            &iso.root.join("hub/hubbed"),
            &PLAIN.replace("pdf-tools", "hubbed"),
            &[],
        );
        let hub = format!("universal:{}", iso.root.join("hub").display());
        let in_hub = [hub.as_str()];
        // 首次列出 Harness 会把中枢登记进 state.json，不算进后面的比较。
        iso.json(&["list-agents", "--json"]);
        let before = iso.snapshot();
        let cases: Vec<(bool, &str, &[&str], &[&str])> = vec![
            (
                true,
                differs.to_str().unwrap(),
                &[],
                &["library-compare", "--decide"],
            ),
            (
                true,
                differs.to_str().unwrap(),
                &["cursor"],
                &["library-compare", "--decide"],
            ),
            (
                true,
                same.to_str().unwrap(),
                &["cursor"],
                &["1.3.0", "library-recommend"],
            ),
            (
                true,
                many.to_str().unwrap(),
                &["cursor"],
                &["one", "two", "library-distribute"],
            ),
            (
                true,
                same.to_str().unwrap(),
                &["cursor:nowhere"],
                &["list-agents"],
            ),
            (true, same.to_str().unwrap(), &in_hub, &["中枢"]),
            (false, "loose", &["cursor"], &["harness-takeover"]),
            (false, "pdf-tools", &["cursor"], &["没有"]),
            (false, "hubbed", &in_hub, &["中枢"]),
            (false, "pdf-tools", &["cursor:nowhere"], &["list-agents"]),
        ];
        for (install, what, targets, expected) in cases {
            let targets = (by_mcp || !targets.is_empty()).then_some(targets);
            let reason = legacy(&iso, &mut mcp, install, what, targets).unwrap_err();
            for word in expected {
                assert!(
                    reason.contains(word),
                    "{install} {what} {targets:?} 缺「{word}」：{reason}"
                );
            }
            assert_eq!(iso.snapshot(), before, "{install} {what} {targets:?}");
        }
        assert_eq!(
            iso.json(&["change-requests", "--json"])["requests"],
            json!([])
        );
    }
}

/// 不指明位置时，只有全部副本都由本程序安装才算没有歧义；旧中枢原件不会被删除。
#[test]
fn cli_uninstall_without_targets_needs_every_copy_to_be_ours() {
    let iso = Iso::new();
    for target in ["cursor", "trae"] {
        iso.confirmed(&[
            "library-distribute",
            "pdf-tools",
            "--target",
            target,
            "--json",
        ]);
    }
    let foreign = iso.root.join("home/.codex/skills/pdf-tools");
    write_files(&foreign, PLAIN, &[]);
    iso.json(&["list-agents", "--json"]);
    let before = iso.snapshot();
    let reason = iso.refused(&["uninstall", "pdf-tools"]);
    assert!(
        reason.contains("Codex") && reason.contains("--target"),
        "{reason}"
    );
    assert_eq!(iso.snapshot(), before);
    fs::remove_dir_all(&foreign).unwrap();

    let original = iso.root.join("hub/pdf-tools");
    write_files(&original, PLAIN, &[]);
    let before = iso.snapshot();
    let reason = iso.refused(&["uninstall", "pdf-tools", "--all"]);
    assert!(
        reason.contains("中枢") && reason.contains("library-delete"),
        "{reason}"
    );
    for bad in [
        vec!["uninstall", "pdf-tools", "--force"],
        vec!["install", "src", "--force"],
        vec!["install", "src", "--no-hub"],
    ] {
        iso.refused(&bad);
    }
    assert_eq!(iso.snapshot(), before);

    let done = iso.confirmed(&["uninstall", "pdf-tools", "--json"]);
    assert_eq!(done["summary"]["succeeded"], 2, "{done}");
    assert!(!iso.installed("cursor", "pdf-tools") && !iso.installed("trae", "pdf-tools"));
    assert!(original.join("SKILL.md").is_file(), "旧中枢原件保留");
    let gone = stdout(&iso.run(&["uninstall", "never-there"]));
    assert!(gone.contains("未找到技能 'never-there'"), "{gone}");
}

/// 含脚本的来源不能靠确认码入库：和新版入口一样，只能由本人在桌面批准。
#[test]
fn old_install_name_still_needs_the_desktop_for_executables() {
    let iso = Iso::empty();
    let source = iso.source("runner", &PLAIN.replace("pdf-tools", "runner"), SCRIPT);
    let mut mcp = McpSession::start(&iso);
    let before = iso.snapshot();
    let pending = mcp.ok(
        "install_skill",
        json!({"source": source, "target_agent_ids": []}),
    );
    assert_eq!(pending["status"], "pendingApproval", "{pending}");
    assert_eq!(iso.snapshot(), before);
    let done = iso.desktop("approve", pending["approval"]["id"].as_str().unwrap());
    assert_eq!(done["status"], "approved", "{done}");
    assert!(iso.library_skill("runner").is_some());
    assert!(!iso.root.join("hub/runner").exists());
}

/// 高风险变更：申请编号、别的操作的有效确认码、--yes 和各种命令名都不能代替本人批准。
#[test]
fn no_cli_or_mcp_call_can_stand_in_for_the_desktop() {
    let iso = Iso::new();
    iso.add_skill("runner", &PLAIN.replace("pdf-tools", "runner"), SCRIPT);
    let mut mcp = McpSession::start(&iso);
    let pending = mcp.ok(
        "distribute_library_skill",
        json!({"name": "runner", "targets": ["cursor"]}),
    );
    let id = pending["approval"]["id"].as_str().unwrap().to_string();
    let from_mcp = code(&mcp.ok(
        "distribute_library_skill",
        json!({"name": "pdf-tools", "targets": ["cursor"]}),
    ));
    let from_cli = code(&iso.json(&[
        "library-install",
        "pdf-tools",
        "--target",
        "cursor",
        "--json",
    ]));
    let before = iso.snapshot();

    for code in [&id, &from_mcp, &from_cli, "AAAA-BBBB-CCCC"] {
        mcp.refused(
            "distribute_library_skill",
            json!({"name": "runner", "targets": ["cursor"], "confirm_code": code}),
        );
        for command in ["library-install", "library-distribute"] {
            iso.refused(&[
                command,
                "runner",
                "--target",
                "cursor",
                "--confirm-code",
                code,
            ]);
        }
        assert_eq!(iso.snapshot(), before, "带 {code} 也不得执行");
    }
    for action in ["approve", "confirm", "decide", "reject"] {
        for name in [
            format!("{action}-change-request"),
            format!("change-request-{action}"),
        ] {
            iso.refused(&[&name, &id]);
        }
        for name in [
            format!("{action}_change_request"),
            format!("{action}_change"),
        ] {
            mcp.refused(&name, json!({"id": id}));
        }
    }
    iso.refused(&["change-request", &id, "--yes"]);
    iso.refused(&["change-request", &id, "--confirm-code", &from_cli]);
    mcp.ok(
        "get_change_request",
        json!({"id": id, "confirm_code": from_mcp, "approve": true}),
    );
    assert_eq!(iso.snapshot(), before);
    assert_eq!(
        iso.json(&["change-request", &id, "--json"])["status"],
        "pending"
    );
    // 只有本人在桌面批准后才执行。
    assert_eq!(iso.desktop("approve", &id)["status"], "approved");
    assert!(iso.installed("cursor", "runner"));
}

#[test]
fn unreadable_gate_records_stop_all_writes() {
    let iso = Iso::new();
    let args = ["library-category-add", "写作", "--json"];
    let code = code(&iso.json(&args));
    fs::write(iso.root.join("data/change-gate/codes.json"), "{坏的").unwrap();
    let before = iso.snapshot();
    let reason = iso.refused(&with_code(&args, &code));
    assert!(reason.contains("已停止写入"), "{reason}");
    let reason = iso.refused(&args);
    assert!(reason.contains("已停止写入"), "{reason}");
    assert_eq!(iso.snapshot(), before);
}

#[test]
fn agent_edits_stay_in_drafts_until_confirmed() {
    let iso = Iso::new();
    let mut mcp = McpSession::start(&iso);
    let skill = mcp.ok("get_library_skill", json!({"name": "pdf-tools"}));
    let revision = find_revision(&skill);
    let draft = mcp.ok("create_draft", json!({"revision": revision}));
    let id = draft["id"].as_str().unwrap().to_string();

    let outside = iso.snapshot_without_drafts();
    mcp.ok(
        "write_draft_file",
        json!({"id": id, "path": "SKILL.md", "content": PLAIN.replace("1.2.0", "2.0.0")}),
    );
    mcp.ok(
        "write_draft_file",
        json!({"id": id, "path": "docs/说明.md", "content": "说明"}),
    );
    mcp.ok(
        "delete_draft_file",
        json!({"id": id, "path": "docs/说明.md"}),
    );
    let text = mcp.ok("read_draft_file", json!({"id": id, "path": "SKILL.md"}));
    assert!(text["content"].as_str().unwrap().contains("2.0.0"));
    for path in [
        "../evil.md",
        "/evil.md",
        "C:/evil.md",
        "a/../../evil.md",
        ".git/config",
    ] {
        mcp.refused(
            "write_draft_file",
            json!({"id": id, "path": path, "content": "x"}),
        );
    }
    // Windows 会接受写入 NUL 却丢掉内容，不能回报成功。
    if cfg!(windows) {
        let nul = json!({"id": id, "path": "docs/NUL", "content": "x"});
        mcp.refused("write_draft_file", nul);
    }
    assert_eq!(iso.snapshot_without_drafts(), outside, "只写入草稿");

    let request = json!({"id": id, "variant": "cursor-only", "targets": ["cursor"]});
    let steps = mcp.ok("verify_draft", json!({"id": id, "target": "cursor"}));
    assert_eq!(steps["status"], "pending", "人工验收目标只返回步骤");
    let blocked = mcp.refused("promote_draft", request.clone());
    assert!(!blocked.is_empty());
    // 本人验收后才能入库。
    iso.json(&[
        "draft-verify",
        &id,
        "--target",
        "cursor",
        "--manual",
        "passed",
        "--json",
    ]);
    let preview = mcp.ok("promote_draft", request.clone());
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_eq!(iso.snapshot_without_drafts(), outside);
    let mut confirm = request;
    confirm["confirm_code"] = json!(code(&preview));
    let done = mcp.ok("promote_draft", confirm);
    assert_eq!(done["newVariant"], true);
}

#[test]
fn same_name_import_waits_for_a_choice() {
    let iso = Iso::new();
    let source = iso.source("pdf-tools", &PLAIN.replace("正文", "另一份正文"), &[]);
    let mut mcp = McpSession::start(&iso);
    let request = json!({"source": source, "select": ["."]});
    let before = iso.snapshot();
    let pending = mcp.ok("import_library_skills", request.clone());
    assert_eq!(
        pending["pending"][0]["existingSkill"], "pdf-tools",
        "{pending}"
    );
    assert_eq!(pending["imported"], json!([]));
    assert_eq!(iso.snapshot(), before);

    let mut decided = request;
    decided["decisions"] = json!([{"path": ".", "choice": "history"}]);
    let preview = mcp.ok("import_library_skills", decided.clone());
    decided["confirm_code"] = json!(code(&preview));
    let done = mcp.ok("import_library_skills", decided);
    assert_eq!(done["imported"][0]["skill"], "pdf-tools", "{done}");
}

#[test]
fn batch_update_skips_pinned_installs() {
    let iso = Iso::new();
    for target in ["cursor", "trae"] {
        iso.confirmed(&["library-install", "pdf-tools", "--target", target, "--json"]);
    }
    iso.confirmed(&["library-pin", "pdf-tools", "--target", "trae", "--json"]);
    iso.add_skill("pdf-tools", &PLAIN.replace("1.2.0", "1.3.0"), &[]);
    iso.confirmed(&[
        "library-recommend",
        "pdf-tools",
        "--version",
        "1.3.0",
        "--json",
    ]);
    let mut mcp = McpSession::start(&iso);
    let before = iso.snapshot();
    let preview = mcp.ok("update_library_installs", json!({}));
    assert_eq!(preview["status"], "needsConfirmation", "{preview}");
    assert_eq!(iso.snapshot(), before);
    let done = mcp.ok(
        "update_library_installs",
        json!({"confirm_code": code(&preview)}),
    );
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    let version = |harness: &str| {
        fs::read_to_string(
            iso.root
                .join(format!("home/.{harness}/skills/pdf-tools/SKILL.md")),
        )
        .unwrap()
    };
    assert!(version("cursor").contains("1.3.0"));
    assert!(version("trae").contains("1.2.0"), "固定的安装不动");
}

#[test]
fn unrelated_changes_do_not_invalidate_a_code() {
    let iso = Iso::empty();
    let source = iso.source("pdf-tools", PLAIN, &[]);
    iso.confirmed(&["library-add", source.to_str().unwrap(), "--json"]);
    iso.confirmed(&[
        "library-sync-config",
        "--endpoint",
        "http://127.0.0.1:9",
        "--bucket",
        "demo",
        "--json",
    ]);
    let interval = ["library-sync-config", "--interval", "30", "--json"];
    let revision = find_revision(&iso.json(&["library-show", "pdf-tools", "--json"]));
    let verify = |target: &'static str| {
        [
            "library-verify",
            revision.as_str(),
            "--target",
            target,
            "--manual",
            "failed",
            "--json",
        ]
    };
    let (cursor, trae) = (verify("cursor"), verify("trae"));
    let codes = [
        code(&iso.json(&interval)),
        code(&iso.json(&cursor)),
        code(&iso.json(&trae)),
    ];

    // 后台同步写了自己的进度，另一条变更也先执行了：与这几条预览无关。
    let state = iso.root.join("data/library-sync.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    value["lastRunAt"] = json!("2026-12-21T00:00:00Z");
    value["lastError"] = json!("合成的同步失败");
    fs::write(&state, value.to_string()).unwrap();
    assert_eq!(
        iso.json(&with_code(&interval, &codes[0]))["intervalMinutes"],
        30
    );
    for (args, code) in [(&cursor, &codes[1]), (&trae, &codes[2])] {
        assert_eq!(iso.json(&with_code(args, code))["status"], "failed");
    }

    // 同一个设置被改过：确认码失效。
    let first = code(&iso.json(&["library-sync-config", "--interval", "45", "--json"]));
    iso.confirmed(&["library-sync-config", "--interval", "60", "--json"]);
    let reason = iso.refused(&with_code(
        &["library-sync-config", "--interval", "45", "--json"],
        &first,
    ));
    assert!(reason.contains("失效"), "{reason}");
}

/// 同步进行中确认的设置与决定，不能被同步结束时写回的旧状态冲掉。
#[test]
fn confirmed_sync_settings_survive_a_running_sync() {
    let iso = Iso::new();
    let s3 = local_s3::LocalS3::start(
        &iso.root.join("../s3"),
        &["demo"],
        &[("AK", "synthetic-secret")],
        local_s3::Policy::default(),
    );
    let configure = |extra: &[&str]| {
        let mut command = iso.command();
        command
            .args([
                "library-sync-config",
                "--endpoint",
                &s3.endpoint,
                "--bucket",
                "demo",
            ])
            .args([
                "--access-key-id-env",
                "P28_AK",
                "--secret-access-key-env",
                "P28_SK",
            ])
            .args(["--json"])
            .args(extra)
            .env("P28_AK", "AK")
            .env("P28_SK", "synthetic-secret");
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    configure(&["--confirm-code", &code(&configure(&[]))]);
    let revision = find_revision(&iso.json(&["library-show", "pdf-tools", "--json"]));

    let interval = ["library-sync-config", "--interval", "45", "--json"];
    let exclude = ["library-sync-decide", &revision, "--exclude", "--json"];
    let codes = [code(&iso.json(&interval)), code(&iso.json(&exclude))];
    s3.set_delay_ms(150);
    let sync = iso
        .command()
        .args(["library-sync", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    while s3.requests().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    iso.json(&with_code(&interval, &codes[0]));
    iso.json(&with_code(&exclude, &codes[1]));
    let sync = sync.wait_with_output().unwrap();
    assert!(sync.status.success(), "{}", stderr(&sync));

    let state: Value =
        serde_json::from_slice(&fs::read(iso.root.join("data/library-sync.json")).unwrap())
            .unwrap();
    assert_eq!(state["intervalMinutes"], 45, "确认过的设置不能丢");
    assert_eq!(state["decisions"][&revision]["decision"], "exclude");
}

#[test]
fn agents_can_only_propose_categories() {
    let iso = Iso::new();
    iso.add_skill("notes", &PLAIN.replace("pdf-tools", "notes"), &[]);
    iso.confirmed(&["library-category-add", "写作", "--json"]);
    iso.confirmed(&[
        "library-category-set",
        "notes",
        "--category",
        "写作",
        "--json",
    ]);
    let mut mcp = McpSession::start(&iso);
    let locked = mcp.refused(
        "propose_skill_categories",
        json!({"skill": "notes", "categories": ["新的"], "reason": "试试"}),
    );
    assert!(locked.contains("锁定"), "{locked}");
    mcp.ok(
        "propose_skill_categories",
        json!({"skill": "pdf-tools", "categories": ["写作", "办公"], "reason": "处理文档"}),
    );
    let categories = iso.json(&["library-categories", "--json"]);
    assert!(!categories.to_string().contains("办公"), "不直接建分类");
    let reviews = iso.json(&["library-ai-review", "--json"]);
    assert_eq!(reviews["items"][0]["skill"], "pdf-tools");
    let done = iso.confirmed(&["library-ai-approve", "pdf-tools", "--json"]);
    assert_eq!(done["categories"].as_array().unwrap().len(), 2, "{done}");
}

fn find_revision(skill: &Value) -> String {
    let text = skill.to_string();
    let start = text.find("sha256:").expect("修订");
    text[start..start + 71].to_string()
}

/// 旧版 MCP 写入已停用（负责人决定）：任何参数都拒绝并指向资源库分发，什么都不登记、不改动。
#[test]
fn retired_mcp_writers_only_point_to_library_distribution() {
    let iso = Iso::new();
    let codex = iso.root.join("home/.codex/config.toml");
    let original = "# 本人注释\nmodel = \"synthetic\"\n\n[mcp_servers.demo]\ncommand = \"node\"\nargs = [\"old.js\"]\n";
    fs::write(&codex, original).unwrap();
    let mut mcp = McpSession::start(&iso);
    let tools = mcp.request("tools/list", json!({}));
    let listed: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(listed.contains(&"distribute_library_mcp"), "{listed:?}");
    let before = iso.snapshot();
    let install = json!({"name": "demo", "command": "node", "args": ["new.js"]});
    for tool in ["install_mcp_server", "remove_mcp_server"] {
        assert!(!listed.contains(&tool), "停用的 {tool} 不再列出");
        let mut variants = vec![install.clone(), json!({})];
        for agents in [json!([iso.agent("codex")]), json!([]), json!("codex")] {
            let mut arguments = install.clone();
            arguments["agent_ids"] = agents;
            variants.push(arguments.clone());
            arguments["confirm_code"] = json!("AAAA-BBBB-CCCC");
            variants.push(arguments);
        }
        for arguments in variants {
            let reason = mcp.refused(tool, arguments.clone());
            assert!(
                reason.contains("distribute_library_mcp")
                    && reason.contains("library-mcp-distribute")
                    && reason.contains("未做任何改动"),
                "{tool} {arguments}：{reason}"
            );
        }
    }
    assert_eq!(iso.snapshot(), before, "拒绝时不得改动任何文件");
    assert_eq!(fs::read_to_string(&codex).unwrap(), original);
    let requests = iso.json(&["change-requests", "--json"]);
    assert_eq!(requests["requests"], json!([]), "不得登记申请");
}

/// 升级前由旧版本登记、还没处理的申请：批准时同样拒绝，配置不变，申请作废后不能再批准。
#[test]
fn requests_left_by_the_retired_writers_can_no_longer_run() {
    use chacha20poly1305::{aead::Aead, ChaCha20Poly1305, KeyInit};
    let iso = Iso::new();
    let codex = iso.root.join("home/.codex/config.toml");
    let original = "[mcp_servers.demo]\ncommand = \"node\"\nargs = [\"old.js\"]\n";
    fs::write(&codex, original).unwrap();
    let requests = iso.root.join("data/change-gate/requests");
    fs::create_dir_all(&requests).unwrap();
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() };
    let key = [7u8; 32];
    let store = iso.root.join("secrets/secrets.json");
    let mut secrets: Value = fs::read_to_string(&store)
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap_or_else(|_| json!({}));
    let source = iso.source("notes", &PLAIN.replace("pdf-tools", "notes"), &[]);
    write_files(
        &iso.root.join("home/.codex/skills/loose"),
        &PLAIN.replace("pdf-tools", "loose"),
        &[],
    );
    let old = [
        (
            "aaaaaaaaaaa3",
            "install-skill",
            json!({"options": {"url": source, "targetAgentIds": [iso.agent("codex")], "conflictPolicy": "backupOverwrite", "toHub": true, "selectedSkills": []}}),
        ),
        (
            "aaaaaaaaaaa4",
            "uninstall-skill",
            json!({"skill": "loose", "targets": [iso.agent("codex")]}),
        ),
        (
            "aaaaaaaaaaa1",
            "install-mcp-server",
            json!({"options": {
                "config": {"name": "demo", "transport": "stdio", "command": "node", "args": ["new.js"], "env": {}, "headers": {}, "disabled": false},
                "targetAgentIds": [iso.agent("codex")], "conflictPolicy": "backupOverwrite",
            }}),
        ),
        (
            "aaaaaaaaaaa2",
            "remove-mcp-server",
            json!({"name": "demo", "targets": [iso.agent("codex")]}),
        ),
    ];
    for (id, operation, params) in &old {
        let sealed = ChaCha20Poly1305::new_from_slice(&key)
            .unwrap()
            .encrypt(&Default::default(), params.to_string().as_bytes())
            .unwrap();
        secrets[format!("change-gate:{id}")] = json!(hex(&key));
        let request = json!({
            "id": id, "operation": operation, "title": "旧版申请", "reasons": ["启动命令会变化"],
            "entry": "mcp:old", "createdAt": chrono::Utc::now(), "status": "pending",
            "preview": {"server": "demo"}, "sealedRequest": hex(&sealed), "binding": "00",
        });
        fs::write(requests.join(format!("{id}.json")), request.to_string()).unwrap();
    }
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    fs::write(&store, secrets.to_string()).unwrap();
    let before = iso.snapshot();
    for (id, operation, _) in &old {
        let result = iso.desktop("approve", id);
        let reason = result["error"].as_str().unwrap_or_default();
        let instead = if operation.ends_with("-skill") {
            "library-distribute"
        } else {
            "library-mcp-distribute"
        };
        assert!(reason.contains(instead), "{result}");
        let closed = iso.json(&["change-request", id, "--json"]);
        assert_eq!(closed["status"], "invalid", "{closed}");
        let again = iso.desktop("approve", id);
        assert!(
            again["error"].as_str().unwrap().contains("已经处理过"),
            "{again}"
        );
    }
    assert_eq!(iso.snapshot(), before);
    assert_eq!(fs::read_to_string(&codex).unwrap(), original);
    let secrets = fs::read_to_string(&store).unwrap_or_default();
    assert!(!secrets.contains("change-gate:"), "作废后密钥也要清掉");
}

/// 原先由旧移除工具保证的行为，在新入口上同样成立：不指明就不删、默认不勾选、只删指定的一处。
#[test]
fn mcp_removals_touch_only_the_named_harness() {
    let iso = Iso::new();
    let config = json!({"mcpServers": {"demo": {"command": "npx", "args": ["-y", "demo-server"]}}});
    iso.settled(&["add-library-mcp", "--config", &config.to_string(), "--json"]);
    let mut mcp = McpSession::start(&iso);
    let approve = |mcp: &mut McpSession, arguments: Value| {
        let before = iso.snapshot();
        let pending = mcp.ok("distribute_library_mcp", arguments.clone());
        assert_eq!(pending["status"], "pendingApproval", "{pending}");
        let id = pending["approval"]["id"].as_str().unwrap();
        let mut forged = arguments;
        forged["confirm_code"] = json!(id);
        mcp.refused("distribute_library_mcp", forged);
        assert_eq!(iso.snapshot(), before, "批准前不得改动");
        iso.desktop("approve", id)
    };
    approve(&mut mcp, json!({"targets": ["demo=codex", "demo=trae"]}));
    let codex = iso.root.join("home/.codex/config.toml");
    let trae = trae_config(&iso);
    let has = |path: &Path| fs::read_to_string(path).unwrap().contains("demo-server");
    assert!(has(&codex) && has(&trae));

    let before = iso.snapshot();
    let nothing = mcp.call("distribute_library_mcp", json!({}));
    assert!(
        !nothing.to_string().contains("pendingApproval"),
        "{nothing}"
    );
    let listed = mcp.ok(
        "distribute_library_mcp",
        json!({"removes": ["demo=codex", "demo=trae"]}),
    );
    assert_eq!(listed["status"], "previewOnly", "{listed}");
    for item in listed["items"].as_array().unwrap() {
        assert_eq!(item["defaultSelected"], false, "{item}");
    }
    let absent = mcp.ok(
        "distribute_library_mcp",
        json!({"removes": ["absent=codex"], "select": []}),
    );
    assert_eq!(absent["items"][0]["status"], "blocked", "{absent}");
    assert_eq!(iso.snapshot(), before);

    let done = approve(
        &mut mcp,
        json!({"removes": ["demo=codex", "demo=trae"], "select": ["demo@codex"]}),
    );
    assert_eq!(done["status"], "approved", "{done}");
    assert!(!has(&codex), "指定的一处要移除");
    assert!(has(&trae), "没指定的一处要保留");
}

fn trae_config(iso: &Iso) -> PathBuf {
    walkdir::WalkDir::new(iso.root.join("home"))
        .into_iter()
        .filter_map(Result::ok)
        .map(|entry| entry.into_path())
        .find(|path| {
            path.ends_with("mcp.json") && path.to_string_lossy().to_lowercase().contains("trae")
        })
        .expect("Trae 的 MCP 配置应已写入")
}
