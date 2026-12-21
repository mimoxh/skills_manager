//! 工单 #14「自定义 Harness」验收测试：通过真实程序的 CLI（T2）与 stdio MCP（T3）。
//!
//! 每个测试新建带隔离标记的根目录，只在隔离用户目录中合成 Harness、MCP 配置和技能来源；
//! 子进程只设置隔离根目录，不读写真实用户目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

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
        .entry_output()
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
        let mut result = response["result"].clone();
        // MCP 启动命令的变更只能由本人在桌面批准；其余工具保持原始结果。
        // 没给目标时仍是原有的「先问目标」，不登记申请。
        if name.ends_with("_mcp_server") && arguments["agent_ids"].is_array() {
            result = confirm::approve_mcp(root, &result);
        }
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
    let (ok, stdout, stderr) = confirm::write(|| cli(root, &args));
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
            (
                "install_mcp_server",
                json!({"name":"demo","command":"echo"}),
            ),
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
        .unwrap_or_else(|| {
            panic!(
                "install_mcp_server 缺少 availableMcpAgents：{:#?}",
                results[2]
            )
        });
    assert!(
        !available_mcp.iter().any(|agent| agent["id"] == id),
        "未填写 MCP 设置的自定义 Harness 不应成为 MCP 写入目标：{available_mcp:#?}"
    );

    let (ok, stdout, stderr) =
        confirm::write(|| cli(&sb.root, &["install", &source_text, "--target", &id, "-y"]));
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
        &[
            "--mcp-config",
            &generic_config_text,
            "--mcp-format",
            "generic",
        ],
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
            (
                "install_mcp_server",
                json!({"name":"demo","command":"echo"}),
            ),
            (
                "install_mcp_server",
                json!({"name":"demo","command":"echo","agent_ids":[generic_id]}),
            ),
            (
                "install_mcp_server",
                json!({"name":"demo","command":"echo","agent_ids":[codex_id]}),
            ),
        ],
    );
    let available = results[0]["metadata"]["availableMcpAgents"]
        .as_array()
        .unwrap();
    for id in [&generic_id, &codex_id] {
        assert!(
            available
                .iter()
                .any(|agent| &agent["id"].as_str().unwrap_or_default() == id),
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

fn combined(stdout: &str, stderr: &str) -> String {
    format!("{stdout}{stderr}")
}

#[test]
fn custom_harness_verification_shows_manual_steps_and_records_manual_result() {
    let sb = sandbox();
    let skills_dir = sb.home.join("tools").join("acme").join("skills");
    let source = write_skill_source(&sb.root);
    let source_text = text(&source);
    let id = add_custom(&sb.root, "Acme Verify", &skills_dir, &[]);
    let (ok, stdout, stderr) =
        confirm::write(|| cli(&sb.root, &["install", &source_text, "--target", &id, "-y"]));
    assert!(ok, "安装验收技能失败：\n{stdout}{stderr}");

    let (ok, stdout, stderr) = cli(&sb.root, &["verify-harness", &id, "--skill", "Demo Skill"]);
    assert!(ok, "verify-harness 显示步骤失败：\n{stdout}{stderr}");
    assert!(
        stdout.contains(&text(&skills_dir)),
        "步骤应包含技能目录：\n{stdout}"
    );
    assert!(
        stdout.contains("Demo Skill"),
        "步骤应包含技能名：\n{stdout}"
    );
    assert!(
        stdout.contains("重启或刷新 Acme Verify"),
        "步骤应包含人工操作：\n{stdout}"
    );

    let passed = confirm::write(|| {
        cli_json(
            &sb.root,
            &[
                "verify-harness",
                &id,
                "--skill",
                "Demo Skill",
                "--result",
                "passed",
                "--note",
                "人工确认",
            ],
        )
    });
    assert_eq!(passed["harnessId"], id);
    assert_eq!(passed["skill"], "Demo Skill");
    assert_eq!(passed["records"][0]["result"], "passed");
    assert_eq!(passed["records"][0]["method"], "manual");
    assert_eq!(passed["records"][0]["note"], "人工确认");

    // 每次 CLI 都是新进程；这里验证记录确实持久化并能读回。
    let read_back = cli_json(&sb.root, &["verify-harness", &id, "--skill", "Demo Skill"]);
    assert_eq!(read_back["records"].as_array().unwrap().len(), 1);
    assert_eq!(read_back["records"][0]["result"], "passed");

    let failed = confirm::write(|| {
        cli_json(
            &sb.root,
            &[
                "verify-harness",
                &id,
                "--skill",
                "Demo Skill",
                "--result",
                "failed",
                "--note",
                "触发失败",
            ],
        )
    });
    let records = failed["records"].as_array().unwrap();
    assert_eq!(records.len(), 2, "历史应保留两条：{failed:#?}");
    assert_eq!(
        records[0]["result"], "failed",
        "最新记录应排在最前：{records:#?}"
    );
    assert_eq!(records[0]["note"], "触发失败");
    assert_eq!(records[1]["result"], "passed");

    let (ok, stdout, stderr) = cli(
        &sb.root,
        &[
            "verify-harness",
            &id,
            "--skill",
            "Missing Skill",
            "--result",
            "passed",
        ],
    );
    assert!(!ok, "未安装到该 Harness 的技能应被拒绝：\n{stdout}{stderr}");
    assert!(
        combined(&stdout, &stderr).contains("未安装到 Acme Verify"),
        "拒绝原因应说明技能未安装到该 Harness：\n{stdout}{stderr}"
    );

    let (ok, stdout, stderr) = cli(&sb.root, &["verify-harness", &id, "--result", "unknown"]);
    assert!(!ok, "非法 --result 应被拒绝：\n{stdout}{stderr}");
    assert!(
        combined(&stdout, &stderr).contains("passed")
            && combined(&stdout, &stderr).contains("failed"),
        "拒绝原因应说明可选结果：\n{stdout}{stderr}"
    );

    write_file(
        &sb.home.join(".codex").join("config.toml"),
        "model = \"synthetic\"\n",
    );
    let agents = cli_json(&sb.root, &["list-agents"]);
    let codex_id = agents
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["type"] == "codex")
        .unwrap_or_else(|| panic!("缺少检测到的 codex 预设：{agents:#?}"))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (ok, stdout, stderr) = cli(&sb.root, &["verify-harness", &codex_id]);
    assert!(!ok, "预设 Harness 应被拒绝：\n{stdout}{stderr}");
    assert!(
        combined(&stdout, &stderr).contains("自定义 Harness"),
        "拒绝原因应说明只支持自定义 Harness：\n{stdout}{stderr}"
    );
}

#[test]
fn custom_harness_can_be_edited() {
    let sb = sandbox();
    let old_dir = sb.home.join("tools").join("acme-old").join("skills");
    let new_dir = sb.home.join("tools").join("acme-new").join("skills");
    let id = add_custom(&sb.root, "Acme Before", &old_dir, &[]);

    let new_dir_text = text(&new_dir);
    let (ok, stdout, stderr) = confirm::write(|| {
        cli(
            &sb.root,
            &[
                "edit-agent",
                &id,
                "--name",
                "Acme After",
                "--path",
                &new_dir_text,
            ],
        )
    });
    assert!(ok, "edit-agent 失败：\n{stdout}{stderr}");

    let agents = cli_json(&sb.root, &["list-agents"]);
    let agent = agents
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == id)
        .unwrap_or_else(|| panic!("编辑后 list-agents 缺少 {id}：{agents:#?}"));
    assert_eq!(agent["name"], "Acme After");
    assert_eq!(agent["skillsPath"], new_dir_text);
}

#[test]
fn removing_custom_harness_warns_about_installs_and_keeps_files() {
    let sb = sandbox();
    let skills_dir = sb.home.join("tools").join("acme").join("skills");
    let source = write_skill_source(&sb.root);
    let source_text = text(&source);
    let id = add_custom(&sb.root, "Acme Remove", &skills_dir, &[]);
    let (ok, stdout, stderr) =
        confirm::write(|| cli(&sb.root, &["install", &source_text, "--target", &id, "-y"]));
    assert!(ok, "安装技能失败：\n{stdout}{stderr}");
    let recorded = confirm::write(|| {
        cli_json(
            &sb.root,
            &[
                "verify-harness",
                &id,
                "--skill",
                "Demo Skill",
                "--result",
                "passed",
            ],
        )
    });
    assert_eq!(recorded["records"][0]["result"], "passed");

    let (ok, stdout, stderr) = cli(&sb.root, &["remove-agent", &id]);
    assert!(!ok, "有安装且未确认时删除应失败：\n{stdout}{stderr}");
    let refusal = combined(&stdout, &stderr);
    assert!(
        refusal.contains("Demo Skill"),
        "拒绝输出应列出技能名：\n{refusal}"
    );
    assert!(
        refusal.contains("不会删除"),
        "拒绝输出应说明不删文件：\n{refusal}"
    );
    assert!(
        refusal.contains("--yes"),
        "拒绝输出应给出确认参数：\n{refusal}"
    );
    let agents = cli_json(&sb.root, &["list-agents"]);
    assert!(
        agents
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["id"] == id),
        "未确认时 Harness 应仍在列表中：{agents:#?}"
    );

    let (ok, stdout, stderr) = confirm::write(|| cli(&sb.root, &["remove-agent", &id, "--yes"]));
    assert!(ok, "确认删除失败：\n{stdout}{stderr}");
    assert!(
        combined(&stdout, &stderr).contains("文件未删除"),
        "删除输出应说明文件未删除：\n{stdout}{stderr}"
    );
    assert!(
        skills_dir.join("demo-skill").join("SKILL.md").is_file(),
        "删除 Harness 设置不得删除目录中的技能文件"
    );

    let agents = cli_json(&sb.root, &["list-agents"]);
    assert!(
        !agents
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["id"] == id),
        "删除后 CLI list-agents 不应含该 Harness：{agents:#?}"
    );
    let results = mcp_results(
        &sb.root,
        &[
            ("list_agents", json!({})),
            ("inspect_source", json!({"source": source_text})),
        ],
    );
    let mcp_agents = result_json(&results[0]);
    assert!(
        !mcp_agents
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["id"] == id),
        "删除后 MCP list_agents 不应含该 Harness：{mcp_agents:#?}"
    );
    let inspection = result_json(&results[1]);
    assert!(
        !inspection["availableAgents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["id"] == id),
        "删除后 inspect_source 不应含该 Harness：{inspection:#?}"
    );

    let records_path = sb.root.join("data").join("harness-verifications.json");
    if records_path.exists() {
        let records: Value =
            serde_json::from_str(&fs::read_to_string(records_path).unwrap()).unwrap();
        assert!(
            !records["records"]
                .as_array()
                .unwrap()
                .iter()
                .any(|record| record["harnessId"] == id),
            "删除 Harness 后其验收记录应一并删除：{records:#?}"
        );
    }

    let empty_dir = sb.home.join("tools").join("empty").join("skills");
    let empty_id = add_custom(&sb.root, "Acme Empty", &empty_dir, &[]);
    let (ok, stdout, stderr) = confirm::write(|| cli(&sb.root, &["remove-agent", &empty_id]));
    assert!(
        ok,
        "无安装的 Harness 不需 --yes 即可删除：\n{stdout}{stderr}"
    );
    let agents = cli_json(&sb.root, &["list-agents"]);
    assert!(
        !agents
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["id"] == empty_id),
        "无安装 Harness 删除后不应再列出：{agents:#?}"
    );
}

fn assert_cli_rejected(root: &Path, args: &[&str], reason: &str, baseline: &Value) {
    let (ok, stdout, stderr) = cli(root, args);
    assert!(!ok, "应拒绝 {:?}：\n{stdout}{stderr}", args);
    assert!(
        combined(&stdout, &stderr).contains(reason),
        "拒绝 {:?} 时应说明原因 `{reason}`：\n{stdout}{stderr}",
        args
    );
    let now = cli_json(root, &["list-agents"]);
    assert_eq!(&now, baseline, "拒绝 {:?} 后 list-agents 不应变化", args);
}

#[test]
fn custom_harness_save_is_rejected_for_empty_name_empty_dir_or_duplicate_dir() {
    let sb = sandbox();
    write_file(
        &sb.home.join(".codex").join("config.toml"),
        "model = \"synthetic\"\n",
    );
    let dir_a = sb.home.join("tools").join("alpha").join("skills");
    let dir_b = sb.home.join("tools").join("beta").join("skills");
    let id_a = add_custom(&sb.root, "Alpha", &dir_a, &[]);
    let baseline = cli_json(&sb.root, &["list-agents"]);

    let free_dir = text(&sb.home.join("tools").join("free").join("skills"));
    assert_cli_rejected(
        &sb.root,
        &["add-agent", "custom", "--path", &free_dir],
        "自定义 Harness 需要名称",
        &baseline,
    );
    assert_cli_rejected(
        &sb.root,
        &["add-agent", "custom", "--name", "", "--path", &free_dir],
        "自定义 Harness 需要名称",
        &baseline,
    );
    assert_cli_rejected(
        &sb.root,
        &["add-agent", "custom", "--name", "No Path"],
        "自定义 Harness 需要技能目录",
        &baseline,
    );
    assert_cli_rejected(
        &sb.root,
        &["add-agent", "custom", "--name", "Empty Path", "--path", ""],
        "自定义 Harness 需要技能目录",
        &baseline,
    );

    let dir_a_text = text(&dir_a);
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Duplicate",
            "--path",
            &dir_a_text,
        ],
        "技能目录与已有 Harness",
        &baseline,
    );
    let trailing = format!("{}{}", dir_a_text, std::path::MAIN_SEPARATOR);
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Trailing",
            "--path",
            &trailing,
        ],
        "技能目录与已有 Harness",
        &baseline,
    );

    let preset_dir = text(&sb.home.join(".codex").join("skills"));
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Preset Duplicate",
            "--path",
            &preset_dir,
        ],
        "技能目录与已有 Harness",
        &baseline,
    );

    add_custom(&sb.root, "Beta", &dir_b, &[]);
    let before_edit = cli_json(&sb.root, &["list-agents"]);
    let dir_b_text = text(&dir_b);
    assert_cli_rejected(
        &sb.root,
        &["edit-agent", &id_a, "--path", &dir_b_text],
        "技能目录与已有 Harness",
        &before_edit,
    );
}

#[test]
fn custom_harness_mcp_settings_must_be_complete_and_supported() {
    let sb = sandbox();
    let config_dir = sb.home.join("tools").join("mcp");
    let valid_json = config_dir.join("valid.json");
    let wrong_toml = config_dir.join("wrong.toml");
    write_file(&valid_json, "{}\n");
    write_file(&wrong_toml, "{}\n");
    let valid_json_text = text(&valid_json);
    let wrong_toml_text = text(&wrong_toml);
    let baseline = cli_json(&sb.root, &["list-agents"]);

    let only_path_dir = text(&sb.home.join("tools").join("only-path").join("skills"));
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Only Path",
            "--path",
            &only_path_dir,
            "--mcp-config",
            &valid_json_text,
        ],
        "MCP 配置路径和格式需要同时填写",
        &baseline,
    );
    let only_format_dir = text(&sb.home.join("tools").join("only-format").join("skills"));
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Only Format",
            "--path",
            &only_format_dir,
            "--mcp-format",
            "generic",
        ],
        "MCP 配置路径和格式需要同时填写",
        &baseline,
    );
    let unknown_dir = text(&sb.home.join("tools").join("unknown-format").join("skills"));
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Unknown Format",
            "--path",
            &unknown_dir,
            "--mcp-config",
            &valid_json_text,
            "--mcp-format",
            "yaml",
        ],
        "不支持的 MCP 格式",
        &baseline,
    );
    let wrong_ext_dir = text(&sb.home.join("tools").join("wrong-ext").join("skills"));
    assert_cli_rejected(
        &sb.root,
        &[
            "add-agent",
            "custom",
            "--name",
            "Wrong Extension",
            "--path",
            &wrong_ext_dir,
            "--mcp-config",
            &wrong_toml_text,
            "--mcp-format",
            "generic",
        ],
        "mcpConfigPath 必须指向",
        &baseline,
    );
}

fn operation_results(text: &str) -> Vec<Value> {
    let start = text
        .find('[')
        .unwrap_or_else(|| panic!("MCP 结果文本缺少 JSON 数组：\n{text}"));
    serde_json::from_str(&text[start..])
        .unwrap_or_else(|e| panic!("MCP 结果 JSON 无法解析：{e}\n{text}"))
}

fn assert_file_unchanged(path: &Path, bytes: &[u8], modified: std::time::SystemTime) {
    assert_eq!(
        fs::read(path).unwrap(),
        bytes,
        "{} 的字节不应变化",
        path.display()
    );
    assert_eq!(
        fs::metadata(path).unwrap().modified().unwrap(),
        modified,
        "{} 的修改时间不应变化",
        path.display()
    );
}

#[test]
fn mcp_write_is_refused_when_file_content_does_not_match_custom_format() {
    let sb = sandbox();

    let shaped_dir = sb.home.join("tools").join("shaped");
    let shaped_config = shaped_dir.join("mcp.json");
    let shaped_content = "{\"mcp\":{\"x\":{\"type\":\"local\",\"command\":[\"a\"]}}}\n";
    write_file(&shaped_config, shaped_content);
    let shaped_config_text = text(&shaped_config);
    let shaped_id = add_custom(
        &sb.root,
        "Shaped MCP",
        &shaped_dir.join("skills"),
        &[
            "--mcp-config",
            &shaped_config_text,
            "--mcp-format",
            "generic",
        ],
    );
    let shaped_bytes = fs::read(&shaped_config).unwrap();
    let shaped_modified = fs::metadata(&shaped_config).unwrap().modified().unwrap();

    let toml_dir = sb.home.join("tools").join("toml-in-json");
    let toml_config = toml_dir.join("mcp.json");
    write_file(&toml_config, "[mcp_servers.demo]\ncommand = \"echo\"\n");
    let toml_config_text = text(&toml_config);
    let toml_id = add_custom(
        &sb.root,
        "Toml In Json",
        &toml_dir.join("skills"),
        &["--mcp-config", &toml_config_text, "--mcp-format", "generic"],
    );
    let toml_bytes = fs::read(&toml_config).unwrap();
    let toml_modified = fs::metadata(&toml_config).unwrap().modified().unwrap();

    let results = mcp_results(
        &sb.root,
        &[
            (
                "install_mcp_server",
                json!({"name":"demo","command":"echo","agent_ids":[shaped_id]}),
            ),
            (
                "remove_mcp_server",
                json!({"name":"demo","agent_ids":[shaped_id]}),
            ),
            (
                "install_mcp_server",
                json!({"name":"demo","command":"echo","agent_ids":[toml_id]}),
            ),
        ],
    );

    let install_ops = operation_results(result_text(&results[0]));
    assert_eq!(
        install_ops[0]["action"], "error",
        "格式不符时应记 error：{install_ops:#?}"
    );
    let install_message = install_ops[0]["message"].as_str().unwrap_or_default();
    assert!(
        install_message.contains("格式") && install_message.contains("未写入"),
        "错误应说明格式不符且未写入：{install_message}"
    );
    assert_file_unchanged(&shaped_config, &shaped_bytes, shaped_modified);

    let remove_ops = operation_results(result_text(&results[1]));
    assert_eq!(
        remove_ops[0]["action"], "error",
        "删除也应先做格式检查：{remove_ops:#?}"
    );
    let remove_message = remove_ops[0]["message"].as_str().unwrap_or_default();
    assert!(
        remove_message.contains("格式") && remove_message.contains("未写入"),
        "删除错误应说明格式不符且未写入：{remove_message}"
    );
    assert_file_unchanged(&shaped_config, &shaped_bytes, shaped_modified);

    let toml_ops = operation_results(result_text(&results[2]));
    assert_eq!(
        toml_ops[0]["action"], "error",
        "JSON 文件中的 TOML 文本应被拒绝：{toml_ops:#?}"
    );
    let toml_message = toml_ops[0]["message"].as_str().unwrap_or_default();
    assert!(
        toml_message.contains("不是有效的 JSON") && toml_message.contains("未写入"),
        "错误应说明 JSON 语法不符且未写入：{toml_message}"
    );
    assert_file_unchanged(&toml_config, &toml_bytes, toml_modified);
}
