//! 工单 #13「Harness 自动识别与预设」验收测试：通过真实程序的 CLI（T2）与 stdio MCP（T3）。
//!
//! 每个测试新建带隔离标记的根目录，只在隔离用户目录中合成安装痕迹；
//! 子进程只设置隔离根目录，不读写真实用户目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

#[cfg(any(windows, target_os = "macos"))]
use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const PRESETS: [&str; 19] = [
    "codex",
    "claude",
    "claudeCode",
    "claudeCowork",
    "cursor",
    "trae",
    "opencode",
    "antigravity",
    "devin",
    "mimocode",
    "xiaomiMimo",
    "alma",
    "qoder",
    "qoderCn",
    "dsh",
    "orcaBots",
    "hermes",
    "kiro",
    "cherryStudio",
];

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

/// 运行需要额外环境变量的真实程序 CLI。
fn cli_with_env(
    root: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> (bool, String, String) {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR");
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.entry_output().expect("启动 CLI 失败");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn cli_presets(root: &Path) -> Vec<Value> {
    let (ok, stdout, stderr) = cli(root, &["harness-presets", "--json"]);
    assert!(ok, "CLI harness-presets --json 失败：\n{stdout}{stderr}");
    serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("CLI harness-presets --json 的输出不是 JSON：{e}\n{stdout}"))
}

/// 以真实程序启动 stdio MCP，依次调用工具并返回每个结果的文本；关闭 stdin 后进程必须正常退出。
fn mcp_tools(root: &Path, calls: &[(&str, Value)]) -> Vec<String> {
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
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"harness-presets-test","version":"0"}}}),
    );
    let mut texts = Vec::new();
    for (index, (name, arguments)) in calls.iter().enumerate() {
        let response = call(
            json!({"jsonrpc":"2.0","id":index + 1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        );
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("MCP {name} 未返回文本：{response}"))
            .to_string();
        assert_ne!(
            response["result"]["isError"],
            json!(true),
            "MCP {name} 返回错误：{text}"
        );
        texts.push(text);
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
    texts
}

/// 与 mcp_tools 相同的真实 stdio MCP 调用，但保留完整 JSON-RPC 响应以检查 isError。
fn mcp_tools_raw(root: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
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
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"harness-presets-test","version":"0"}}}),
    );
    let mut responses = Vec::new();
    for (index, (name, arguments)) in calls.iter().enumerate() {
        responses.push(call(
            json!({"jsonrpc":"2.0","id":index + 1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        ));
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
    responses
}

fn mcp_presets_and_agents(root: &Path) -> (Vec<Value>, Vec<Value>) {
    let texts = mcp_tools(
        root,
        &[
            ("list_harness_presets", json!({})),
            ("list_agents", json!({})),
        ],
    );
    let presets = serde_json::from_str(&texts[0]).unwrap_or_else(|e| {
        panic!(
            "MCP list_harness_presets 文本不是 JSON 数组：{e}\n{}",
            texts[0]
        )
    });
    let agents = serde_json::from_str(&texts[1])
        .unwrap_or_else(|e| panic!("MCP list_agents 文本不是 JSON 数组：{e}\n{}", texts[1]));
    (presets, agents)
}

fn preset<'a>(presets: &'a [Value], kind: &str) -> &'a Value {
    presets
        .iter()
        .find(|p| p["type"] == kind)
        .unwrap_or_else(|| panic!("缺少预设 {kind}：{presets:#?}"))
}

fn types_where(presets: &[Value], in_main_list: bool) -> BTreeSet<String> {
    presets
        .iter()
        .filter(|p| p["inMainList"] == json!(in_main_list))
        .map(|p| p["type"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn only_detected_presets_are_in_main_list_and_the_rest_are_in_add_menu() {
    let sb = sandbox();
    // 合成安装痕迹：只放 Codex 的配置文件与 Trae 的用户目录，均不含技能目录。
    write_file(
        &sb.home.join(".codex").join("config.toml"),
        "model = \"synthetic\"\n",
    );
    fs::create_dir_all(sb.home.join(".trae").join("extensions")).unwrap();

    let presets = cli_presets(&sb.root);
    assert_eq!(
        presets
            .iter()
            .map(|p| p["type"].as_str().unwrap_or_default().to_string())
            .collect::<BTreeSet<_>>(),
        set(&PRESETS),
        "应列出全部 19 个预设：{presets:#?}"
    );
    assert_eq!(presets.len(), 19, "{presets:#?}");
    assert_eq!(
        types_where(&presets, true),
        set(&["codex", "trae"]),
        "主列表只应包含检测到的 Codex 与 Trae：{presets:#?}"
    );
    assert_eq!(
        types_where(&presets, false),
        PRESETS
            .iter()
            .filter(|kind| !["codex", "trae"].contains(*kind))
            .map(|kind| kind.to_string())
            .collect::<BTreeSet<_>>(),
        "其余 17 个预设应在「添加」菜单中：{presets:#?}"
    );
    for kind in ["codex", "trae"] {
        assert_eq!(preset(&presets, kind)["status"], "detected", "{presets:#?}");
    }
    for p in presets.iter().filter(|p| p["inMainList"] == json!(false)) {
        assert_eq!(p["status"], "notDetected", "{presets:#?}");
    }
    assert_eq!(
        preset(&presets, "codex")["skillsPath"],
        json!(text(&sb.home.join(".codex").join("skills")))
    );
    assert_eq!(
        preset(&presets, "trae")["skillsPath"],
        json!(text(&sb.home.join(".trae").join("skills")))
    );

    let (ok, human, stderr) = cli(&sb.root, &["harness-presets"]);
    assert!(ok, "CLI harness-presets 失败：\n{human}{stderr}");
    assert!(
        human.contains("添加"),
        "CLI 应说明未检测到的预设在「添加」菜单中：\n{human}"
    );

    let (mcp_presets, agents) = mcp_presets_and_agents(&sb.root);
    assert_eq!(mcp_presets, presets, "MCP 与 CLI 列出的预设不一致");
    let agent_types: BTreeSet<String> = agents
        .iter()
        .filter(|a| a["isHub"] != json!(true))
        .map(|a| a["type"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        agent_types,
        set(&["codex", "trae"]),
        "list_agents 的主列表只应包含检测到的预设：{agents:#?}"
    );
}
// ===== S2：追加到 src-tauri/tests/harness_presets.rs 末尾 =====

/// 本机平台惯用的漫游应用数据目录（Windows %APPDATA%，macOS ~/Library/Application Support），位于隔离用户目录中。
fn app_data(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Roaming")
    } else {
        home.join("Library").join("Application Support")
    }
}

/// 本机平台惯用的本地应用数据目录（Windows %LOCALAPPDATA%；macOS 与漫游目录相同）。
fn local_data(home: &Path) -> PathBuf {
    if cfg!(windows) {
        home.join("AppData").join("Local")
    } else {
        app_data(home)
    }
}

/// 在隔离用户目录中合成一个预设的安装痕迹（不含技能目录，Cowork 除外），
/// 返回本机平台上期望的（技能目录，MCP 配置位置）。
fn synthesize(home: &Path, kind: &str) -> (PathBuf, Option<PathBuf>) {
    match kind {
        "codex" => {
            let dir = home.join(".codex");
            write_file(&dir.join("config.toml"), "model = \"synthetic\"\n");
            (dir.join("skills"), Some(dir.join("config.toml")))
        }
        "claude" => {
            let dir = app_data(home).join("Claude");
            write_file(&dir.join("claude_desktop_config.json"), "{}\n");
            (
                dir.join("skills"),
                Some(dir.join("claude_desktop_config.json")),
            )
        }
        "claudeCode" => {
            write_file(&home.join(".claude.json"), "{}\n");
            (
                home.join(".claude").join("skills"),
                Some(home.join(".claude.json")),
            )
        }
        "claudeCowork" => {
            let plugin = local_data(home)
                .join("Claude-3p")
                .join("local-agent-mode-sessions")
                .join("skills-plugin")
                .join("workspace-1")
                .join("plugin-1");
            fs::create_dir_all(plugin.join("skills")).unwrap();
            write_file(&plugin.join("manifest.json"), "{\"skills\":[]}\n");
            write_file(&plugin.join(".claude-plugin").join("plugin.json"), "{}\n");
            (plugin.join("skills"), None)
        }
        "cursor" => {
            let dir = home.join(".cursor");
            fs::create_dir_all(dir.join("extensions")).unwrap();
            (dir.join("skills"), Some(dir.join("mcp.json")))
        }
        "trae" => {
            fs::create_dir_all(home.join(".trae").join("extensions")).unwrap();
            (
                home.join(".trae").join("skills"),
                Some(app_data(home).join("Trae").join("User").join("mcp.json")),
            )
        }
        "opencode" => {
            let dir = home.join(".config").join("opencode");
            write_file(&dir.join("opencode.json"), "{}\n");
            (dir.join("skills"), Some(dir.join("opencode.json")))
        }
        "cherryStudio" => {
            let data = app_data(home).join("CherryStudio").join("Data");
            fs::create_dir_all(&data).unwrap();
            (data.join("Skills"), None)
        }
        // 以下几个的技能目录就在 <根>/skills；MCP 配置是新条目会写进的那个文件。
        "antigravity" | "alma" | "qoder" | "qoderCn" | "dsh" | "mimocode" | "devin" => {
            let dir = match kind {
                "antigravity" => home.join(".gemini").join("config"),
                "alma" => home.join(".config").join("alma"),
                "qoder" => home.join(".qoder"),
                "qoderCn" => home.join(".qoder-cn"),
                "dsh" => home.join(".dsh"),
                "mimocode" => home.join(".config").join("mimocode"),
                _ if cfg!(windows) => app_data(home).join("devin"),
                _ => home.join(".config").join("devin"),
            };
            fs::create_dir_all(&dir).unwrap();
            let mcp = match kind {
                "antigravity" => dir.join("mcp_config.json"),
                "alma" => dir.join("mcp.json"),
                "qoder" | "qoderCn" => dir.join("mcp.json"),
                "dsh" => dir.join("cordis.patch.yml"),
                "mimocode" => dir.join("mimocode.jsonc"),
                _ => dir.join("mcp_config.json"),
            };
            (dir.join("skills"), Some(mcp))
        }
        // 只在本地技能目录确实存在时才算识别到。
        "hermes" | "kiro" => {
            let skills = home.join(format!(".{kind}")).join("skills");
            fs::create_dir_all(&skills).unwrap();
            let mcp = if kind == "hermes" {
                home.join(".hermes").join("config.yaml")
            } else {
                home.join(".kiro").join("settings").join("mcp.json")
            };
            (skills, Some(mcp))
        }
        "xiaomiMimo" => {
            let engine = app_data(home).join("Xiaomi MiMo").join("engine-config");
            fs::create_dir_all(&engine).unwrap();
            (engine.join("skills"), None)
        }
        "orcaBots" => {
            let skills = home.join(".orca").join("bots").join("bot").join("skills");
            fs::create_dir_all(&skills).unwrap();
            (skills, None)
        }
        other => panic!("未知预设 {other}"),
    }
}

fn path_json(path: &Option<PathBuf>) -> Value {
    path.as_ref().map_or(Value::Null, |p| json!(text(p)))
}

/// 只合成一个预设的痕迹：主列表只有它，显示本机平台的技能目录与 MCP 配置位置，CLI 与 MCP 一致。
fn assert_only_this_preset_detected(kind: &str) {
    let sb = sandbox();
    let (skills, mcp) = synthesize(&sb.home, kind);

    let presets = cli_presets(&sb.root);
    assert_eq!(
        types_where(&presets, true),
        set(&[kind]),
        "主列表只应包含 {kind}：{presets:#?}"
    );
    let found = preset(&presets, kind);
    assert_eq!(found["status"], "detected", "{presets:#?}");
    assert_eq!(found["skillsPath"], json!(text(&skills)), "{kind} 技能目录");
    assert_eq!(
        found["mcpConfigPath"],
        path_json(&mcp),
        "{kind} MCP 配置位置"
    );

    let (mcp_presets, agents) = mcp_presets_and_agents(&sb.root);
    assert_eq!(mcp_presets, presets, "MCP 与 CLI 列出的预设不一致");
    assert!(
        agents
            .iter()
            .any(|a| a["type"] == kind && a["skillsPath"] == json!(text(&skills))),
        "list_agents 应包含识别到的 {kind}：{agents:#?}"
    );
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_codex_alone() {
    assert_only_this_preset_detected("codex");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_claude_desktop_alone() {
    assert_only_this_preset_detected("claude");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_claude_code_alone() {
    assert_only_this_preset_detected("claudeCode");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_claude_desktop_cowork_alone() {
    assert_only_this_preset_detected("claudeCowork");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_cursor_alone() {
    assert_only_this_preset_detected("cursor");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_trae_alone() {
    assert_only_this_preset_detected("trae");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_opencode_alone() {
    assert_only_this_preset_detected("opencode");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_cherry_studio_alone() {
    assert_only_this_preset_detected("cherryStudio");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detects_each_newer_preset_alone() {
    for kind in [
        "antigravity", "devin", "mimocode", "xiaomiMimo", "alma", "qoder", "qoderCn", "dsh",
        "orcaBots", "hermes", "kiro",
    ] {
        assert_only_this_preset_detected(kind);
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn all_presets_are_detected_with_real_skills_dir_and_mcp_config_location() {
    let sb = sandbox();
    let expected: Vec<(&str, PathBuf, Option<PathBuf>)> = PRESETS
        .iter()
        .map(|kind| {
            let (skills, mcp) = synthesize(&sb.home, kind);
            (*kind, skills, mcp)
        })
        .collect();

    let presets = cli_presets(&sb.root);
    assert_eq!(types_where(&presets, true), set(&PRESETS), "{presets:#?}");
    let (ok, human, stderr) = cli(&sb.root, &["harness-presets"]);
    assert!(ok, "CLI harness-presets 失败：\n{human}{stderr}");
    for (kind, skills, mcp) in &expected {
        let found = preset(&presets, kind);
        assert_eq!(found["status"], "detected", "{kind}：{presets:#?}");
        assert_eq!(found["skillsPath"], json!(text(skills)), "{kind} 技能目录");
        assert_eq!(
            found["mcpConfigPath"],
            path_json(mcp),
            "{kind} MCP 配置位置"
        );
        // 有配置文件不等于能写：Claude 桌面版读哪个文件还没核实，DSH 和 Hermes 的 YAML 只能导入。
        let writable = [
            "codex",
            "claudeCode",
            "cursor",
            "trae",
            "opencode",
            "antigravity",
            "devin",
            "mimocode",
            "alma",
            "qoder",
            "qoderCn",
            "kiro",
        ];
        assert_eq!(
            found["mcpWritable"],
            json!(writable.contains(kind)),
            "{kind} 是否可写 MCP"
        );
        assert!(
            human.contains(&text(skills)),
            "CLI 应显示 {kind} 的技能目录 {}：\n{human}",
            skills.display()
        );
        if let Some(mcp) = mcp {
            assert!(
                human.contains(&text(mcp)),
                "CLI 应显示 {kind} 的 MCP 配置位置 {}：\n{human}",
                mcp.display()
            );
        }
    }

    let (mcp_presets, _) = mcp_presets_and_agents(&sb.root);
    assert_eq!(mcp_presets, presets, "MCP 与 CLI 列出的预设不一致");
}
// ===== S3：追加到 src-tauri/tests/harness_presets.rs 末尾 =====

#[test]
fn undetected_preset_can_be_added_manually_from_add_menu() {
    let sb = sandbox();
    let cursor_skills = sb.home.join(".cursor").join("skills");

    let before = cli_presets(&sb.root);
    assert_eq!(
        preset(&before, "cursor")["inMainList"],
        json!(false),
        "未检测到时 Cursor 应在「添加」菜单：{before:#?}"
    );
    assert_eq!(
        preset(&before, "cursor")["skillsPath"],
        json!(text(&cursor_skills)),
        "添加菜单应给出添加时使用的默认技能目录"
    );

    let (ok, stdout, stderr) = confirm::write(|| cli(&sb.root, &["add-agent", "cursor"]));
    assert!(ok, "CLI add-agent cursor 失败：\n{stdout}{stderr}");

    let after = cli_presets(&sb.root);
    assert_eq!(types_where(&after, true), set(&["cursor"]), "{after:#?}");
    let cursor = preset(&after, "cursor");
    assert_eq!(cursor["status"], "added", "{after:#?}");
    assert_eq!(cursor["skillsPath"], json!(text(&cursor_skills)));
    assert_eq!(
        cursor["mcpConfigPath"],
        json!(text(&sb.home.join(".cursor").join("mcp.json")))
    );

    let (mcp_presets, agents) = mcp_presets_and_agents(&sb.root);
    assert_eq!(mcp_presets, after, "MCP 与 CLI 列出的预设不一致");
    assert!(
        agents
            .iter()
            .any(|a| a["type"] == "cursor" && a["skillsPath"] == json!(text(&cursor_skills))),
        "手动添加的 Cursor 应出现在 list_agents：{agents:#?}"
    );
}

#[test]
fn cowork_is_added_manually_only_from_an_existing_plugin_skills_dir() {
    let sb = sandbox();

    let (ok, stdout, stderr) = cli(&sb.root, &["add-agent", "claudeCowork"]);
    assert!(
        !ok,
        "Cowork 没有默认技能目录，未给 --path 时应拒绝：\n{stdout}{stderr}"
    );
    assert!(
        format!("{stdout}{stderr}").contains("--path"),
        "拒绝时应提示用 --path 指定插件技能目录：\n{stdout}{stderr}"
    );

    let not_plugin = sb.home.join("not-a-plugin").join("skills");
    let (ok, stdout, stderr) = cli(
        &sb.root,
        &["add-agent", "claudeCowork", "--path", &text(&not_plugin)],
    );
    assert!(!ok, "不是 Cowork 插件包的目录应拒绝：\n{stdout}{stderr}");
    assert!(!sb.home.join("not-a-plugin").exists(), "拒绝时不得创建目录");

    let plugin = sb.home.join("cowork-sessions").join("plugin-1");
    fs::create_dir_all(plugin.join("skills")).unwrap();
    write_file(&plugin.join("manifest.json"), "{\"skills\":[]}\n");
    write_file(&plugin.join(".claude-plugin").join("plugin.json"), "{}\n");
    let skills = plugin.join("skills");
    let (ok, stdout, stderr) = confirm::write(|| cli(
        &sb.root,
        &["add-agent", "claudeCowork", "--path", &text(&skills)],
    ));
    assert!(
        ok,
        "指向 Cowork 插件技能目录时应添加成功：\n{stdout}{stderr}"
    );

    let presets = cli_presets(&sb.root);
    let cowork = preset(&presets, "claudeCowork");
    assert_eq!(cowork["status"], "added", "{presets:#?}");
    assert_eq!(cowork["inMainList"], json!(true));
    assert_eq!(cowork["skillsPath"], json!(text(&skills)));
}
// ===== S4：追加到 src-tauri/tests/harness_presets.rs 末尾（use 里补 std::collections::BTreeMap） =====

/// 递归记录路径下每个条目：目录记修改时间，文件记修改时间与内容；不存在的路径不记录。
fn snapshot(roots: &[PathBuf]) -> BTreeMap<String, String> {
    fn walk(path: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        let modified = meta.modified().ok();
        if meta.is_dir() {
            out.insert(text(path), format!("dir {modified:?}"));
            for entry in fs::read_dir(path).unwrap() {
                walk(&entry.unwrap().path(), out);
            }
        } else {
            let content = fs::read(path).unwrap_or_default();
            out.insert(text(path), format!("file {modified:?} {content:?}"));
        }
    }
    let mut out = BTreeMap::new();
    for root in roots {
        walk(root, &mut out);
    }
    out
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn detection_is_read_only_and_creates_nothing_in_harness_dirs() {
    let sb = sandbox();
    let expected: Vec<(&str, PathBuf)> = PRESETS
        .iter()
        .map(|kind| (*kind, synthesize(&sb.home, kind).0))
        .collect();
    let harness_roots = vec![
        sb.home.join(".codex"),
        sb.home.join(".claude"),
        sb.home.join(".claude.json"),
        sb.home.join(".cursor"),
        sb.home.join(".trae"),
        sb.home.join(".config").join("opencode"),
        sb.home.join(".opencode.json"),
        app_data(&sb.home).join("Claude"),
        app_data(&sb.home).join("Trae"),
        app_data(&sb.home).join("CherryStudio"),
        local_data(&sb.home).join("Claude-3p"),
    ];
    let before = snapshot(&harness_roots);

    cli_presets(&sb.root);
    for args in [
        &["harness-presets"][..],
        &["list-agents"][..],
        &["list-skills"][..],
    ] {
        let (ok, stdout, stderr) = cli(&sb.root, args);
        assert!(ok, "CLI {args:?} 失败：\n{stdout}{stderr}");
    }
    mcp_tools(
        &sb.root,
        &[
            ("list_harness_presets", json!({})),
            ("list_agents", json!({})),
            ("list_skills", json!({})),
        ],
    );

    let after = snapshot(&harness_roots);
    assert_eq!(
        before, after,
        "识别过程不得在 Harness 目录中创建或修改任何内容"
    );
    // 这几种要先有技能目录才算识别到，夹具里本来就有。
    let present = ["claudeCowork", "orcaBots", "hermes", "kiro"];
    for (kind, skills) in expected.iter().filter(|(kind, _)| !present.contains(kind)) {
        assert!(
            !skills.exists(),
            "识别不得创建 {kind} 的技能目录 {}",
            skills.display()
        );
    }
}
// ===== S5：追加到 src-tauri/tests/harness_presets.rs 末尾 =====

/// 测试结束（包括断言失败）时恢复目录权限，保证临时目录可以清理。
#[cfg(unix)]
struct RestorePermissions(PathBuf);

#[cfg(unix)]
impl Drop for RestorePermissions {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn unreadable_preset_dir_marks_only_that_preset_abnormal() {
    use std::os::unix::fs::PermissionsExt;

    let sb = sandbox();
    let expected: Vec<(&str, PathBuf)> = PRESETS
        .iter()
        .map(|kind| (*kind, synthesize(&sb.home, kind).0))
        .collect();
    let cursor = sb.home.join(".cursor");
    fs::set_permissions(&cursor, fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = RestorePermissions(cursor.clone());
    if fs::read_dir(&cursor).is_ok() {
        eprintln!("当前用户可以绕过目录权限，无法构造不可读目录，跳过");
        return;
    }

    let presets = cli_presets(&sb.root);
    let abnormal = preset(&presets, "cursor");
    assert_eq!(abnormal["status"], "unreadable", "{presets:#?}");
    assert_eq!(
        abnormal["inMainList"],
        json!(true),
        "异常项留在主列表并标记"
    );
    assert!(
        abnormal["message"]
            .as_str()
            .is_some_and(|m| m.contains(&text(&cursor))),
        "异常原因应指出不可读的目录：{abnormal:#?}"
    );
    for (kind, skills) in expected.iter().filter(|(kind, _)| *kind != "cursor") {
        let found = preset(&presets, kind);
        assert_eq!(
            found["status"], "detected",
            "{kind} 不应受影响：{presets:#?}"
        );
        assert_eq!(found["skillsPath"], json!(text(skills)), "{kind}");
    }

    let (ok, human, stderr) = cli(&sb.root, &["harness-presets"]);
    assert!(ok, "CLI harness-presets 失败：\n{human}{stderr}");
    assert!(human.contains("异常"), "CLI 应标出异常项：\n{human}");

    let (mcp_presets, agents) = mcp_presets_and_agents(&sb.root);
    assert_eq!(mcp_presets, presets, "MCP 与 CLI 列出的预设不一致");
    let agent_types: BTreeSet<String> = agents
        .iter()
        .filter(|a| a["isHub"] != json!(true))
        .map(|a| a["type"].as_str().unwrap_or_default().to_string())
        .collect();
    let others: Vec<&str> = PRESETS.iter().copied().filter(|k| *k != "cursor").collect();
    assert_eq!(
        agent_types,
        set(&others),
        "其他 7 个预设照常进入 list_agents，异常的 Cursor 不作为可用目标：{agents:#?}"
    );
}
// ===== S6：追加到 src-tauri/tests/harness_presets.rs 末尾 =====

/// 递归读取目录下全部文件内容（按字节转成文本，二进制内容也照样搜索）。
fn all_file_contents(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let content = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                out.push((path, content));
            }
        }
    }
    out
}

#[cfg(any(windows, target_os = "macos"))]
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[cfg(any(windows, target_os = "macos"))]
fn synced_plaintext_corpus(root: &Path) -> Vec<u8> {
    let mut corpus = Vec::new();
    for path in files_under(root) {
        let bytes = fs::read(&path).unwrap();
        if path.extension().is_some_and(|extension| extension == "zip") {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            for index in 0..archive.len() {
                use std::io::Read as _;
                let mut file = archive.by_index(index).unwrap();
                let mut content = Vec::new();
                file.read_to_end(&mut content).unwrap();
                corpus.extend_from_slice(&content);
                corpus.push(0);
            }
        } else {
            corpus.extend_from_slice(&bytes);
            corpus.push(0);
        }
    }
    corpus
}

#[cfg(any(windows, target_os = "macos"))]
fn corpus_contains(corpus: &[u8], needle: &str) -> bool {
    !needle.is_empty()
        && corpus
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn harness_settings_never_enter_sync_content() {
    let sb = sandbox();
    let folder = sb.root.join("sync-folder");
    let expected: Vec<(&str, PathBuf, Option<PathBuf>)> = PRESETS
        .iter()
        .map(|kind| {
            let (skills, mcp) = synthesize(&sb.home, kind);
            (*kind, skills, mcp)
        })
        .collect();
    // 一个手动添加、带 adapterConfig 的 Harness（Cowork 插件不在默认位置）。
    let plugin = sb.home.join("cowork-sessions").join("plugin-manual");
    fs::create_dir_all(plugin.join("skills")).unwrap();
    write_file(&plugin.join("manifest.json"), "{\"skills\":[]}\n");
    write_file(&plugin.join(".claude-plugin").join("plugin.json"), "{}\n");
    let (ok, stdout, stderr) = confirm::write(|| cli(
        &sb.root,
        &[
            "add-agent",
            "claudeCowork",
            "--path",
            &text(&plugin.join("skills")),
        ],
    ));
    assert!(ok, "CLI add-agent claudeCowork 失败：\n{stdout}{stderr}");
    // 中枢里放一个合成技能，验证旧版后台同步不会上传它。
    write_file(
        &sb.root.join("hub").join("sync-sentinel").join("SKILL.md"),
        "---\nname: sync-sentinel\ndescription: 合成哨兵\n---\n",
    );
    // 本地目录同步（不联网、不用任何远端凭据），不加密以便检查明文内容。
    let state_path = sb.root.join("data").join("state.json");
    let mut state: Value = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
    state["syncConfig"] = json!({
        "enabled": true,
        "endpoint": format!("local://{}", folder.display()),
        "bucket": "skills",
        "region": "us-east-1",
        "pathStyle": true,
        "accessKeyId": "",
        "pollSecs": 3600,
        "encrypt": false,
    });
    fs::write(&state_path, serde_json::to_string_pretty(&state).unwrap()).unwrap();

    let presets = cli_presets(&sb.root);
    let agent_ids: Vec<String> = presets
        .iter()
        .flat_map(|p| p["agentIds"].as_array().cloned().unwrap_or_default())
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect();
    assert!(
        agent_ids.len() > PRESETS.len(),
        "应有识别到的全部预设和 1 个手动添加的 Cowork：{presets:#?}"
    );
    let mut forbidden: Vec<String> = vec![
        text(&sb.home),
        text(&plugin),
        "skillsPath".into(),
        "adapterConfig".into(),
        "pluginRoot".into(),
        "manifestPath".into(),
        "mcpConfigPath".into(),
        "inMainList".into(),
        "notDetected".into(),
    ];
    for (_, skills, mcp) in &expected {
        forbidden.push(text(skills));
        forbidden.extend(mcp.iter().map(|p| text(p)));
    }
    forbidden.extend(agent_ids);
    // JSON 中的路径会转义反斜杠（Windows），一并检查转义后的形式。
    let escaped: Vec<String> = forbidden
        .iter()
        .map(|needle| {
            serde_json::to_string(needle)
                .unwrap()
                .trim_matches('"')
                .to_string()
        })
        .collect();
    forbidden.extend(escaped);

    // 负责人决定：资源库初始化后旧版同步停用（#3、#26）
    let responses = mcp_tools_raw(&sb.root, &[("sync_skills", json!({}))]);
    let response = &responses[0];
    assert!(
        response.get("error").is_none(),
        "sync_skills 拒绝应是工具 result，不应是 JSON-RPC error：{response}"
    );
    assert_eq!(
        response["result"]["isError"],
        json!(true),
        "资源库初始化后 sync_skills 应返回 isError=true：{response}"
    );
    let response_text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        response_text.contains("旧版同步已停用"),
        "工具文本应说明旧版同步已停用：{response_text}"
    );
    assert!(
        !folder.exists(),
        "被拒绝的旧版 sync_skills 不得创建旧版同步目录"
    );
    assert!(
        all_file_contents(&folder).is_empty(),
        "旧版同步目录不得有任何文件"
    );

    let bucket = "harness-presets-sync";
    let access_key = "HPPRESETAKTESTXX";
    let secret_key = "hp-preset-test-secret-do-not-use";
    let s3 = LocalS3::start(
        &sb.root.join("s3"),
        &[bucket],
        &[(access_key, secret_key)],
        Policy::default(),
    );
    let endpoint = s3.endpoint.clone();
    let (ok, stdout, stderr) = confirm::write(|| cli_with_env(
        &sb.root,
        &[
            "library-sync-config",
            "--endpoint",
            &endpoint,
            "--bucket",
            bucket,
            "--access-key-id-env",
            "HP_AK",
            "--secret-access-key-env",
            "HP_SK",
            "--encrypt",
            "off",
            "--json",
        ],
        &[("HP_AK", access_key), ("HP_SK", secret_key)],
    ));
    assert!(ok, "library-sync-config 失败：\n{stdout}{stderr}");

    let source = sb.root.join("inbox/sync-sentinel");
    write_file(
        &source.join("SKILL.md"),
        "---\nname: sync-sentinel\ndescription: 合成哨兵\nversion: \"1.0.0\"\n---\n",
    );
    let source_arg = text(&source);
    let (ok, stdout, stderr) = confirm::write(|| cli(&sb.root, &["library-add", &source_arg]));
    assert!(ok, "library-add sync-sentinel 失败：\n{stdout}{stderr}");
    let (ok, stdout, stderr) = cli(&sb.root, &["library-sync", "--json"]);
    assert!(ok, "library-sync 失败：\n{stdout}{stderr}");

    let corpus = synced_plaintext_corpus(&s3.bucket_dir(bucket).join("skills-manager-v2"));
    assert!(
        corpus_contains(&corpus, "sync-sentinel"),
        "正控：新版同步明文语料应包含 sync-sentinel"
    );
    for needle in &forbidden {
        assert!(
            !corpus_contains(&corpus, needle),
            "新版同步明文语料不得含有本机 Harness 设置 {needle:?}"
        );
    }
}
