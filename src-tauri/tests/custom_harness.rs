//! 工单 #14「自定义 Harness」验收测试：通过真实程序的 CLI（T2）与 stdio MCP（T3）。
//!
//! 每个测试新建带隔离标记的根目录，只在隔离用户目录中合成 Harness、MCP 配置和技能来源；
//! 子进程只设置隔离根目录，不读写真实用户目录。

use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

fn sandbox() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();
    Sandbox {
        _temp: temp,
        root,
        home,
    }
}

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// 运行真实程序的 CLI，返回（是否成功，stdout，stderr）。
fn cli(root: &Path, args: &[&str]) -> (bool, String, String) {
    let output = Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .output()
        .expect("启动 CLI 失败");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn cli_json(root: &Path, args: &[&str]) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    let (ok, stdout, stderr) = cli(root, &args);
    assert!(ok, "CLI {:?} 失败：\n{stdout}{stderr}", args);
    serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("CLI {:?} 的输出不是 JSON：{e}\n{stdout}", args))
}

/// 以真实程序启动 stdio MCP，依次调用工具并返回完整 result；关闭 stdin 后进程必须正常退出。
fn mcp_results(root: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |request: Value| -> Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("MCP 响应不是 JSON：{e}\n{line}"))
    };
    call(
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"custom-harness-test","version":"0"}}}),
    );
    let mut results = Vec::new();
    for (index, (name, arguments)) in calls.iter().enumerate() {
        let response = call(
            json!({"jsonrpc":"2.0","id":index + 1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        );
        let result = response["result"].clone();
        assert_ne!(
            result["isError"],
            json!(true),
            "MCP {name} 返回错误：{result}"
        );
        results.push(result);
    }
    drop(call);
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "MCP 进程退出状态失败：{status}");
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("stdin 关闭后 MCP 进程未退出");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    results
}

fn result_text(result: &Value) -> &str {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("MCP 结果缺少文本：{result}"))
}

fn result_json(result: &Value) -> Value {
    serde_json::from_str(result_text(result))
        .unwrap_or_else(|e| panic!("MCP 文本不是 JSON：{e}\n{}", result_text(result)))
}

fn write_skill_source(root: &Path) -> PathBuf {
    let dir = root.join("src").join("demo-skill");
    write_file(
        &dir.join("SKILL.md"),
        "---\nname: Demo Skill\ndescription: 用于自定义 Harness 验收\n---\n\n# Demo Skill\n",
    );
    dir
}

fn add_custom(root: &Path, name: &str, skills_dir: &Path, extra: &[&str]) -> String {
    let path = text(skills_dir);
    let mut args = vec!["add-agent", "custom", "--name", name, "--path", &path];
    args.extend_from_slice(extra);
    let (ok, stdout, stderr) = cli(root, &args);
    assert!(ok, "add-agent custom 失败：\n{stdout}{stderr}");
    let agents = cli_json(root, &["list-agents"]);
    agents
        .as_array()
        .unwrap_or_else(|| panic!("list-agents --json 不是数组：{agents}"))
        .iter()
        .find(|agent| agent["name"] == name)
        .unwrap_or_else(|| panic!("list-agents 缺少 {name}：{agents:#?}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn custom_harness_with_only_name_and_dir_is_a_distribution_target_but_not_an_mcp_target() {
    let sb = sandbox();
    let skills_dir = sb.home.join("tools").join("acme").join("skills");
    let source = write_skill_source(&sb.root);
    let source_text = text(&source);

    let id = add_custom(&sb.root, "Acme Agent", &skills_dir, &[]);
    assert!(!id.trim().is_empty());

    let cli_agents = cli_json(&sb.root, &["list-agents"]);
    let cli_agent = cli_agents
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == id)
        .unwrap_or_else(|| panic!("CLI list-agents 缺少自定义 Harness：{cli_agents:#?}"));
    assert_eq!(cli_agent["type"], "custom");
    assert_eq!(cli_agent["skillsPath"], text(&skills_dir));
    assert_eq!(cli_agent["supportsMcp"], false);

    let results = mcp_results(
        &sb.root,
        &[
            ("list_agents", json!({})),
            ("inspect_source", json!({"source": source_text})),
            ("install_mcp_server", json!({"name":"demo","command":"echo"})),
        ],
    );
    let mcp_agents = result_json(&results[0]);
    let mcp_agent = mcp_agents
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == id)
        .unwrap_or_else(|| panic!("MCP list_agents 缺少自定义 Harness：{mcp_agents:#?}"));
    assert_eq!(mcp_agent["type"], "custom");
    assert_eq!(mcp_agent["skillsPath"], text(&skills_dir));
    assert_eq!(mcp_agent["supportsMcp"], false);

    let inspection = result_json(&results[1]);
    assert!(
        inspection["availableAgents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["id"] == id),
        "inspect_source 应把自定义 Harness 列为分发目标：{inspection:#?}"
    );

    let available_mcp = results[2]["metadata"]["availableMcpAgents"]
        .as_array()
        .unwrap_or_else(|| panic!("install_mcp_server 缺少 availableMcpAgents：{:#?}", results[2]));
    assert!(
        !available_mcp.iter().any(|agent| agent["id"] == id),
        "未填写 MCP 设置的自定义 Harness 不应成为 MCP 写入目标：{available_mcp:#?}"
    );

    let (ok, stdout, stderr) = cli(
        &sb.root,
        &["install", &source_text, "--target", &id, "-y"],
    );
    assert!(ok, "CLI install 到自定义 Harness 失败：\n{stdout}{stderr}");
    assert!(
        skills_dir.join("demo-skill").join("SKILL.md").is_file(),
        "技能文件应落入自定义 Harness 目录"
    );
}

#[test]
fn custom_harness_with_mcp_path_and_format_becomes_an_mcp_write_target() {
    let sb = sandbox();
    let generic_dir = sb.home.join("tools").join("acme");
    let generic_skills = generic_dir.join("skills");
    let generic_config = generic_dir.join("mcp.json");
    write_file(&generic_config, "{\"theme\":\"dark\"}\n");
    let generic_config_text = text(&generic_config);
    let generic_id = add_custom(
        &sb.root,
        "Acme MCP",
        &generic_skills,
        &["--mcp-config", &generic_config_text, "--mcp-format", "generic"],
    );

    let codex_dir = sb.home.join("tools").join("codexlike");
    let codex_skills = codex_dir.join("skills");
    let codex_config = codex_dir.join("config.toml");
    write_file(&codex_config, "model = \"synthetic\"\n");
    let codex_config_text = text(&codex_config);
    let codex_id = add_custom(
        &sb.root,
        "Codex Like",
        &codex_skills,
        &["--mcp-config", &codex_config_text, "--mcp-format", "codex"],
    );

    let cli_agents = cli_json(&sb.root, &["list-agents"]);
    for id in [&generic_id, &codex_id] {
        let agent = cli_agents
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| &agent["id"].as_str().unwrap_or_default() == id)
            .unwrap_or_else(|| panic!("list-agents 缺少 {id}：{cli_agents:#?}"));
        assert_eq!(agent["supportsMcp"], true, "{agent:#?}");
    }

    let results = mcp_results(
        &sb.root,
        &[
            ("install_mcp_server", json!({"name":"demo","command":"echo"})),
            ("install_mcp_server", json!({"name":"demo","command":"echo","agent_ids":[generic_id]})),
            ("install_mcp_server", json!({"name":"demo","command":"echo","agent_ids":[codex_id]})),
        ],
    );
    let available = results[0]["metadata"]["availableMcpAgents"].as_array().unwrap();
    for id in [&generic_id, &codex_id] {
        assert!(
            available.iter().any(|agent| &agent["id"].as_str().unwrap_or_default() == id),
            "availableMcpAgents 缺少 {id}：{available:#?}"
        );
    }
    for result in &results[1..] {
        assert!(
            result_text(result).contains("\"action\": \"added\""),
            "MCP 写入应成功：{}",
            result_text(result)
        );
    }

    let generic_json: Value = serde_json::from_str(&fs::read_to_string(&generic_config).unwrap())
        .unwrap_or_else(|e| panic!("generic MCP 配置不是 JSON：{e}"));
    assert_eq!(generic_json["theme"], "dark", "无关键 theme 应保留");
    assert_eq!(generic_json["mcpServers"]["demo"]["command"], "echo");

    let codex_toml: toml::Value = toml::from_str(&fs::read_to_string(&codex_config).unwrap())
        .unwrap_or_else(|e| panic!("codex MCP 配置不是 TOML：{e}"));
    assert_eq!(codex_toml["model"].as_str(), Some("synthetic"));
    assert_eq!(
        codex_toml["mcp_servers"]["demo"]["command"].as_str(),
        Some("echo"),
        "codex 格式应写入 [mcp_servers.demo]：{codex_toml:#?}"
    );
}
