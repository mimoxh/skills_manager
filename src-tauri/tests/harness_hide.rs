//! 工单 #148「Harness 删除改为隐藏」验收测试：通过真实程序的 CLI 与 stdio MCP。
//!
//! 每个测试新建带隔离标记的根目录，只在隔离用户目录里合成安装痕迹。
//! 内置工具的痕迹目录真实存在，每次读取列表都会重新识别——隐藏必须经得起这次重扫。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

/// 隔离根目录里已识别到 Codex、Cursor 与 OpenCode，资源库已初始化。
fn sandbox() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    for dir in [
        "home/.codex/skills",
        "home/.cursor/skills",
        "home/.config/opencode/skills",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();
    fs::write(
        root.join("home/.codex/config.toml"),
        "model = \"synthetic\"\n",
    )
    .unwrap();
    ok(&root, &["library-list", "--json"]);
    Sandbox { _temp: temp, root }
}

fn cli(root: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .entry_output()
        .expect("启动 CLI 失败");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    if output.status.success() {
        (true, text(&output.stdout))
    } else {
        (false, text(&output.stdout) + &text(&output.stderr))
    }
}

fn ok(root: &Path, args: &[&str]) -> String {
    let (success, text) = cli(root, args);
    assert!(success, "{args:?} 应成功：{text}");
    text
}

fn refused(root: &Path, args: &[&str]) -> String {
    let (success, text) = cli(root, args);
    assert!(!success, "{args:?} 应被拒绝：{text}");
    text
}

fn json_of(root: &Path, args: &[&str]) -> Value {
    let text = ok(root, &[args, &["--json"]].concat());
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("{args:?} 不是 JSON：{e}\n{text}"))
}

fn write(root: &Path, args: &[&str]) -> String {
    confirm::write(|| ok(root, args))
}

fn write_json(root: &Path, args: &[&str]) -> Value {
    confirm::write(|| json_of(root, args))
}

fn list(value: &Value) -> &Vec<Value> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("应为数组：{value}"))
}

fn has(items: &Value, key: &str, wanted: &str) -> bool {
    list(items).iter().any(|item| item[key] == wanted)
}

fn agent_id(root: &Path, key: &str, wanted: &str) -> String {
    let agents = json_of(root, &["list-agents"]);
    list(&agents)
        .iter()
        .find(|agent| agent[key] == wanted)
        .unwrap_or_else(|| panic!("list-agents 缺少 {wanted}：{agents:#}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn add_custom(root: &Path, name: &str) -> (String, PathBuf) {
    let dir = root.join("home/tools").join(name).join("skills");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.to_string_lossy().to_string();
    write(
        root,
        &["add-agent", "custom", "--name", name, "--path", &path],
    );
    (agent_id(root, "name", name), dir)
}

fn write_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} 描述\nversion: \"1.0.0\"\n---\n\n正文。\n"),
    )
    .unwrap();
}

/// 入库一个 Skill，对各目标记录人工通过或结构验证，再安装过去。
fn install(root: &Path, name: &str, targets: &[&str]) {
    let source = root.join("src").join(name);
    write_skill(&source, name);
    let added = write_json(root, &["library-add", source.to_str().unwrap()]);
    let revision = added["revision"].as_str().unwrap();
    for target in targets {
        let verify = [
            "library-verify",
            revision,
            "--target",
            target,
            "--manual",
            "passed",
        ];
        write(root, &verify);
        distribute(root, name, "--target", target);
    }
}

fn distribute(root: &Path, name: &str, flag: &str, target: &str) {
    let preview = json_of(root, &["library-distribute", name, flag, target]);
    let id = preview["previewId"].as_str().unwrap();
    let args = [
        "library-distribute",
        name,
        flag,
        target,
        "--preview-id",
        id,
    ];
    let done = write_json(root, &args);
    assert_eq!(done["summary"]["succeeded"], 1, "{done:#}");
}

fn state(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join("data/state.json")).unwrap()).unwrap()
}

/// 除隐藏名单外的全部内容：state.json 按值比较，其余文件按字节，链接按指向。
fn everything_but_the_hidden_list(root: &Path) -> (Value, BTreeMap<String, Vec<u8>>) {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if confirm::is_registry(&path)
                || name == "data/state.json"
                || name.starts_with("data/catalog-index.sqlite")
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let link = fs::read_link(&path).unwrap();
                out.insert(name, link.to_string_lossy().into_owned().into_bytes());
            } else if meta.is_dir() {
                out.insert(name, b"<dir>".to_vec());
                walk(&path, root, out);
            } else {
                out.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    let mut state = state(root);
    state.as_object_mut().unwrap().remove("hiddenAgentIds");
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    (state, files)
}

/// 一个持续的 stdio MCP 会话：确认码只在发起它的会话里有效。
struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Mcp {
    fn start(root: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.send("tools/call", json!({"name": name, "arguments": arguments}));
        let result = &response["result"];
        assert_eq!(result["isError"], false, "{name} 应成功：{response}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// 写工具：第一次只有预览和确认码，带上确认码才执行。
    fn confirmed(&mut self, name: &str, mut arguments: Value) -> Value {
        let preview = self.call(name, arguments.clone());
        let code = preview["confirmation"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{name} 应先给确认码：{preview:#}"));
        arguments["confirm_code"] = json!(code);
        self.call(name, arguments)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_detected_tool_stays_hidden_across_rescans_and_comes_back_on_unhide() {
    let sb = sandbox();
    let root = &sb.root;
    let codex = agent_id(root, "type", "codex");

    let preview = ok(root, &["hide-agent", &codex]);
    assert!(
        preview.contains("--confirm-code"),
        "先预览再确认：{preview}"
    );
    assert!(has(&json_of(root, &["list-agents"]), "id", &codex));

    write(root, &["hide-agent", &codex]);
    assert!(root.join("home/.codex/config.toml").is_file());
    for round in 1..=2 {
        assert!(
            !has(&json_of(root, &["list-agents"]), "id", &codex),
            "第 {round} 次重新识别后仍应隐藏"
        );
        assert!(!has(&json_of(root, &["harness-presets"]), "type", "codex"));
    }

    let all = json_of(root, &["list-agents", "--include-hidden"]);
    for agent in list(&all) {
        assert_eq!(agent["hidden"], json!(agent["id"] == codex), "{agent}");
    }
    let presets = json_of(root, &["harness-presets", "--include-hidden"]);
    let preset = |kind: &str| {
        list(&presets)
            .iter()
            .find(|item| item["type"] == kind)
            .unwrap()
    };
    assert_eq!(list(&presets).len(), 19);
    assert_eq!(preset("codex")["hidden"], true);
    assert_eq!(
        preset("codex")["inMainList"],
        false,
        "隐藏的预设不在主列表里"
    );
    assert_eq!(preset("codex")["agentIds"], json!([codex]));
    assert_eq!(preset("cursor")["hidden"], false);
    let text = ok(root, &["list-agents", "--include-hidden"]);
    assert!(text.contains("已隐藏"), "文本列表也要标出隐藏项：{text}");

    // 再次隐藏不会重复记录。
    write(root, &["hide-agent", &codex]);
    assert_eq!(state(root)["hiddenAgentIds"], json!([codex]));

    write(root, &["unhide-agent", &codex]);
    assert_eq!(state(root)["hiddenAgentIds"], json!([]));
    assert!(has(&json_of(root, &["list-agents"]), "id", &codex));
    assert!(has(&json_of(root, &["harness-presets"]), "type", "codex"));
}

#[test]
fn a_custom_tool_can_be_hidden_edited_by_id_and_unhidden() {
    let sb = sandbox();
    let root = &sb.root;
    let (id, dir) = add_custom(root, "acme");

    write(root, &["hide-harness", &id]);
    assert!(!has(&json_of(root, &["list-agents"]), "id", &id));
    assert!(has(
        &json_of(root, &["list-agents", "--include-hidden"]),
        "id",
        &id
    ));

    // 按 ID 编辑仍然可用，并且不会顺带取消隐藏。
    write(root, &["edit-agent", &id, "--name", "acme-2"]);
    assert!(!has(&json_of(root, &["list-agents"]), "id", &id));
    let checks = json_of(root, &["verify-harness", &id]);
    assert_eq!(checks["harnessName"], "acme-2");

    // 同一目录不能再加一次，提示去取消隐藏。
    let path = dir.to_string_lossy().to_string();
    let again = refused(
        root,
        &["add-agent", "custom", "--name", "again", "--path", &path],
    );
    assert!(
        again.contains("已隐藏") && again.contains("unhide-agent"),
        "{again}"
    );

    write(root, &["unhide-harness", &id]);
    assert!(has(&json_of(root, &["list-agents"]), "name", "acme-2"));
}

#[test]
fn adding_a_hidden_preset_again_points_to_unhide_instead_of_duplicating_it() {
    let sb = sandbox();
    let root = &sb.root;
    let cursor = agent_id(root, "type", "cursor");
    write(root, &["hide-agent", &cursor]);
    let reason = refused(root, &["add-agent", "cursor"]);
    assert!(
        reason.contains("已隐藏") && reason.contains("unhide-agent"),
        "{reason}"
    );
    assert!(list(&state(root)["agents"])
        .iter()
        .all(|agent| agent["type"] != "cursor"));

    // 工具已经卸掉、又没有保存过：列表里找不到它，重新添加就等于要它显示。
    fs::remove_dir_all(root.join("home/.cursor")).unwrap();
    write(root, &["add-agent", "cursor"]);
    assert!(has(&json_of(root, &["list-agents"]), "id", &cursor));
}

#[test]
fn unknown_ids_and_the_hub_cannot_be_hidden() {
    let sb = sandbox();
    let root = &sb.root;
    let codex = agent_id(root, "type", "codex");
    write(root, &["hide-agent", &codex]);
    assert!(refused(root, &["hide-agent", "nobody"]).contains("找不到"));
    assert!(refused(root, &["unhide-agent", "nobody"]).contains("找不到"));
    let hub = agent_id(root, "type", "universal");
    assert!(refused(root, &["hide-agent", &hub]).contains("中枢"));
    assert_eq!(state(root)["hiddenAgentIds"], json!([codex]));
}

#[test]
fn hiding_changes_only_the_hidden_list_and_unhide_restores_everything() {
    let sb = sandbox();
    let root = &sb.root;
    let (id, dir) = add_custom(root, "acme");
    let target = format!("custom:{id}");
    install(root, "alpha", &[&target, "cursor"]);
    write(root, &["harness-category-link", &target, "开发"]);
    write(root, &["harness-category-link", "cursor", "开发"]);
    write(root, &["verify-harness", &id, "--result", "passed"]);
    let cursor = agent_id(root, "type", "cursor");

    // 旧版安装、托管目标与本机标签也在 state.json 里，同样不能动。
    let mut seeded = state(root);
    let place = dir.join("legacy").to_string_lossy().to_string();
    seeded["installs"] = json!([{"agentId": id, "skillId": "legacy", "fingerprint": "f", "targetPath": place, "installedAt": "2026-01-01T00:00:00Z"}]);
    seeded["managedTargets"] = json!([{"skillKey": "legacy", "dirName": "legacy", "agentId": id, "targetPath": place, "method": "copy", "fingerprint": "f"}]);
    seeded["agentTags"] = json!({id.clone(): ["工作"], cursor.clone(): ["试用"]});
    fs::write(
        root.join("data/state.json"),
        serde_json::to_vec_pretty(&seeded).unwrap(),
    )
    .unwrap();
    json_of(root, &["list-agents"]);

    let before = everything_but_the_hidden_list(root);
    let agents = json_of(root, &["list-agents"]);
    let links = json_of(root, &["harness-category-links"]);
    let installs = json_of(root, &["library-installs"]);
    for agent in [&id, &cursor] {
        write(root, &["hide-agent", agent]);
    }
    json_of(root, &["list-agents"]);
    json_of(root, &["library-installs"]);
    assert_eq!(state(root)["hiddenAgentIds"], json!([id, cursor]));
    let hidden = everything_but_the_hidden_list(root);
    assert_eq!(hidden.0, before.0, "state.json 只多了隐藏名单");
    assert_eq!(hidden.1, before.1, "其他文件、链接与目录逐字节不变");
    for file in [
        "harness-tags.json",
        "harness-verifications.json",
        "library-installs.json",
    ] {
        assert!(
            before.1.contains_key(&format!("data/{file}")),
            "夹具应包含 {file}"
        );
    }

    for agent in [&id, &cursor] {
        write(root, &["unhide-agent", agent]);
    }
    assert!(everything_but_the_hidden_list(root) == before);
    assert_eq!(json_of(root, &["list-agents"]), agents);
    assert_eq!(json_of(root, &["harness-category-links"]), links);
    assert_eq!(json_of(root, &["library-installs"]), installs);
}

#[test]
fn every_parallel_path_skips_hidden_tools() {
    let sb = sandbox();
    let root = &sb.root;
    // Qoder 只用自己的目录；共享目录里的副本另有别的工具在用，不随隐藏消失。
    fs::create_dir_all(root.join("home/.qoder/skills")).unwrap();
    let (id, dir) = add_custom(root, "acme");
    let custom = format!("custom:{id}");
    install(root, "alpha", &[&custom, "qoder"]);
    write(
        root,
        &["library-category-set", "alpha", "--category", "开发"],
    );
    for target in [custom.as_str(), "qoder", "opencode"] {
        write(root, &["harness-category-link", target, "开发"]);
    }
    write_skill(&dir.join("stray-custom"), "stray-custom");
    write_skill(&root.join("home/.qoder/skills/stray"), "stray-qoder");
    fs::write(
        root.join("home/.config/opencode/opencode.json"),
        r#"{"mcp":{"seen":{"type":"local","command":["echo"]}}}"#,
    )
    .unwrap();
    write(
        root,
        &[
            "add-library-mcp",
            "--config",
            r#"{"mcpServers":{"demo":{"command":"echo"}}}"#,
        ],
    );
    let opencode = agent_id(root, "type", "opencode");
    let qoder = agent_id(root, "type", "qoder");
    let seen = |args: &[&str]| json_of(root, args).to_string();
    let listing: &[&[&str]] = &[
        &["library-installs"],
        &["harness-scan"],
        &["harness-category-links"],
        &["library-link-distribute"],
        &["library-update"],
        &["maintenance-skills"],
        &["scan-mcp"],
    ];
    assert!(seen(&["library-installs"]).contains("acme"));
    assert!(seen(&["harness-scan"]).contains("stray-qoder"));
    assert!(seen(&["scan-mcp"]).contains("seen"));
    assert!(seen(&["library-update"]).contains("alpha@qoder"));

    for agent in [&id, &qoder, &opencode] {
        write(root, &["hide-agent", agent]);
    }
    for args in listing {
        let text = seen(args);
        for gone in [
            id.as_str(),
            "\"qoder\"",
            "\"opencode\"",
            "stray",
            "@qoder",
        ] {
            assert!(!text.contains(gone), "{args:?} 不应再出现 {gone}：{text}");
        }
    }
    assert!(!seen(&["scan-mcp"]).contains("seen"));

    // 指名隐藏的工具：不写入，并说清怎样恢复。
    let reason = refused(root, &["library-distribute", "alpha", "--target", &custom]);
    assert!(
        reason.contains("已隐藏") && reason.contains("unhide-agent"),
        "{reason}"
    );
    for args in [
        vec!["library-distribute", "alpha", "--target", "qoder"],
        vec!["library-distribute", "alpha", "--remove", "qoder"],
        vec!["library-pin", "alpha", "--target", "qoder"],
        vec!["library-mcp-distribute", "--target", "demo=opencode"],
    ] {
        let preview = json_of(root, &args);
        let item = &preview["items"][0];
        assert_eq!(item["selectable"], false, "{args:?}：{preview:#}");
        assert!(
            item["reason"].as_str().unwrap().contains("已隐藏"),
            "{args:?}：{item:#}"
        );
    }

    // 删除资源库里的 Skill 后，不建议卸载隐藏工具里的副本；旧命令 uninstall 也不去碰。
    let blocked = refused(root, &["uninstall", "alpha", "--target", &qoder]);
    assert!(blocked.contains("已隐藏"), "{blocked}");
    write(root, &["library-delete", "alpha"]);
    let text = seen(&["library-link-distribute"]);
    assert!(!text.contains("alpha@"), "{text}");
    assert!(fs::symlink_metadata(root.join("home/.qoder/skills/alpha")).is_ok());

    for agent in [&id, &qoder, &opencode] {
        write(root, &["unhide-agent", agent]);
    }
    assert!(seen(&["library-link-distribute"]).contains("alpha@qoder"));
    assert!(seen(&["harness-scan"]).contains("stray-qoder"));
}

#[test]
fn remove_commands_are_gone_from_cli_and_mcp() {
    let sb = sandbox();
    let root = &sb.root;
    let (id, _) = add_custom(root, "acme");
    for command in ["remove-agent", "remove-harness"] {
        for args in [vec![command, &id], vec![command, &id, "--yes"]] {
            let text = refused(root, &args);
            assert!(text.contains("未知指令"), "{args:?}：{text}");
        }
    }
    assert!(has(&json_of(root, &["list-agents"]), "id", &id));
    let help = ok(root, &["help"]);
    assert!(!help.contains("remove-agent"), "{help}");
    for command in ["hide-agent", "unhide-agent", "--include-hidden"] {
        assert!(help.contains(command), "帮助里应有 {command}");
    }

    let mut mcp = Mcp::start(root);
    let tools = mcp.send("tools/list", json!({}))["result"]["tools"].clone();
    assert!(!has(&tools, "name", "remove_agent") && !has(&tools, "name", "remove_harness"));
    for name in ["remove_agent", "remove_harness"] {
        let params = json!({"name": name, "arguments": {"agent_id": id}});
        assert_eq!(mcp.send("tools/call", params)["error"]["code"], -32601);
    }
}

#[test]
fn mcp_can_hide_list_hidden_and_unhide() {
    let sb = sandbox();
    let root = &sb.root;
    let codex = agent_id(root, "type", "codex");
    let mut mcp = Mcp::start(root);
    let tools = mcp.send("tools/list", json!({}))["result"]["tools"].clone();
    for name in ["hide_agent", "unhide_agent"] {
        assert!(has(&tools, "name", name), "应列出 {name}");
    }
    for name in ["list_agents", "list_harness_presets"] {
        let tool = list(&tools)
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap();
        assert_eq!(
            tool["inputSchema"]["properties"]["include_hidden"]["type"],
            "boolean"
        );
    }

    for (hide, unhide) in [
        ("hide_agent", "unhide_agent"),
        ("hide_harness", "unhide_harness"),
    ] {
        mcp.confirmed(hide, json!({"agent_id": codex}));
        assert!(!has(&mcp.call("list_agents", json!({})), "id", &codex));
        assert!(!has(
            &mcp.call("list_harness_presets", json!({})),
            "type",
            "codex"
        ));
        let all = mcp.call("list_agents", json!({"include_hidden": true}));
        let agent = list(&all).iter().find(|agent| agent["id"] == codex);
        assert_eq!(agent.unwrap()["hidden"], true);
        let presets = mcp.call("list_harness_presets", json!({"include_hidden": true}));
        assert!(has(&presets, "type", "codex"));
        // CLI 与 MCP 读的是同一份名单。
        assert!(!has(&json_of(root, &["list-agents"]), "id", &codex));

        mcp.confirmed(unhide, json!({"agent_id": codex}));
        assert!(has(&mcp.call("list_agents", json!({})), "id", &codex));
    }
}
