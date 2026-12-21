//! 工单 #25「MCP 分发与配置保护」验收测试：只通过真实程序的 CLI（T2）、stdio MCP（T3）
//! 与真实 Codex / Claude Code（T4，产品 sandbox 内只读列出）验收。
//!
//! 每个测试新建带隔离标记的根目录，Harness 配置都在隔离用户目录里合成；需要「对端同步来的
//! 服务」时用进程内回环 S3（127.0.0.1）。密钥一律是明显虚构的值，子进程 PATH 不含真实 Harness。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/native_path.rs"]
mod native_path;

use local_s3::{LocalS3, Policy};
use native_path::native;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM22TEST";
const SECRET_KEY: &str = "fake-secret-sm22-do-not-use";

fn token(prefix: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", prefix, &id[..12])
}

fn isolated_instance(root: &Path, name: &str) -> PathBuf {
    let iso = root.join(name);
    for dir in [
        "home",
        "data",
        "hub",
        "tmp",
        "secrets",
        "home/.config",
        "home/.local/share",
        "home/.cache",
        "data/webview",
    ] {
        fs::create_dir_all(iso.join(dir)).unwrap();
    }
    if cfg!(windows) {
        fs::create_dir_all(iso.join("home/AppData/Roaming")).unwrap();
        fs::create_dir_all(iso.join("home/AppData/Local")).unwrap();
    }
    fs::write(iso.join(MARKER), "").unwrap();
    iso
}

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SM22_AK")
        .env_remove("SM22_SK");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：\nstdout:\n{}\nstderr:\n{}",
        stdout_text(output),
        stderr_text(output)
    );
    serde_json::from_str(stdout_text(output).trim()).unwrap_or_else(|error| {
        panic!("{label} stdout 应为 JSON：{error}\n{}", stdout_text(output))
    })
}

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// 全新安装（没有旧版数据）时，第一次运行资源库命令自动初始化空资源库。
fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
    assert!(iso.join("data/library").is_dir(), "资源库应已初始化");
}

fn configure_sync(iso: &Path, endpoint: &str, bucket: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                bucket,
                "--access-key-id-env",
                "SM22_AK",
                "--secret-access-key-env",
                "SM22_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("SM22_AK", ACCESS_KEY), ("SM22_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn sync(iso: &Path, label: &str) -> Value {
    json_stdout(&run(&["library-sync", "--json"], iso), label)
}

/// 两个隔离实例连同一个回环 S3 桶；返回 (s3, A, B)。
fn synced_pair(temp: &Path) -> (LocalS3, PathBuf, PathBuf) {
    let s3 = LocalS3::start(
        &temp.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp, "iso-a");
    let iso_b = isolated_instance(temp, "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b)
}

fn add_library_mcp(iso: &Path, config: &Value) {
    let text = config.to_string();
    let output = confirm::write(|| run(&["add-library-mcp", "--config", &text, "--json"], iso));
    json_stdout(&output, "add-library-mcp");
}

fn library_mcp(iso: &Path, name: &str) -> Value {
    let list = json_stdout(
        &run(&["list-library-mcp", "--json"], iso),
        "list-library-mcp",
    );
    list.as_array()
        .expect("list-library-mcp 应为数组")
        .iter()
        .find(|server| server["name"] == name)
        .unwrap_or_else(|| panic!("资源库应有 MCP 服务 {name}：{list}"))
        .clone()
}

/// MCP 分发命令：参数原样传入，末尾加 --json。
fn distribute(iso: &Path, args: &[&str]) -> Output {
    let mut all = vec!["library-mcp-distribute".to_string()];
    all.extend(args.iter().map(|arg| arg.to_string()));
    all.push("--json".to_string());
    run_owned(&all, iso)
}

fn preview(iso: &Path, args: &[&str]) -> Value {
    let value = json_stdout(&distribute(iso, args), "library-mcp-distribute 预览");
    assert_eq!(
        value["executed"], false,
        "不带 --preview-id 只出预览：{value}"
    );
    assert!(
        value["previewId"].as_str().is_some_and(|id| !id.is_empty()),
        "预览应有 previewId：{value}"
    );
    value
}

/// 用同样的参数加 --preview-id（以及额外参数）确认。
fn confirm(iso: &Path, args: &[&str], preview: &Value, extra: &[&str]) -> Value {
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let mut all: Vec<&str> = args.to_vec();
    all.push("--preview-id");
    all.push(&preview_id);
    all.extend_from_slice(extra);
    let value = json_stdout(
        &confirm::write(|| distribute(iso, &all)),
        "library-mcp-distribute 确认",
    );
    assert_eq!(value["executed"], true, "确认后应执行：{value}");
    value
}

fn item<'a>(value: &'a Value, id: &str) -> &'a Value {
    value["items"]
        .as_array()
        .unwrap_or_else(|| panic!("应有 items：{value}"))
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("应有项 {id}：{value}"))
}

fn read_toml(path: &Path) -> toml::Value {
    toml::from_str(&fs::read_to_string(path).unwrap())
        .unwrap_or_else(|error| panic!("{} 应为合法 TOML：{error}", path.display()))
}

const CODEX_USER_CONFIG: &str = r#"# 用户手写的 Codex 配置（合成，测试用）
model = "o3" # 行尾注释：默认模型

[profiles.fast]
# 小节内注释
model = "o4-mini"

# 用户自己的 MCP 服务，不归 Skills Manager 管理
[mcp_servers.mine]
command = "my-own-mcp"
args = ["--port", "7001"]
"#;

/// TDD 入口：隔离 Codex 配置里有无关条目与注释；写入两个 MCP 服务，其中一个缺密钥。
/// 无关条目与注释保留，缺密钥的项暂停为「待补填」，另一项写入。
#[test]
fn codex_write_keeps_unrelated_entries_pauses_missing_secret_and_writes_the_other() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = synced_pair(temp.path());

    // A 添加带密钥的 beta，同步到 B：B 只有占位符，缺密钥。
    let beta_secret = token("FAKE-sm22-beta-key");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {"beta": {
            "command": "npx",
            "args": ["-y", "beta-mcp"],
            "env": {"BETA_API_KEY": beta_secret}
        }}}),
    );
    sync(&iso_a, "A 同步");
    sync(&iso_b, "B 同步");
    let beta_b = library_mcp(&iso_b, "beta");
    assert_eq!(beta_b["missingSecrets"], json!(["env.BETA_API_KEY"]));
    assert_eq!(beta_b["writable"], false);

    // B 本机添加不含密钥的 alpha。
    add_library_mcp(
        &iso_b,
        &json!({"mcpServers": {"alpha": {
            "command": "npx",
            "args": ["-y", "alpha-mcp"],
            "env": {"LOG_LEVEL": "info"}
        }}}),
    );

    let codex_config = native(iso_b.join("home/.codex/config.toml"));
    write_file(&codex_config, CODEX_USER_CONFIG);

    let args = ["--target", "alpha=codex", "--target", "beta=codex"];
    let planned = preview(&iso_b, &args);
    assert_eq!(
        fs::read_to_string(&codex_config).unwrap(),
        CODEX_USER_CONFIG,
        "预览不得改动 Codex 配置"
    );
    let alpha = item(&planned, "alpha@codex");
    assert_eq!(alpha["status"], "ready", "alpha 可写入：{alpha}");
    assert_eq!(alpha["action"], "install");
    assert_eq!(alpha["defaultSelected"], true);
    let beta = item(&planned, "beta@codex");
    assert_eq!(beta["status"], "pendingFill", "beta 缺密钥应待补填：{beta}");
    assert_eq!(beta["selectable"], false);
    assert_eq!(beta["defaultSelected"], false);
    assert_eq!(beta["missingSecrets"], json!(["env.BETA_API_KEY"]));
    assert!(
        beta["reason"]
            .as_str()
            .is_some_and(|r| r.contains("待补填")),
        "beta 的原因应写明待补填：{beta}"
    );

    let done = confirm(&iso_b, &args, &planned, &[]);
    assert_eq!(item(&done, "alpha@codex")["result"], "succeeded", "{done}");
    assert_eq!(item(&done, "beta@codex")["result"], "skipped", "{done}");

    let written = fs::read_to_string(&codex_config).unwrap();
    for line in CODEX_USER_CONFIG.lines() {
        assert!(
            written.lines().any(|candidate| candidate == line),
            "原有行应保留：{line:?}\n写入后：\n{written}"
        );
    }
    let parsed = read_toml(&codex_config);
    assert_eq!(parsed["model"].as_str(), Some("o3"));
    assert_eq!(
        parsed["profiles"]["fast"]["model"].as_str(),
        Some("o4-mini")
    );
    assert_eq!(
        parsed["mcp_servers"]["mine"]["command"].as_str(),
        Some("my-own-mcp")
    );
    let alpha_entry = &parsed["mcp_servers"]["alpha"];
    assert_eq!(alpha_entry["command"].as_str(), Some("npx"));
    assert_eq!(
        alpha_entry["args"],
        toml::Value::Array(vec!["-y".into(), "alpha-mcp".into()])
    );
    assert_eq!(alpha_entry["env"]["LOG_LEVEL"].as_str(), Some("info"));
    assert!(
        parsed["mcp_servers"].get("beta").is_none(),
        "待补填的 beta 不得写入：\n{written}"
    );
    assert!(!written.contains(&beta_secret));
}

fn single_instance(temp: &Path) -> PathBuf {
    let iso = isolated_instance(temp, "iso");
    initialize_library(&iso);
    iso
}

fn add_agent(iso: &Path, args: &[&str]) {
    let mut all = vec!["add-agent"];
    all.extend_from_slice(args);
    let output = confirm::write(|| run(&all, iso));
    assert!(
        output.status.success(),
        "add-agent {args:?} 失败：\n{}{}",
        stdout_text(&output),
        stderr_text(&output)
    );
}

fn custom_agent_target(iso: &Path, name: &str) -> String {
    let agents = json_stdout(&run(&["list-agents", "--json"], iso), "list-agents");
    let id = agents
        .as_array()
        .expect("list-agents 应为数组")
        .iter()
        .find(|agent| agent["name"] == name)
        .unwrap_or_else(|| panic!("应有自定义 Harness {name}：{agents}"))["id"]
        .as_str()
        .unwrap()
        .to_string();
    format!("custom:{id}")
}

/// 平台的应用配置目录（隔离用户目录下）：Trae 的 mcp.json 在其中的 Trae/User 下。
fn app_config_dir(iso: &Path) -> PathBuf {
    let home = iso.join("home");
    if cfg!(windows) {
        home.join("AppData/Roaming")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    }
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap())
        .unwrap_or_else(|error| panic!("{} 应为合法 JSON：{error}", path.display()))
}

fn assert_no_secret_in(output: &Output, secrets: &[&str], label: &str) {
    let all = format!("{}{}", stdout_text(output), stderr_text(output));
    for secret in secrets {
        assert!(!all.contains(secret), "{label} 输出不得包含真实密钥");
    }
}

/// 每个服务各自选择目标 Harness，并按各 Harness 的真实格式写入：
/// Claude Code、OpenCode、Trae、填写了 MCP 格式的自定义 Harness（generic 与 codex 两种格式）。
#[test]
fn each_server_chooses_its_own_targets_and_is_written_in_each_real_format() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let home = iso.join("home");

    let files_token = token("FAKE-sm22-files-token");
    let search_token = token("FAKE-sm22-search-token");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "files": {
                "command": "npx",
                "args": ["-y", "files-mcp"],
                "env": {"FILES_TOKEN": files_token, "LOG_LEVEL": "debug"}
            },
            "search": {
                "type": "http",
                "url": "https://mcp.example.invalid/mcp",
                "headers": {"Authorization": format!("Bearer {search_token}")}
            },
            "events": {"type": "sse", "url": "https://events.example.invalid/sse"}
        }}),
    );

    let claude_config = home.join(".claude.json");
    write_file(
        &claude_config,
        "{\n  \"numStartups\": 3,\n  \"mcpServers\": {}\n}\n",
    );
    let opencode_config = native(home.join(".config/opencode/opencode.json"));
    write_file(
        &opencode_config,
        "{\n  \"$schema\": \"https://opencode.ai/config.json\",\n  \"theme\": \"system\"\n}\n",
    );
    let trae_config = native(app_config_dir(&iso).join("Trae/User/mcp.json"));
    write_file(&trae_config, "{\n  \"mcpServers\": {}\n}\n");
    let generic_config = native(home.join("tools/generic/mcp.json"));
    write_file(&generic_config, "{}\n");
    let toml_config = native(home.join("tools/tomltool/config.toml"));
    write_file(&toml_config, "# 自定义 TOML 工具\n");
    fs::create_dir_all(home.join(".codex")).unwrap();

    add_agent(&iso, &["claudeCode"]);
    add_agent(&iso, &["opencode"]);
    add_agent(&iso, &["trae"]);
    add_agent(&iso, &["codex"]);
    let generic_skills = native(home.join("tools/generic/skills"));
    let toml_skills = native(home.join("tools/tomltool/skills"));
    fs::create_dir_all(&generic_skills).unwrap();
    fs::create_dir_all(&toml_skills).unwrap();
    add_agent(
        &iso,
        &[
            "custom",
            "--name",
            "GenericTool",
            "--path",
            generic_skills.to_str().unwrap(),
            "--mcp-config",
            generic_config.to_str().unwrap(),
            "--mcp-format",
            "generic",
        ],
    );
    add_agent(
        &iso,
        &[
            "custom",
            "--name",
            "TomlTool",
            "--path",
            toml_skills.to_str().unwrap(),
            "--mcp-config",
            toml_config.to_str().unwrap(),
            "--mcp-format",
            "codex",
        ],
    );
    let generic = custom_agent_target(&iso, "GenericTool");
    let tomltool = custom_agent_target(&iso, "TomlTool");

    let pairs = [
        "files=claudeCode".to_string(),
        "files=opencode".to_string(),
        "files=trae".to_string(),
        format!("files={generic}"),
        "search=claudeCode".to_string(),
        "search=opencode".to_string(),
        "search=trae".to_string(),
        format!("search={tomltool}"),
        "events=claudeCode".to_string(),
        "events=opencode".to_string(),
        "events=trae".to_string(),
        "events=codex".to_string(),
    ];
    let mut args: Vec<&str> = Vec::new();
    for pair in &pairs {
        args.push("--target");
        args.push(pair);
    }
    let preview_output = distribute(&iso, &args);
    assert_no_secret_in(&preview_output, &[&files_token, &search_token], "预览");
    let planned = json_stdout(&preview_output, "预览");
    let ids: Vec<&str> = planned["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids.len(),
        pairs.len(),
        "只为请求的服务与目标生成项：{ids:?}"
    );
    assert!(!ids.contains(&"files@codex") && !ids.contains(&"search@codex"));
    let events_codex = item(&planned, "events@codex");
    assert_eq!(events_codex["status"], "blocked", "{events_codex}");
    assert!(
        events_codex["reason"]
            .as_str()
            .is_some_and(|r| r.contains("SSE")),
        "Codex 不支持 SSE：{events_codex}"
    );
    for pair in pairs.iter().filter(|pair| pair.as_str() != "events=codex") {
        let (server, target) = pair.split_once('=').unwrap();
        let entry = item(&planned, &format!("{server}@{target}"));
        assert_eq!(entry["status"], "ready", "{entry}");
        assert_eq!(entry["defaultSelected"], true, "{entry}");
    }
    assert_eq!(
        item(&planned, "files@claudeCode")["configPath"],
        claude_config.to_string_lossy().as_ref()
    );
    assert_eq!(
        item(&planned, "files@opencode")["configPath"],
        opencode_config.to_string_lossy().as_ref()
    );
    assert_eq!(
        item(&planned, "files@trae")["configPath"],
        trae_config.to_string_lossy().as_ref()
    );

    let preview_id = planned["previewId"].as_str().unwrap().to_string();
    let mut confirm_args = args.clone();
    confirm_args.push("--preview-id");
    confirm_args.push(&preview_id);
    let confirm_output = confirm::write(|| distribute(&iso, &confirm_args));
    assert_no_secret_in(&confirm_output, &[&files_token, &search_token], "确认");
    let done = json_stdout(&confirm_output, "确认");
    assert_eq!(done["summary"]["succeeded"], 11, "{done}");
    assert_eq!(item(&done, "events@codex")["result"], "skipped");

    let files_env = json!({"FILES_TOKEN": files_token, "LOG_LEVEL": "debug"});
    let search_headers = json!({"Authorization": format!("Bearer {search_token}")});

    let claude = read_json(&claude_config);
    assert_eq!(claude["numStartups"], 3);
    assert_eq!(
        claude["mcpServers"]["files"],
        json!({"type": "stdio", "command": "npx", "args": ["-y", "files-mcp"], "env": files_env})
    );
    assert_eq!(
        claude["mcpServers"]["search"],
        json!({"type": "http", "url": "https://mcp.example.invalid/mcp", "headers": search_headers})
    );
    assert_eq!(
        claude["mcpServers"]["events"],
        json!({"type": "sse", "url": "https://events.example.invalid/sse"})
    );

    let opencode = read_json(&opencode_config);
    assert_eq!(opencode["$schema"], "https://opencode.ai/config.json");
    assert_eq!(opencode["theme"], "system");
    assert_eq!(
        opencode["mcp"]["files"],
        json!({"type": "local", "command": ["npx", "-y", "files-mcp"], "environment": files_env, "enabled": true})
    );
    assert_eq!(
        opencode["mcp"]["search"],
        json!({"type": "remote", "url": "https://mcp.example.invalid/mcp", "headers": search_headers, "enabled": true})
    );
    assert_eq!(
        opencode["mcp"]["events"],
        json!({"type": "remote", "url": "https://events.example.invalid/sse", "enabled": true})
    );

    let trae = read_json(&trae_config);
    assert_eq!(
        trae["mcpServers"]["files"],
        json!({"command": "npx", "args": ["-y", "files-mcp"], "env": files_env})
    );
    assert_eq!(
        trae["mcpServers"]["search"],
        json!({"url": "https://mcp.example.invalid/mcp", "headers": search_headers})
    );
    assert_eq!(
        trae["mcpServers"]["events"],
        json!({"url": "https://events.example.invalid/sse"})
    );

    let generic_json = read_json(&generic_config);
    assert_eq!(
        generic_json["mcpServers"]["files"],
        json!({"type": "stdio", "command": "npx", "args": ["-y", "files-mcp"], "env": files_env})
    );

    let toml_parsed = read_toml(&toml_config);
    let search_toml = &toml_parsed["mcp_servers"]["search"];
    assert_eq!(
        search_toml["url"].as_str(),
        Some("https://mcp.example.invalid/mcp")
    );
    assert_eq!(
        search_toml["http_headers"]["Authorization"].as_str(),
        Some(format!("Bearer {search_token}").as_str())
    );
    assert!(fs::read_to_string(&toml_config)
        .unwrap()
        .starts_with("# 自定义 TOML 工具\n"));
    assert!(
        !home.join(".codex/config.toml").exists(),
        "被阻止的 events@codex 不得创建 Codex 配置"
    );
}

/// 写入后的文件必须等于「原文件在某一处插入一段文本」：原有字节（条目、注释、顺序、缩进、换行）
/// 一个不改。返回插入的文本。
fn single_insertion(original: &str, written: &str, label: &str) -> String {
    let o = original.as_bytes();
    let w = written.as_bytes();
    assert!(w.len() >= o.len(), "{label}：写入后不应变短\n{written}");
    let prefix = o.iter().zip(w).take_while(|(a, b)| a == b).count();
    let max_suffix = o.len() - prefix;
    let suffix = o
        .iter()
        .rev()
        .zip(w.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    assert_eq!(
        prefix + suffix,
        o.len(),
        "{label}：原内容必须逐字节保留，只允许一处插入\n原文件：\n{original}\n写入后：\n{written}"
    );
    String::from_utf8(w[prefix..w.len() - suffix].to_vec()).unwrap()
}

const CLAUDE_USER_JSON: &str = "{\n  \"numStartups\": 7,\n  \"zetaSetting\": true,\n  \"mcpServers\": {\n    \"mine\": {\n      \"type\": \"stdio\",\n      \"command\": \"my-own-mcp\",\n      \"args\": []\n    }\n  },\n  \"alphaSetting\": \"keep-order\"\n}\n";

const OPENCODE_USER_JSONC: &str = "{\r\n\t// 用户注释：主题\r\n\t\"theme\": \"system\",\r\n\t\"mcp\": {\r\n\t\t/* 用户自己的服务 */\r\n\t\t\"mine\": {\r\n\t\t\t\"type\": \"local\",\r\n\t\t\t\"command\": [\"my-own-mcp\"],\r\n\t\t\t\"enabled\": true\r\n\t\t},\r\n\t},\r\n\t\"autoupdate\": false\r\n}\r\n";

const TRAE_USER_JSON: &str = "{\"zeta\":1,\"mcpServers\":{\"mine\":{\"url\":\"https://mine.example.invalid/mcp\"}},\"alpha\":2}";

const CODEX_USER_TOML: &str = "# 顶部注释\nmodel = \"o3\"\n\n[mcp_servers.mine]\n# 用户服务内的注释\ncommand = \"my-own-mcp\"\n\n[profiles.late]\nmodel = \"o4-mini\" # 行尾注释\n";

/// 写入与更新都只动本程序的条目：无关条目、注释、顺序、缩进与换行风格逐字节不变，结果仍是合法配置。
#[test]
fn writes_and_updates_leave_unrelated_bytes_comments_order_and_style_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let home = iso.join("home");

    let files_v1 = json!({"mcpServers": {"files": {
        "command": "npx",
        "args": ["-y", "files-mcp@1"],
        "env": {"LOG_LEVEL": "info"}
    }}});
    add_library_mcp(&iso, &files_v1);

    let claude_config = home.join(".claude.json");
    write_file(&claude_config, CLAUDE_USER_JSON);
    let opencode_config = native(home.join(".config/opencode/opencode.jsonc"));
    write_file(&opencode_config, OPENCODE_USER_JSONC);
    let trae_config = native(app_config_dir(&iso).join("Trae/User/mcp.json"));
    write_file(&trae_config, TRAE_USER_JSON);
    let codex_config = native(home.join(".codex/config.toml"));
    write_file(&codex_config, CODEX_USER_TOML);
    for agent in ["claudeCode", "opencode", "trae", "codex"] {
        add_agent(&iso, &[agent]);
    }

    let args = [
        "--target",
        "files=claudeCode",
        "--target",
        "files=opencode",
        "--target",
        "files=trae",
        "--target",
        "files=codex",
    ];
    let planned = preview(&iso, &args);
    assert_eq!(
        item(&planned, "files@opencode")["configPath"],
        opencode_config.to_string_lossy().as_ref()
    );
    let done = confirm(&iso, &args, &planned, &[]);
    assert_eq!(done["summary"]["succeeded"], 4, "{done}");

    let check = |path: &Path, original: &str, label: &str, needle: &str| -> String {
        let written = fs::read_to_string(path).unwrap();
        let inserted = single_insertion(original, &written, label);
        assert!(
            inserted.contains(needle),
            "{label}：插入的文本应是 files 条目：{inserted:?}"
        );
        assert!(
            !inserted.contains("mine") && !inserted.contains("theme"),
            "{label}：插入的文本只能有本程序的条目：{inserted:?}"
        );
        inserted
    };

    let claude_inserted = check(
        &claude_config,
        CLAUDE_USER_JSON,
        "Claude Code",
        "files-mcp@1",
    );
    assert!(!claude_inserted.contains('\t') && !claude_inserted.contains('\r'));
    assert!(
        fs::read_to_string(&claude_config)
            .unwrap()
            .contains("\n    \"files\": {\n      \"type\": \"stdio\""),
        "Claude Code 条目应沿用两空格缩进：{claude_inserted:?}"
    );
    let claude = read_json(&claude_config);
    assert_eq!(claude["mcpServers"]["mine"]["command"], "my-own-mcp");

    let opencode_inserted = check(
        &opencode_config,
        OPENCODE_USER_JSONC,
        "OpenCode",
        "files-mcp@1",
    );
    assert!(
        fs::read_to_string(&opencode_config)
            .unwrap()
            .contains("\r\n\t\t\"files\": {\r\n\t\t\t\"type\": \"local\""),
        "OpenCode 条目应沿用制表符缩进与 CRLF：{opencode_inserted:?}"
    );
    assert!(
        !opencode_inserted.replace("\r\n", "").contains('\n'),
        "OpenCode 插入的文本不得混入 LF 换行：{opencode_inserted:?}"
    );

    let trae_inserted = check(&trae_config, TRAE_USER_JSON, "Trae", "files-mcp@1");
    assert!(
        !trae_inserted.contains('\n'),
        "Trae 单行文件应保持单行：{trae_inserted:?}"
    );
    let trae = read_json(&trae_config);
    assert_eq!(trae["zeta"], 1);
    assert_eq!(trae["alpha"], 2);
    assert_eq!(
        trae["mcpServers"]["files"]["args"],
        json!(["-y", "files-mcp@1"])
    );

    check(&codex_config, CODEX_USER_TOML, "Codex", "files-mcp@1");
    assert_eq!(
        read_toml(&codex_config)["mcp_servers"]["files"]["args"],
        toml::Value::Array(vec!["-y".into(), "files-mcp@1".into()])
    );

    // 资源库里的 files 改了参数：重新预览为更新，确认后只替换本程序的条目。
    let removed = confirm::write(|| run(&["remove-library-mcp", "files", "--json"], &iso));
    json_stdout(&removed, "remove-library-mcp");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"files": {
            "command": "npx",
            "args": ["-y", "files-mcp@2"],
            "env": {"LOG_LEVEL": "info"}
        }}}),
    );
    let planned = preview(&iso, &args);
    for target in ["claudeCode", "opencode", "trae", "codex"] {
        let entry = item(&planned, &format!("files@{target}"));
        assert_eq!(entry["action"], "update", "{entry}");
        assert_eq!(entry["status"], "ready", "{entry}");
    }
    let done = confirm(&iso, &args, &planned, &[]);
    assert_eq!(done["summary"]["succeeded"], 4, "{done}");
    for (path, original, label) in [
        (&claude_config, CLAUDE_USER_JSON, "Claude Code 更新"),
        (&opencode_config, OPENCODE_USER_JSONC, "OpenCode 更新"),
        (&trae_config, TRAE_USER_JSON, "Trae 更新"),
        (&codex_config, CODEX_USER_TOML, "Codex 更新"),
    ] {
        let inserted = check(path, original, label, "files-mcp@2");
        assert!(
            !inserted.contains("files-mcp@1"),
            "{label}：旧条目应被替换：{inserted:?}"
        );
    }

    // 再次预览：已是最新，不可勾选。
    let planned = preview(&iso, &args);
    for target in ["claudeCode", "opencode", "trae", "codex"] {
        let entry = item(&planned, &format!("files@{target}"));
        assert_eq!(entry["action"], "keep", "{entry}");
        assert_eq!(entry["status"], "unchanged", "{entry}");
        assert_eq!(entry["selectable"], false, "{entry}");
    }
}

fn files_containing(root: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file()
                && fs::read(&path).is_ok_and(|bytes| {
                    bytes
                        .windows(needle.len())
                        .any(|window| window == needle.as_bytes())
                })
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// 同步来的服务缺本机路径和密钥：预览显示「待补填」并暂停；用 library-mcp-fill 补填后
/// 旧预览编号失效，重新预览即可写入，真实值只出现在机密存储与 Harness 配置里。
#[test]
fn missing_local_path_and_secret_pause_until_filled_then_writing_continues() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = synced_pair(temp.path());

    let secret_a = token("FAKE-sm22-gamma-a");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {"gamma": {
            "command": iso_a.join("home/bin/gamma-server").to_string_lossy(),
            "args": ["--stdio"],
            "env": {"GAMMA_API_KEY": secret_a}
        }}}),
    );
    sync(&iso_a, "A 同步");
    sync(&iso_b, "B 同步");

    let claude_config = native(iso_b.join("home/.claude.json"));
    let claude_original = "{\n  \"numStartups\": 1\n}\n";
    write_file(&claude_config, claude_original);
    add_agent(&iso_b, &["claudeCode"]);

    let args = ["--target", "gamma=claudeCode"];
    let human = run(
        &["library-mcp-distribute", "--target", "gamma=claudeCode"],
        &iso_b,
    );
    assert!(human.status.success(), "{}", stderr_text(&human));
    assert!(
        stdout_text(&human).contains("待补填"),
        "人类输出应显示待补填：\n{}",
        stdout_text(&human)
    );
    let paused = preview(&iso_b, &args);
    let gamma = item(&paused, "gamma@claudeCode");
    assert_eq!(gamma["status"], "pendingFill", "{gamma}");
    assert_eq!(gamma["missingSecrets"], json!(["env.GAMMA_API_KEY"]));
    assert_eq!(gamma["missingLocalPaths"], json!(["command"]));
    assert_eq!(gamma["selectable"], false);
    let select_paused = distribute(
        &iso_b,
        &[
            "--target",
            "gamma=claudeCode",
            "--preview-id",
            paused["previewId"].as_str().unwrap(),
            "--select",
            "gamma@claudeCode",
        ],
    );
    assert!(!select_paused.status.success(), "待补填项不能勾选");
    assert_eq!(fs::read_to_string(&claude_config).unwrap(), claude_original);

    let secret_b = token("FAKE-sm22-gamma-b");
    let command_b = native(iso_b.join("home/opt/gamma-server-b"));
    let local_arg = format!("command={}", command_b.to_string_lossy());
    let filled = confirm::write(|| {
        run_with_env(
            &[
                "library-mcp-fill",
                "gamma",
                "--secret",
                "env.GAMMA_API_KEY=SM22_GAMMA_SECRET",
                "--local",
                &local_arg,
                "--json",
            ],
            &iso_b,
            &[("SM22_GAMMA_SECRET", secret_b.as_str())],
        )
    });
    assert_eq!(json_stdout(&filled, "library-mcp-fill")["writable"], true);

    let stale = distribute(
        &iso_b,
        &[
            "--target",
            "gamma=claudeCode",
            "--preview-id",
            paused["previewId"].as_str().unwrap(),
        ],
    );
    assert!(!stale.status.success(), "补填后旧预览编号应失效");
    assert!(
        stderr_text(&stale).contains("预览编号已失效"),
        "{}",
        stderr_text(&stale)
    );
    assert_eq!(fs::read_to_string(&claude_config).unwrap(), claude_original);

    let ready = preview(&iso_b, &args);
    let gamma = item(&ready, "gamma@claudeCode");
    assert_eq!(gamma["status"], "ready", "{gamma}");
    assert_eq!(gamma["defaultSelected"], true);
    let entry_text = gamma["entry"].as_str().unwrap_or_default();
    assert!(
        entry_text.contains("<secret:env.GAMMA_API_KEY>") && entry_text.contains("<local:command>"),
        "预览条目只显示占位符：{entry_text}"
    );
    let confirm_output = confirm::write(|| {
        distribute(
            &iso_b,
            &[
                "--target",
                "gamma=claudeCode",
                "--preview-id",
                ready["previewId"].as_str().unwrap(),
            ],
        )
    });
    assert_no_secret_in(&confirm_output, &[&secret_b], "确认");
    let done = json_stdout(&confirm_output, "确认");
    assert_eq!(
        item(&done, "gamma@claudeCode")["result"],
        "succeeded",
        "{done}"
    );

    let claude = read_json(&claude_config);
    assert_eq!(
        claude["mcpServers"]["gamma"],
        json!({
            "type": "stdio",
            "command": command_b.to_string_lossy(),
            "args": ["--stdio"],
            "env": {"GAMMA_API_KEY": secret_b}
        })
    );
    let holders: Vec<PathBuf> = files_containing(&iso_b, &secret_b)
        .into_iter()
        .map(|path| path.strip_prefix(&iso_b).unwrap().to_path_buf())
        .collect();
    assert_eq!(
        holders,
        vec![
            PathBuf::from("home/.claude.json"),
            PathBuf::from("secrets/secrets.json")
        ],
        "真实密钥只能在 Harness 配置与机密存储中"
    );
    assert!(
        files_containing(&iso_b, &secret_a).is_empty(),
        "A 的密钥不得到达 B"
    );
}

/// 移除本程序写入的 MCP 条目：预览中默认不勾选；不勾选时什么都不删；勾选后只删本程序的条目，
/// 文件回到写入前的字节；服务已从资源库删除也能移除；被外部改过的条目不移除。
#[test]
fn removing_written_servers_is_unchecked_by_default_and_restores_original_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let home = iso.join("home");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "alpha": {"command": "npx", "args": ["-y", "alpha-mcp"]},
            "omega": {"command": "npx", "args": ["-y", "omega-mcp"]}
        }}),
    );
    let claude_config = home.join(".claude.json");
    write_file(&claude_config, CLAUDE_USER_JSON);
    let codex_config = native(home.join(".codex/config.toml"));
    write_file(&codex_config, CODEX_USER_TOML);
    add_agent(&iso, &["claudeCode"]);
    add_agent(&iso, &["codex"]);

    let write_args = [
        "--target",
        "alpha=claudeCode",
        "--target",
        "alpha=codex",
        "--target",
        "omega=claudeCode",
    ];
    let planned = preview(&iso, &write_args);
    let done = confirm(&iso, &write_args, &planned, &[]);
    assert_eq!(done["summary"]["succeeded"], 3, "{done}");
    let claude_written = fs::read_to_string(&claude_config).unwrap();
    let codex_written = fs::read_to_string(&codex_config).unwrap();

    let remove_args = ["--remove", "alpha=claudeCode", "--remove", "alpha=codex"];
    let planned = preview(&iso, &remove_args);
    for id in ["alpha@claudeCode", "alpha@codex"] {
        let entry = item(&planned, id);
        assert_eq!(entry["action"], "remove", "{entry}");
        assert_eq!(entry["status"], "ready", "{entry}");
        assert_eq!(entry["selectable"], true, "{entry}");
        assert_eq!(entry["defaultSelected"], false, "移除项默认不勾选：{entry}");
    }
    let human = run(
        &[
            "library-mcp-distribute",
            "--remove",
            "alpha=claudeCode",
            "--remove",
            "alpha=codex",
        ],
        &iso,
    );
    assert!(
        stdout_text(&human).contains("[ ] alpha@codex"),
        "人类输出中移除项应未勾选：\n{}",
        stdout_text(&human)
    );

    let untouched = confirm(&iso, &remove_args, &planned, &[]);
    assert_eq!(item(&untouched, "alpha@claudeCode")["result"], "skipped");
    assert_eq!(item(&untouched, "alpha@codex")["result"], "skipped");
    assert_eq!(fs::read_to_string(&claude_config).unwrap(), claude_written);
    assert_eq!(fs::read_to_string(&codex_config).unwrap(), codex_written);

    // 资源库里删掉 alpha 后仍可按写入记录移除；只勾选 Codex 一项。
    json_stdout(
        &confirm::write(|| run(&["remove-library-mcp", "alpha", "--json"], &iso)),
        "remove-library-mcp",
    );
    let planned = preview(&iso, &remove_args);
    let done = confirm(&iso, &remove_args, &planned, &["--select", "alpha@codex"]);
    assert_eq!(item(&done, "alpha@codex")["result"], "succeeded", "{done}");
    assert_eq!(
        item(&done, "alpha@claudeCode")["result"],
        "skipped",
        "{done}"
    );
    assert_eq!(
        fs::read_to_string(&codex_config).unwrap(),
        CODEX_USER_TOML,
        "移除后 Codex 配置应回到写入前的字节"
    );
    assert_eq!(fs::read_to_string(&claude_config).unwrap(), claude_written);

    // Claude Code 里的 alpha 被外部改过：不移除；omega 仍可移除，移除后文件只少了 omega。
    let tampered = claude_written.replace("alpha-mcp", "alpha-mcp-edited-by-user");
    assert_ne!(tampered, claude_written);
    fs::write(&claude_config, &tampered).unwrap();
    let both = [
        "--remove",
        "alpha=claudeCode",
        "--remove",
        "omega=claudeCode",
    ];
    let planned = preview(&iso, &both);
    let alpha = item(&planned, "alpha@claudeCode");
    assert_eq!(
        alpha["status"], "blocked",
        "被外部修改的条目不移除：{alpha}"
    );
    assert!(
        alpha["reason"].as_str().is_some_and(|r| r.contains("修改")),
        "{alpha}"
    );
    let done = confirm(&iso, &both, &planned, &["--select", "omega@claudeCode"]);
    assert_eq!(
        item(&done, "omega@claudeCode")["result"],
        "succeeded",
        "{done}"
    );
    let after = read_json(&claude_config);
    assert!(after["mcpServers"].get("omega").is_none());
    assert_eq!(
        after["mcpServers"]["alpha"]["args"],
        json!(["-y", "alpha-mcp-edited-by-user"])
    );
    assert_eq!(after["mcpServers"]["mine"]["command"], "my-own-mcp");

    // 没有写入记录的服务不能移除。
    let planned = preview(&iso, &["--remove", "mine=claudeCode"]);
    assert_eq!(item(&planned, "mine@claudeCode")["status"], "blocked");
}

fn confirm_with_env(iso: &Path, args: &[&str], preview: &Value, envs: &[(&str, &str)]) -> Value {
    let preview_id = preview["previewId"].as_str().unwrap().to_string();
    let mut all = vec!["library-mcp-distribute".to_string()];
    all.extend(args.iter().map(|arg| arg.to_string()));
    all.extend(["--preview-id".to_string(), preview_id, "--json".to_string()]);
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    json_stdout(
        &confirm::write(|| run_with_env(&refs, iso, envs)),
        "带环境的确认",
    )
}

/// 写入失败时配置文件恢复原样（包括原来不存在的文件），不留下写入记录；
/// 一个配置文件写不进去不影响其他 Harness 的写入。
#[test]
fn failed_writes_restore_config_files_and_do_not_block_other_harnesses() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let home = iso.join("home");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"alpha": {"command": "npx", "args": ["-y", "alpha-mcp"]}}}),
    );
    let claude_config = home.join(".claude.json");
    write_file(&claude_config, CLAUDE_USER_JSON);
    let codex_config = native(home.join(".codex/config.toml"));
    write_file(&codex_config, CODEX_USER_TOML);
    let trae_config = native(app_config_dir(&iso).join("Trae/User/mcp.json"));
    fs::create_dir_all(trae_config.parent().unwrap()).unwrap();
    for agent in ["claudeCode", "codex", "trae"] {
        add_agent(&iso, &[agent]);
    }
    let args = [
        "--target",
        "alpha=claudeCode",
        "--target",
        "alpha=codex",
        "--target",
        "alpha=trae",
    ];
    let unchanged = || {
        assert_eq!(
            fs::read_to_string(&claude_config).unwrap(),
            CLAUDE_USER_JSON
        );
        assert_eq!(fs::read_to_string(&codex_config).unwrap(), CODEX_USER_TOML);
        assert!(!trae_config.exists(), "原来不存在的 Trae 配置不得留下");
    };

    for fail_point in ["mcp-distribution:write", "mcp-distribution:record"] {
        let planned = preview(&iso, &args);
        let done = confirm_with_env(
            &iso,
            &args,
            &planned,
            &[("SKILLS_MANAGER_TEST_FAIL_POINT", fail_point)],
        );
        for id in ["alpha@claudeCode", "alpha@codex", "alpha@trae"] {
            let entry = item(&done, id);
            assert_eq!(entry["result"], "failed", "{fail_point}：{entry}");
        }
        if fail_point == "mcp-distribution:record" {
            assert!(
                item(&done, "alpha@codex")["resultReason"]
                    .as_str()
                    .is_some_and(|r| r.contains("恢复原样")),
                "{done}"
            );
        }
        unchanged();
        let again = preview(&iso, &args);
        assert_eq!(
            item(&again, "alpha@codex")["action"],
            "install",
            "失败后不得留下写入记录：{again}"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let codex_dir = home.join(".codex");
        fs::set_permissions(&codex_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let planned = preview(&iso, &args);
        let done = confirm(&iso, &args, &planned, &[]);
        fs::set_permissions(&codex_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(item(&done, "alpha@codex")["result"], "failed", "{done}");
        assert_eq!(
            item(&done, "alpha@claudeCode")["result"],
            "succeeded",
            "{done}"
        );
        assert_eq!(item(&done, "alpha@trae")["result"], "succeeded", "{done}");
        assert_eq!(fs::read_to_string(&codex_config).unwrap(), CODEX_USER_TOML);
        assert_eq!(
            read_json(&claude_config)["mcpServers"]["alpha"]["command"],
            "npx"
        );
        assert_eq!(
            read_json(&trae_config)["mcpServers"]["alpha"]["command"],
            "npx"
        );
        let leftovers: Vec<_> = fs::read_dir(&codex_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(
            leftovers.is_empty(),
            "写入失败不得留下临时文件：{leftovers:?}"
        );
    }
}

/// 预览后配置文件被外部修改：旧预览编号确认被拒绝、零写入并给出新编号；重新预览后确认写入，
/// 外部修改保留。
#[test]
fn external_change_after_preview_requires_reconfirmation() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"alpha": {"command": "npx", "args": ["-y", "alpha-mcp"]}}}),
    );
    let codex_config = native(iso.join("home/.codex/config.toml"));
    write_file(&codex_config, CODEX_USER_TOML);
    add_agent(&iso, &["codex"]);
    let args = ["--target", "alpha=codex"];
    let planned = preview(&iso, &args);

    let edited =
        format!("{CODEX_USER_TOML}\n# 预览之后用户又加了一行\napproval_policy = \"never\"\n");
    fs::write(&codex_config, &edited).unwrap();
    let stale = distribute(
        &iso,
        &[
            "--target",
            "alpha=codex",
            "--preview-id",
            planned["previewId"].as_str().unwrap(),
        ],
    );
    assert!(!stale.status.success(), "旧预览编号应被拒绝");
    let stderr = stderr_text(&stale);
    assert!(
        stderr.contains("预览编号已失效") && stderr.contains("需要重新确认"),
        "{stderr}"
    );
    let fresh = preview(&iso, &args);
    assert_ne!(fresh["previewId"], planned["previewId"]);
    assert!(
        stderr.contains(fresh["previewId"].as_str().unwrap()),
        "拒绝时应给出新的预览编号：{stderr}"
    );
    assert_eq!(
        fs::read_to_string(&codex_config).unwrap(),
        edited,
        "拒绝时零写入"
    );
    assert!(
        !iso.join("data/library-mcp-installs.json").exists(),
        "拒绝时不得写入记录"
    );

    let done = confirm(&iso, &args, &fresh, &[]);
    assert_eq!(item(&done, "alpha@codex")["result"], "succeeded", "{done}");
    let written = fs::read_to_string(&codex_config).unwrap();
    single_insertion(&edited, &written, "重新确认后写入");
    assert_eq!(
        read_toml(&codex_config)["profiles"]["late"]["approval_policy"].as_str(),
        Some("never")
    );
}

/// 以真实程序启动 stdio MCP，依次调用 tools/list 与若干工具，返回各响应的 result。
fn mcp_session(iso: &Path, calls: &[(&str, Value)]) -> (Value, Vec<Value>) {
    use std::io::{BufRead, BufReader, Write};
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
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
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sm22-test","version":"0"}}}),
    );
    let tools =
        call(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}))["result"].clone();
    let mut results = Vec::new();
    for (index, (name, arguments)) in calls.iter().enumerate() {
        let response = call(
            json!({"jsonrpc":"2.0","id":index + 2,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        );
        results.push(response["result"].clone());
    }
    drop(call);
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "MCP 进程应正常退出");
    (tools, results)
}

fn tree_snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                out.push((path.clone(), Vec::new()));
                stack.push(path);
            } else {
                out.push((path.clone(), fs::read(&path).unwrap_or_default()));
            }
        }
    }
    out.sort();
    out
}

/// MCP 只提供只读预览：preview_mcp_distribution 与 CLI 预览完全一致、零写入；
/// 没有执行 MCP 分发的工具。
#[test]
fn mcp_offers_read_only_preview_identical_to_cli_and_no_execution_tool() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"alpha": {"command": "npx", "args": ["-y", "alpha-mcp"]}}}),
    );
    write_file(&iso.join("home/.codex/config.toml"), CODEX_USER_TOML);
    write_file(&iso.join("home/.claude.json"), CLAUDE_USER_JSON);
    add_agent(&iso, &["codex"]);
    add_agent(&iso, &["claudeCode"]);
    let cli_preview = preview(
        &iso,
        &["--target", "alpha=codex", "--remove", "alpha=claudeCode"],
    );

    let before = tree_snapshot(&iso);
    let (tools, results) = mcp_session(
        &iso,
        &[(
            "preview_mcp_distribution",
            json!({"targets": ["alpha=codex"], "removes": ["alpha=claudeCode"]}),
        )],
    );
    assert_eq!(tree_snapshot(&iso), before, "MCP 预览不得写入任何文件");
    let result = &results[0];
    assert_ne!(result["isError"], json!(true), "{result}");
    let text = result["content"][0]["text"].as_str().expect("结果文本");
    let mcp_preview: Value = serde_json::from_str(text).expect("结果应为 JSON");
    assert_eq!(
        mcp_preview,
        confirm::plain_preview(&cli_preview),
        "MCP 预览应与 CLI 预览相同"
    );

    let names: Vec<&str> = tools["tools"]
        .as_array()
        .expect("tools/list")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"preview_mcp_distribution"), "{names:?}");
    let writers: Vec<&&str> = names
        .iter()
        .filter(|name| {
            name.contains("mcp_distribution") && **name != "preview_mcp_distribution"
                || name.contains("distribute_mcp")
                || name.contains("write_mcp")
        })
        .collect();
    assert!(
        writers.is_empty(),
        "MCP 不得提供执行 MCP 分发的工具：{writers:?}"
    );
}

/// 读取与写入对得上：scan-mcp 读出 Codex 的 http_headers、bearer_token_env_var 与 Claude Code
/// projects.*.mcpServers；本程序写进 Codex 和 Claude Code 的条目再扫描回来，与资源库判定为同一配置。
#[test]
fn scan_reads_back_codex_headers_bearer_and_claude_project_servers_and_written_entries() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let home = iso.join("home");
    let header_secret = token("FAKE-sm22-header");
    write_file(
        &home.join(".codex/config.toml"),
        &format!(
            "[mcp_servers.hdr]\nurl = \"https://hdr.example.invalid/mcp\"\n\n[mcp_servers.hdr.http_headers]\nX-Api-Key = \"{header_secret}\"\n\n[mcp_servers.bearer]\nurl = \"https://bearer.example.invalid/mcp\"\nbearer_token_env_var = \"BEARER_TOKEN\"\n"
        ),
    );
    write_file(
        &home.join(".claude.json"),
        "{\n  \"projects\": {\n    \"/work/demo\": {\n      \"mcpServers\": {\n        \"projsrv\": {\"type\": \"stdio\", \"command\": \"npx\", \"args\": [\"-y\", \"proj-mcp\"]}\n      }\n    }\n  }\n}\n",
    );
    add_agent(&iso, &["codex"]);
    add_agent(&iso, &["claudeCode"]);

    let scan = json_stdout(&run(&["scan-mcp", "--json"], &iso), "scan-mcp");
    assert!(
        !scan.to_string().contains(&header_secret),
        "扫描输出不得含密钥"
    );
    let candidate = |name: &str| -> Value {
        scan["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|candidate| candidate["name"] == name)
            .unwrap_or_else(|| panic!("扫描应列出 {name}：{scan}"))
            .clone()
    };
    let hdr = candidate("hdr");
    assert_eq!(
        hdr["headers"]["X-Api-Key"], "<secret:headers.X-Api-Key>",
        "{hdr}"
    );
    let bearer = candidate("bearer");
    assert_eq!(
        bearer["headers"]["Authorization"], "<secret:headers.Authorization>",
        "bearer_token_env_var 应读成 Authorization 头：{bearer}"
    );
    let projsrv = candidate("projsrv");
    assert_eq!(projsrv["command"], "npx", "{projsrv}");
    assert_eq!(projsrv["args"], json!(["-y", "proj-mcp"]));

    json_stdout(
        &confirm::write(|| {
            run(
                &[
                    "import-mcp",
                    "--select",
                    "hdr",
                    "--select",
                    "bearer",
                    "--json",
                ],
                &iso,
            )
        }),
        "import-mcp",
    );
    let args = [
        "--target",
        "hdr=claudeCode",
        "--target",
        "bearer=claudeCode",
    ];
    let planned = preview(&iso, &args);
    let done = confirm(&iso, &args, &planned, &[]);
    assert_eq!(done["summary"]["succeeded"], 2, "{done}");
    let claude = read_json(&home.join(".claude.json"));
    assert_eq!(
        claude["mcpServers"]["bearer"]["headers"]["Authorization"],
        "Bearer ${BEARER_TOKEN}"
    );

    let rescan = json_stdout(&run(&["scan-mcp", "--json"], &iso), "再次 scan-mcp");
    for name in ["hdr", "bearer"] {
        let matches: Vec<&Value> = rescan["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|candidate| candidate["name"] == name)
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "{name} 在两边读出的配置应合并为一个候选：{rescan}"
        );
        let sources: Vec<&str> = matches[0]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|source| source["harnessName"].as_str().unwrap())
            .collect();
        assert_eq!(
            sources.len(),
            2,
            "{name} 应来自 Codex 与 Claude Code：{sources:?}"
        );
        assert_eq!(
            matches[0]["library"], "same",
            "{name} 读回后应与资源库相同：{}",
            matches[0]
        );
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// 在产品的隔离命令（清空环境变量 + macOS sandbox-exec 禁网、只允许写隔离根）里运行真实 Harness，
/// 超时即结束进程；返回（退出成功，stdout，stderr）。
fn run_real_harness(binary: &Path, args: &[&str], iso: &Path) -> (bool, String, String) {
    let mut command =
        skill_sync_manager_lib::variant_verification::isolated_command(binary, args, iso)
            .expect("构造隔离命令");
    // 本程序把 Claude Code 的用户级 MCP 写到 $HOME/.claude.json（Claude Code 的默认位置）；
    // 设置 CLAUDE_CONFIG_DIR 会让 Claude Code 改读别处，所以这里只用隔离 HOME。
    command
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("启动真实 Harness");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// T4：写入 Codex 与 Claude Code 的配置能被真实 Codex、Claude Code 识别（只读列出，
/// 不登录、不联网、不调用模型）。本机没有这两个程序时如实打印「T4 未验证」。
#[test]
fn real_codex_and_claude_code_list_the_written_servers() {
    let (Some(codex), Some(claude)) = (find_on_path("codex"), find_on_path("claude")) else {
        eprintln!("T4 未验证：本机 PATH 中没有 codex/claude");
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let home = iso.join("home");
    fs::create_dir_all(iso.join("work")).unwrap();
    let t4_token = token("FAKE-sm22-t4-token");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "t4-stdio": {
                "command": "/nonexistent/sm22-t4-server",
                "args": ["--stdio"],
                "env": {"T4_TOKEN": t4_token, "LOG_LEVEL": "info"}
            },
            "t4-http": {
                "type": "http",
                "url": "http://127.0.0.1:9/mcp",
                "headers": {"Authorization": "Bearer ${T4_BEARER}"}
            }
        }}),
    );
    write_file(&home.join(".codex/config.toml"), CODEX_USER_TOML);
    write_file(&home.join(".claude.json"), CLAUDE_USER_JSON);
    add_agent(&iso, &["codex"]);
    add_agent(&iso, &["claudeCode"]);
    let args = [
        "--target",
        "t4-stdio=codex",
        "--target",
        "t4-http=codex",
        "--target",
        "t4-stdio=claudeCode",
        "--target",
        "t4-http=claudeCode",
    ];
    let planned = preview(&iso, &args);
    let done = confirm(&iso, &args, &planned, &[]);
    assert_eq!(done["summary"]["succeeded"], 4, "{done}");

    let codex_json = |args: &[&str]| -> Value {
        let (ok, stdout, stderr) = run_real_harness(&codex, args, &iso);
        assert!(ok, "codex {args:?} 失败：{stderr}");
        serde_json::from_str(stdout.trim())
            .unwrap_or_else(|e| panic!("codex {args:?} 输出不是 JSON：{e}\n{stdout}"))
    };
    let listed = codex_json(&["mcp", "list", "--json"]);
    let names: Vec<&str> = listed
        .as_array()
        .expect("codex mcp list --json 应为数组")
        .iter()
        .map(|server| server["name"].as_str().unwrap())
        .collect();
    for name in ["mine", "t4-stdio", "t4-http"] {
        assert!(names.contains(&name), "Codex 应识别 {name}：{names:?}");
    }
    let stdio = codex_json(&["mcp", "get", "t4-stdio", "--json"]);
    assert_eq!(stdio["transport"]["type"], "stdio", "{stdio}");
    assert_eq!(stdio["transport"]["command"], "/nonexistent/sm22-t4-server");
    assert_eq!(stdio["transport"]["args"], json!(["--stdio"]));
    assert_eq!(stdio["transport"]["env"]["T4_TOKEN"], t4_token.as_str());
    assert_eq!(stdio["transport"]["env"]["LOG_LEVEL"], "info");
    let http = codex_json(&["mcp", "get", "t4-http", "--json"]);
    assert_eq!(http["transport"]["type"], "streamable_http", "{http}");
    assert_eq!(http["transport"]["url"], "http://127.0.0.1:9/mcp");
    assert_eq!(http["transport"]["bearer_token_env_var"], "T4_BEARER");

    let (ok, listed, stderr) = run_real_harness(&claude, &["mcp", "list"], &iso);
    assert!(ok, "claude mcp list 失败：{stderr}");
    for name in ["mine", "t4-stdio", "t4-http"] {
        assert!(
            listed
                .lines()
                .any(|line| line.starts_with(&format!("{name}:"))),
            "Claude Code 应列出 {name}：\n{listed}"
        );
    }
    let (ok, stdio, stderr) = run_real_harness(&claude, &["mcp", "get", "t4-stdio"], &iso);
    assert!(ok, "claude mcp get t4-stdio 失败：{stdio}{stderr}");
    assert!(stdio.contains("Type: stdio"), "{stdio}");
    assert!(stdio.contains("/nonexistent/sm22-t4-server"), "{stdio}");
    let (ok, http, stderr) = run_real_harness(&claude, &["mcp", "get", "t4-http"], &iso);
    assert!(ok, "claude mcp get t4-http 失败：{http}{stderr}");
    assert!(http.contains("Type: http"), "{http}");
    assert!(http.contains("URL: http://127.0.0.1:9/mcp"), "{http}");
    assert!(http.contains("User config"), "应是用户级配置：{http}");
}

/// 有旧版数据、尚未迁移：library-mcp-distribute 与 MCP 预览都被迁移守卫拒绝，隔离根零写入。
#[test]
fn mcp_distribution_is_refused_before_migration_and_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "legacy");
    write_file(
        &iso.join("hub/pdf-tools/SKILL.md"),
        "---\nname: pdf-tools\ndescription: 旧版中枢技能\n---\n\n# PDF\n",
    );
    write_file(&iso.join("home/.codex/config.toml"), CODEX_USER_TOML);
    let before = tree_snapshot(&iso);

    for args in [
        vec![
            "library-mcp-distribute",
            "--target",
            "alpha=codex",
            "--json",
        ],
        vec![
            "library-mcp-distribute",
            "--target",
            "alpha=codex",
            "--preview-id",
            "mp-0",
            "--json",
        ],
    ] {
        let output = run(&args, &iso);
        assert!(!output.status.success(), "迁移前应拒绝 {args:?}");
        assert!(
            stderr_text(&output).contains("migration-preview"),
            "应提示先迁移：{}",
            stderr_text(&output)
        );
    }
    let (_tools, results) = mcp_session(
        &iso,
        &[(
            "preview_mcp_distribution",
            json!({"targets": ["alpha=codex"]}),
        )],
    );
    let refused = results[0].is_null() || results[0]["isError"] == json!(true);
    assert!(refused, "迁移前 MCP 预览应被拒绝：{}", results[0]);
    assert_eq!(tree_snapshot(&iso), before, "迁移前不得写入任何文件");
}

fn fill_delta_secret(iso: &Path, env_name: &str, secret: &str) {
    let secret_arg = format!("env.DELTA_API_KEY={env_name}");
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-mcp-fill",
                "delta",
                "--secret",
                &secret_arg,
                "--json",
            ],
            iso,
            &[(env_name, secret)],
        )
    });
    assert_eq!(json_stdout(&output, "library-mcp-fill")["writable"], true);
}

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// 重新填写密钥不改变可分享配置，但必须让已写入目标显示需要重写；记录文件不得落密钥或哈希。
#[test]
fn refilled_secret_marks_written_target_for_rewrite_without_recording_secret() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    let secret_a = token("FAKE-sm-int10-refill-a");
    let secret_b = token("FAKE-sm-int10-refill-b");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"delta": {
            "command": "npx",
            "args": ["-y", "delta-mcp"],
            "env": {"DELTA_API_KEY": token("FAKE-sm-int10-initial")}
        }}}),
    );
    fill_delta_secret(&iso, "SMINT10_DELTA_A", &secret_a);

    let codex_config = native(iso.join("home/.codex/config.toml"));
    write_file(&codex_config, "# 用户配置\nmodel = \"o3\"\n");
    add_agent(&iso, &["codex"]);
    let args = ["--target", "delta=codex"];
    let planned = preview(&iso, &args);
    let done = confirm(&iso, &args, &planned, &[]);
    assert_eq!(item(&done, "delta@codex")["result"], "succeeded", "{done}");

    let unchanged = preview(&iso, &args);
    let delta = item(&unchanged, "delta@codex");
    assert_eq!(delta["action"], "keep", "{delta}");
    assert_eq!(delta["status"], "unchanged", "{delta}");
    assert_eq!(delta["selectable"], false, "{delta}");

    std::thread::sleep(std::time::Duration::from_millis(20));
    fill_delta_secret(&iso, "SMINT10_DELTA_B", &secret_b);
    let rewrite = preview(&iso, &args);
    let delta = item(&rewrite, "delta@codex");
    assert_eq!(
        delta["action"], "update",
        "重新填写密钥后应显示需要重写：{delta}"
    );
    assert_eq!(delta["status"], "ready", "{delta}");
    assert_eq!(delta["selectable"], true, "{delta}");
    assert_eq!(delta["defaultSelected"], true, "{delta}");
    assert!(
        delta["cause"]
            .as_str()
            .expect("rewrite cause")
            .contains("重新填写"),
        "cause 应说明重新填写：{delta}"
    );

    let rewritten = confirm(&iso, &args, &rewrite, &[]);
    assert_eq!(
        item(&rewritten, "delta@codex")["result"],
        "succeeded",
        "{rewritten}"
    );
    let parsed = read_toml(&codex_config);
    assert_eq!(
        parsed["mcp_servers"]["delta"]["env"]["DELTA_API_KEY"].as_str(),
        Some(secret_b.as_str())
    );
    let written_text = fs::read_to_string(&codex_config).unwrap();
    assert!(!written_text.contains(&secret_a), "旧密钥应被替换");

    let settled = preview(&iso, &args);
    let delta = item(&settled, "delta@codex");
    assert_eq!(delta["action"], "keep", "{delta}");
    assert_eq!(delta["status"], "unchanged", "{delta}");

    let installs = fs::read_to_string(iso.join("data/library-mcp-installs.json")).unwrap();
    let local_path = native(iso.join("data/library-mcp-local.json"));
    let local = fs::read_to_string(&local_path).unwrap_or_default();
    for secret in [&secret_a, &secret_b] {
        for text in [&installs, &local] {
            assert!(
                !text.contains(secret.as_str()),
                "记录文件不得包含密钥明文 {secret}"
            );
            assert!(
                !text.contains(&sha256_hex(secret)),
                "记录文件不得包含密钥 sha256 {secret}"
            );
        }
    }
}
