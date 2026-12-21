//! 工单 #24「MCP 资源库与导入」验收测试：通过真实程序的 CLI（T2）与 stdio MCP（T3）。
//!
//! 每个测试新建带隔离标记的根目录，只在隔离用户目录中合成 Harness、MCP 配置；
//! 子进程只设置隔离根目录，不读写真实用户目录。密钥一律使用明显虚构的值。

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
const MARKER: &str = ".skills-manager-isolation";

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
    fs::write(root.join(MARKER), "").unwrap();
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
/// `assert_success` 为 false 时不检查 isError（用于拒绝场景）。
fn mcp_results_impl(root: &Path, calls: &[(&str, Value)], assert_success: bool) -> Vec<Value> {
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
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"mcp-library-test","version":"0"}}}),
    );
    let mut results = Vec::new();
    for (index, (name, arguments)) in calls.iter().enumerate() {
        let response = call(
            json!({"jsonrpc":"2.0","id":index + 1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        );
        let result = if response["result"].is_null() {
            // JSON-RPC 级错误：包装成 isError 形式交给断言
            json!({"isError": true, "content": [{"type": "text", "text": response["error"]["message"].as_str().unwrap_or("")}]})
        } else {
            response["result"].clone()
        };
        if assert_success {
            assert_ne!(
                result["isError"],
                json!(true),
                "MCP {name} 返回错误：{result}"
            );
        }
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

fn mcp_results(root: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    mcp_results_impl(root, calls, true)
}

fn mcp_results_allow_error(root: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    mcp_results_impl(root, calls, false)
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

/// 写入最小中枢技能并完成 migration-preview / migration-confirm，初始化新版资源库。
fn init_library(root: &Path) {
    write_file(
        &root.join("hub/demo/SKILL.md"),
        "---\nname: demo\ndescription: 占位技能\n---\n\n# Demo\n",
    );
    let preview = cli_json(root, &["migration-preview"]);
    let preview_id = preview["previewId"]
        .as_str()
        .unwrap_or_else(|| panic!("migration-preview 缺少 previewId：{preview}"));
    let confirm =
        confirm::write(|| cli_json(root, &["migration-confirm", "--preview-id", preview_id]));
    assert_eq!(
        confirm["status"], "migrated",
        "migration-confirm 未迁移：{confirm}"
    );
    assert!(
        root.join("data/library").is_dir(),
        "迁移后 data/library 应存在"
    );
}

/// 按 type 从 list-agents 找 agent id。
fn agent_id(root: &Path, agent_type: &str) -> String {
    let agents = cli_json(root, &["list-agents"]);
    agents
        .as_array()
        .unwrap_or_else(|| panic!("list-agents 不是数组：{agents}"))
        .iter()
        .find(|agent| agent["type"] == agent_type)
        .unwrap_or_else(|| panic!("list-agents 缺少 type={agent_type}：{agents:#?}"))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// 收集目录下所有文件的相对路径与文本内容（用于密钥泄漏扫描）。
fn files_text_under(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        if !dir.exists() {
            return;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if path.is_file() {
                if let Ok(content) = fs::read_to_string(&path) {
                    out.push((
                        path.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                        content,
                    ));
                }
            }
        }
    }
    walk(root, root, &mut out);
    out
}

const CODEX_CONFIG_S1: &str = r#"# 合成 Codex 配置（测试用，含无关键与注释）
model = "o3"

[mcp_servers.github]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]

[mcp_servers.github.env]
GITHUB_PERSONAL_ACCESS_TOKEN = "ghp_FAKE_sm21_codex_0000"
LOG_LEVEL = "info"
"#;

const CLAUDE_CONFIG_S1: &str = r#"{"numStartups":3,"mcpServers":{"search":{"type":"http","url":"https://mcp.example.invalid/mcp","headers":{"Authorization":"Bearer FAKE-sm21-claude-token-1111"}}}}"#;

const FAKE_CODEX_TOKEN: &str = "ghp_FAKE_sm21_codex_0000";
const FAKE_CLAUDE_TOKEN: &str = "FAKE-sm21-claude-token-1111";

fn write_s1_configs(sb: &Sandbox) -> (PathBuf, PathBuf) {
    let codex_config = sb.home.join(".codex/config.toml");
    write_file(&codex_config, CODEX_CONFIG_S1);
    let claude_config = sb.home.join(".claude.json");
    write_file(&claude_config, CLAUDE_CONFIG_S1);
    (codex_config, claude_config)
}

#[test]
fn scan_and_import_from_codex_and_claude_code_keeps_only_placeholders_and_leaves_configs_untouched()
{
    let sb = sandbox();
    init_library(&sb.root);
    let (codex_config, claude_config) = write_s1_configs(&sb);
    let codex_before = fs::read(&codex_config).unwrap();
    let claude_before = fs::read(&claude_config).unwrap();

    // 扫描：列出两个候选，输出不得包含真实密钥值。
    let (ok, scan_stdout, scan_stderr) = cli(&sb.root, &["scan-mcp", "--json"]);
    assert!(ok, "scan-mcp 失败：\n{scan_stdout}{scan_stderr}");
    let scan: Value = serde_json::from_str(scan_stdout.trim()).unwrap();
    let candidates = scan["candidates"]
        .as_array()
        .unwrap_or_else(|| panic!("scan-mcp 缺少 candidates：{scan}"));
    let names: Vec<&str> = candidates
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"github") && names.contains(&"search"),
        "候选应包含 github 与 search：{names:?}"
    );

    // 导入两个候选。
    let (ok, import_stdout, import_stderr) = confirm::write(|| {
        cli(
            &sb.root,
            &[
                "import-mcp",
                "--select",
                "github",
                "--select",
                "search",
                "--json",
            ],
        )
    });
    assert!(ok, "import-mcp 失败：\n{import_stdout}{import_stderr}");
    let import: Value = serde_json::from_str(import_stdout.trim()).unwrap();
    let imported: Vec<&str> = import["imported"]
        .as_array()
        .unwrap_or_else(|| panic!("imported 缺失：{import}"))
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        imported.contains(&"github") && imported.contains(&"search"),
        "应导入 github 与 search：{imported:?}"
    );

    // 资源库文件只含占位符。
    let github_file = sb.root.join("data/library/mcp/servers/github.json");
    let github: Value = serde_json::from_str(
        &fs::read_to_string(&github_file)
            .unwrap_or_else(|e| panic!("读取 {github_file:?} 失败：{e}")),
    )
    .unwrap();
    assert_eq!(
        github["env"]["GITHUB_PERSONAL_ACCESS_TOKEN"],
        json!("<secret:env.GITHUB_PERSONAL_ACCESS_TOKEN>")
    );
    assert_eq!(github["env"]["LOG_LEVEL"], json!("info"));
    assert_eq!(
        github["secrets"],
        json!(["env.GITHUB_PERSONAL_ACCESS_TOKEN"])
    );
    assert_eq!(github["origin"], json!("scan"));

    let search_file = sb.root.join("data/library/mcp/servers/search.json");
    let search: Value = serde_json::from_str(
        &fs::read_to_string(&search_file)
            .unwrap_or_else(|e| panic!("读取 {search_file:?} 失败：{e}")),
    )
    .unwrap();
    assert_eq!(
        search["headers"]["Authorization"],
        json!("<secret:headers.Authorization>")
    );
    assert_eq!(search["transport"], json!("http"));

    // 真实值只出现在 iso/secrets/ 内；任何 CLI 输出不得包含。
    for (label, output) in [
        ("scan stdout", &scan_stdout),
        ("scan stderr", &scan_stderr),
        ("import stdout", &import_stdout),
        ("import stderr", &import_stderr),
    ] {
        assert!(
            !output.contains(FAKE_CODEX_TOKEN) && !output.contains(FAKE_CLAUDE_TOKEN),
            "{label} 不得包含真实密钥值"
        );
    }
    for (rel, content) in files_text_under(&sb.root) {
        // 机密存储与 Harness 原始配置文件（密钥的合法来源）之外，任何地方不得出现真实值。
        if rel.starts_with("secrets/")
            || rel == "home/.codex/config.toml"
            || rel == "home/.claude.json"
        {
            continue;
        }
        assert!(
            !content.contains(FAKE_CODEX_TOKEN) && !content.contains(FAKE_CLAUDE_TOKEN),
            "{rel} 不得包含真实密钥值"
        );
    }

    // 机密存储映射到真实值。
    let secrets: Value = serde_json::from_str(
        &fs::read_to_string(sb.root.join("secrets/secrets.json")).expect("secrets.json"),
    )
    .unwrap();
    assert_eq!(
        secrets["mcp:github:env.GITHUB_PERSONAL_ACCESS_TOKEN"],
        json!(FAKE_CODEX_TOKEN)
    );
    // 占位符替换整个键值，机密存储必须保存配置中的完整原始值（含 Bearer 前缀）。
    assert_eq!(
        secrets["mcp:search:headers.Authorization"],
        json!(format!("Bearer {FAKE_CLAUDE_TOKEN}"))
    );

    // Harness 配置文件逐字节不变。
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_before,
        "codex 配置被改动"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_before,
        "claude 配置被改动"
    );
}

#[test]
fn manual_json_adds_stdio_http_and_sse_servers() {
    let sb = sandbox();
    init_library(&sb.root);

    let (ok, stdout, stderr) = confirm::write(|| {
        cli(
            &sb.root,
            &[
                "add-library-mcp",
                "--config",
                r#"{"mcpServers":{"local-tool":{"command":"uvx","args":["mcp-server-time"]}}}"#,
            ],
        )
    });
    assert!(ok, "add-library-mcp stdio 失败：\n{stdout}{stderr}");

    let (ok, stdout, stderr) = confirm::write(|| {
        cli(
            &sb.root,
            &[
                "add-library-mcp",
                "--config",
                r#"{"name":"remote-http","type":"http","url":"https://h.example.invalid/mcp"}"#,
            ],
        )
    });
    assert!(ok, "add-library-mcp http 失败：\n{stdout}{stderr}");

    let file = sb.root.join("manual-sse.json");
    write_file(
        &file,
        r#"{"mcpServers":{"remote-sse":{"type":"sse","url":"https://s.example.invalid/sse"}}}"#,
    );
    let (ok, stdout, stderr) =
        confirm::write(|| cli(&sb.root, &["add-library-mcp", "--file", &text(&file)]));
    assert!(ok, "add-library-mcp sse 失败：\n{stdout}{stderr}");

    let list = cli_json(&sb.root, &["list-library-mcp"]);
    let arr = list
        .as_array()
        .unwrap_or_else(|| panic!("list-library-mcp 不是数组：{list}"));
    assert_eq!(arr.len(), 3, "应有三个服务：{list}");
    let by_name = |name: &str| {
        arr.iter()
            .find(|server| server["name"] == name)
            .unwrap_or_else(|| panic!("缺少 {name}：{list}"))
            .clone()
    };
    assert_eq!(by_name("local-tool")["transport"], json!("stdio"));
    assert_eq!(by_name("local-tool")["origin"], json!("manual"));
    assert_eq!(by_name("remote-http")["transport"], json!("http"));
    assert_eq!(by_name("remote-http")["origin"], json!("manual"));
    assert_eq!(by_name("remote-sse")["transport"], json!("sse"));
    assert_eq!(by_name("remote-sse")["origin"], json!("manual"));
}

/// 手填 JSON 的格式与语义错误必须指出具体位置；任一非法则零写入（S3）。
#[test]
fn manual_json_errors_point_to_the_exact_location() {
    let sb = sandbox();
    init_library(&sb.root);

    let reject = |config: &str, expect: &str| {
        let (ok, stdout, stderr) = cli(&sb.root, &["add-library-mcp", "--config", config]);
        assert!(!ok, "应拒绝 {config}：\n{stdout}{stderr}");
        assert!(
            stderr.contains(expect),
            "stderr 应包含 {expect:?}：\n{stderr}"
        );
    };

    // 语法错误：第 3 行。
    reject(
        "{\n  \"mcpServers\": {\n    \"bad\": ,\n  }\n}\n",
        "第 3 行",
    );
    // 不支持的传输类型。
    reject(
        r#"{"mcpServers":{"bad":{"type":"websocket","url":"https://x.invalid"}}}"#,
        "mcpServers.bad.type",
    );
    // args 非字符串元素。
    reject(
        r#"{"mcpServers":{"bad":{"command":"x","args":[1]}}}"#,
        "mcpServers.bad.args[0]",
    );
    // url 协议非法。
    reject(
        r#"{"mcpServers":{"bad":{"type":"http","url":"ftp://x.invalid"}}}"#,
        "mcpServers.bad.url",
    );
    // 全有或全无：bad 非法时 ok 也不入库。
    reject(
        r#"{"mcpServers":{"ok":{"command":"x"},"bad":{"type":"sse"}}}"#,
        "mcpServers.bad",
    );

    let list = cli_json(&sb.root, &["list-library-mcp"]);
    assert_eq!(
        list.as_array().map(|a| a.len()),
        Some(0),
        "资源库应保持为空：{list}"
    );
}

/// 扫描合并同名同配置；只导入所选；冲突拒绝时零写入；配置逐字节不变（S4）。
#[test]
fn scan_merges_same_name_same_config_and_imports_only_selected() {
    let sb = sandbox();
    init_library(&sb.root);

    let codex_config = sb.home.join(".codex/config.toml");
    write_file(
        &codex_config,
        r#"[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem"]

[mcp_servers.notes]
command = "notes-mcp"
args = ["notes-a"]

[mcp_servers.extra]
command = "extra-mcp"
"#,
    );
    let claude_config = sb.home.join(".claude.json");
    write_file(
        &claude_config,
        r#"{"mcpServers":{"fs":{"command":"npx","args":["-y","@modelcontextprotocol/server-filesystem"]},"notes":{"command":"notes-mcp","args":["notes-b"]}}}"#,
    );
    let codex_before = fs::read(&codex_config).unwrap();
    let claude_before = fs::read(&claude_config).unwrap();
    let assert_configs_untouched = |label: &str| {
        assert_eq!(
            fs::read(&codex_config).unwrap(),
            codex_before,
            "{label}：codex 配置被改动"
        );
        assert_eq!(
            fs::read(&claude_config).unwrap(),
            claude_before,
            "{label}：claude 配置被改动"
        );
    };

    let codex_id = agent_id(&sb.root, "codex");
    let claude_id = agent_id(&sb.root, "claudeCode");

    let scan = cli_json(&sb.root, &["scan-mcp"]);
    let candidates = scan["candidates"].as_array().unwrap();
    // fs 合并为一个候选，id 即名称，2 个来源。
    let fs_entries: Vec<&Value> = candidates.iter().filter(|c| c["name"] == "fs").collect();
    assert_eq!(fs_entries.len(), 1, "fs 应只有一个候选：{candidates:#?}");
    assert_eq!(fs_entries[0]["id"], json!("fs"));
    let fs_sources = fs_entries[0]["sources"].as_array().unwrap();
    assert_eq!(
        fs_sources.len(),
        2,
        "fs 应有 2 个来源：{:#?}",
        fs_entries[0]
    );
    let source_ids: Vec<&str> = fs_sources
        .iter()
        .map(|s| s["harnessId"].as_str().unwrap())
        .collect();
    assert!(
        source_ids.contains(&codex_id.as_str()) && source_ids.contains(&claude_id.as_str()),
        "fs 来源应含 codex 与 claudeCode：{source_ids:?}"
    );
    // notes 两种配置 → 两个候选，每个 1 来源。
    let notes_entries: Vec<&Value> = candidates.iter().filter(|c| c["name"] == "notes").collect();
    assert_eq!(
        notes_entries.len(),
        2,
        "notes 应有两个候选：{candidates:#?}"
    );
    for entry in &notes_entries {
        let id = entry["id"].as_str().unwrap();
        assert!(
            id == format!("notes@{codex_id}") || id == format!("notes@{claude_id}"),
            "notes 候选 id 应为 notes@<harnessId>：{id}"
        );
        assert_eq!(entry["sources"].as_array().unwrap().len(), 1);
    }
    // extra 只有 codex 有。
    let extra_entries: Vec<&Value> = candidates.iter().filter(|c| c["name"] == "extra").collect();
    assert_eq!(extra_entries.len(), 1);
    assert_eq!(extra_entries[0]["id"], json!("extra"));

    // 只导入 fs 与 notes 的 codex 变体。
    let select_notes_codex = format!("notes@{codex_id}");
    let import = confirm::write(|| {
        cli_json(
            &sb.root,
            &[
                "import-mcp",
                "--select",
                "fs",
                "--select",
                &select_notes_codex,
            ],
        )
    });
    let mut imported: Vec<&str> = import["imported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    imported.sort();
    assert_eq!(
        imported,
        vec!["fs", "notes"],
        "应只导入 fs 与 notes：{import}"
    );
    let notes_file: Value = serde_json::from_str(
        &fs::read_to_string(sb.root.join("data/library/mcp/servers/notes.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(notes_file["args"], json!(["notes-a"]));
    assert!(
        !sb.root.join("data/library/mcp/servers/extra.json").exists(),
        "extra 不应入库"
    );
    assert_configs_untouched("import 后");

    // 不带改名导入 notes 的 claude 变体 → 同名不同配置，整条拒绝，零写入。
    let select_notes_claude = format!("notes@{claude_id}");
    let (ok, _stdout, stderr) = cli(&sb.root, &["import-mcp", "--select", &select_notes_claude]);
    assert!(!ok, "同名不同配置应拒绝：{stderr}");
    let list = cli_json(&sb.root, &["list-library-mcp"]);
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["fs", "notes"], "拒绝后资源库不变：{names:?}");
    assert_configs_untouched("失败的 import 后");

    // 改名导入成功。
    let rename_select = format!("notes@{claude_id}=notes-claude");
    let import2 =
        confirm::write(|| cli_json(&sb.root, &["import-mcp", "--select", &rename_select]));
    assert!(
        import2["imported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "notes-claude"),
        "应导入 notes-claude：{import2}"
    );
    let notes_claude_file: Value = serde_json::from_str(
        &fs::read_to_string(sb.root.join("data/library/mcp/servers/notes-claude.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(notes_claude_file["args"], json!(["notes-b"]));

    // 再次导入 fs → unchanged。
    let import3 = cli_json(&sb.root, &["import-mcp", "--select", "fs"]);
    assert!(
        import3["unchanged"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "fs"),
        "fs 应记为 unchanged：{import3}"
    );
    assert!(
        import3["imported"].as_array().unwrap().is_empty(),
        "重复导入不应有 imported：{import3}"
    );
    assert_configs_untouched("全部结束后");
}

/// 本机路径标记为本机专属：资源库只有占位符，真实值只在 library-mcp-local.json（S5）。
#[test]
fn local_paths_are_marked_local_only_and_kept_out_of_the_library() {
    let sb = sandbox();
    init_library(&sb.root);

    let config = r#"{"mcpServers":{"local-srv":{"command":"/opt/fake-sm21/bin/server","args":["--root","/home/fake-sm21/projects","--verbose"],"env":{"DATA_DIR":"C:\\fake-sm21\\data"}}}}"#;
    let (ok, stdout, stderr) =
        confirm::write(|| cli(&sb.root, &["add-library-mcp", "--config", config]));
    assert!(ok, "add-library-mcp 失败：\n{stdout}{stderr}");

    let file: Value = serde_json::from_str(
        &fs::read_to_string(sb.root.join("data/library/mcp/servers/local-srv.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(file["command"], json!("<local:command>"));
    assert_eq!(file["args"][0], json!("--root"));
    assert_eq!(file["args"][1], json!("<local:args[1]>"));
    assert_eq!(file["args"][2], json!("--verbose"));
    assert_eq!(file["env"]["DATA_DIR"], json!("<local:env.DATA_DIR>"));
    assert_eq!(
        file["localPaths"],
        json!(["args[1]", "command", "env.DATA_DIR"]),
        "localPaths 应按字段路径排序：{file}"
    );

    // 资源库目录内任何文件都不得出现 fake-sm21。
    for (rel, content) in files_text_under(&sb.root.join("data/library")) {
        assert!(
            !content.contains("fake-sm21"),
            "资源库文件 {rel} 不得包含本机路径真实值"
        );
    }

    // 本机文件保存真实值。
    let local: Value = serde_json::from_str(
        &fs::read_to_string(sb.root.join("data/library-mcp-local.json"))
            .expect("library-mcp-local.json 应存在"),
    )
    .unwrap();
    let paths = &local["servers"]["local-srv"]["localPaths"];
    assert_eq!(paths["command"], json!("/opt/fake-sm21/bin/server"));
    assert_eq!(paths["args[1]"], json!("/home/fake-sm21/projects"));
    assert_eq!(paths["env.DATA_DIR"], json!("C:\\fake-sm21\\data"));
}

/// CLI 与 MCP 列出的资源库服务完全一致，按名称排序（S6）。
#[test]
fn cli_and_mcp_list_the_same_library_servers() {
    let sb = sandbox();
    init_library(&sb.root);

    for config in [
        r#"{"mcpServers":{"beta":{"command":"beta-mcp"}}}"#,
        r#"{"mcpServers":{"alpha":{"type":"http","url":"https://a.example.invalid/mcp"}}}"#,
    ] {
        let (ok, stdout, stderr) =
            confirm::write(|| cli(&sb.root, &["add-library-mcp", "--config", config]));
        assert!(ok, "add-library-mcp 失败：\n{stdout}{stderr}");
    }

    let (ok, stdout, stderr) = cli(&sb.root, &["list-library-mcp", "--json"]);
    assert!(ok, "list-library-mcp 失败：\n{stdout}{stderr}");
    let cli_list: Value = serde_json::from_str(stdout.trim()).unwrap();

    let results = mcp_results(&sb.root, &[("list_library_mcp_servers", json!({}))]);
    let mcp_list = result_json(&results[0]);

    assert_eq!(cli_list, mcp_list, "CLI 与 MCP 输出应一致");
    let names: Vec<&str> = cli_list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "beta"], "应按名称排序：{names:?}");
}

/// 无法判断是否为密钥的环境变量默认按密钥处理（S7 / AC7）。
#[test]
fn undecidable_env_vars_default_to_secret() {
    let sb = sandbox();
    init_library(&sb.root);

    let config = r#"{"mcpServers":{"mystery":{"command":"mystery-mcp","env":{"MYSTERY_VALUE":"abc123xyz","WORKSPACE_NAME":"team-alpha","LOG_LEVEL":"debug","ENABLE_CACHE":"true","MAX_ITEMS":"50","API_BASE_URL":"https://api.example.invalid","UPSTREAM":"https://u:p@x.invalid","REF":"${HOME_TOKEN}"}}}}"#;
    let (ok, stdout, stderr) =
        confirm::write(|| cli(&sb.root, &["add-library-mcp", "--config", config]));
    assert!(ok, "add-library-mcp 失败：\n{stdout}{stderr}");

    let file: Value = serde_json::from_str(
        &fs::read_to_string(sb.root.join("data/library/mcp/servers/mystery.json")).unwrap(),
    )
    .unwrap();
    let env = &file["env"];
    // 应判为密钥（占位符）。
    for key in ["MYSTERY_VALUE", "WORKSPACE_NAME", "UPSTREAM"] {
        assert_eq!(
            env[key],
            json!(format!("<secret:env.{key}>")),
            "{key} 应为密钥占位符：{file}"
        );
    }
    // 应保持原样。
    for (key, value) in [
        ("LOG_LEVEL", "debug"),
        ("ENABLE_CACHE", "true"),
        ("MAX_ITEMS", "50"),
        ("API_BASE_URL", "https://api.example.invalid"),
        ("REF", "${HOME_TOKEN}"),
    ] {
        assert_eq!(env[key], json!(value), "{key} 应保持原值：{file}");
    }
    let secrets: Vec<&str> = file["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        secrets,
        vec!["env.MYSTERY_VALUE", "env.UPSTREAM", "env.WORKSPACE_NAME"],
        "secrets 应只含三个且按字段路径排序：{secrets:?}"
    );
}

/// 资源库未初始化时所有资源库命令一律拒绝且零写入（S8；scan-mcp 同样拒绝）。
#[test]
fn library_commands_refuse_before_migration_and_write_nothing() {
    let sb = sandbox();
    // 放一份旧版中枢技能、不做迁移（迁移前场景）；另放一份有一份 MCP 服务的 codex 配置。
    write_file(
        &sb.root.join("hub/legacy-demo/SKILL.md"),
        "---\nname: legacy-demo\ndescription: 旧版技能\n---\n",
    );
    write_file(
        &sb.home.join(".codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-mcp\"\n",
    );

    for args in [
        vec![
            "add-library-mcp",
            "--config",
            r#"{"mcpServers":{"x":{"command":"x"}}}"#,
        ],
        vec!["import-mcp", "--select", "demo"],
        vec!["list-library-mcp"],
        vec!["scan-mcp", "--json"],
    ] {
        let (ok, stdout, stderr) = cli(&sb.root, &args);
        assert!(!ok, "{args:?} 应拒绝：\n{stdout}{stderr}");
        assert!(
            stderr.contains("migration-preview"),
            "{args:?} stderr 应含 migration-preview：\n{stderr}"
        );
    }

    // MCP 工具返回 isError，文本含 migration-preview。
    let results = mcp_results_allow_error(&sb.root, &[("list_library_mcp_servers", json!({}))]);
    assert_eq!(
        results[0]["isError"],
        json!(true),
        "MCP 应 isError：{:#?}",
        results[0]
    );
    assert!(
        result_text(&results[0]).contains("migration-preview"),
        "MCP 错误文本应含 migration-preview：{}",
        result_text(&results[0])
    );

    // 零写入：library 不存在，机密存储无 mcp: 键。
    assert!(
        !sb.root.join("data/library").exists(),
        "data/library 不应存在"
    );
    let secrets_path = sb.root.join("secrets/secrets.json");
    if secrets_path.exists() {
        let secrets: Value =
            serde_json::from_str(&fs::read_to_string(&secrets_path).unwrap()).unwrap();
        let obj = secrets.as_object().unwrap();
        assert!(
            !obj.keys().any(|k| k.starts_with("mcp:")),
            "secrets.json 不应含 mcp: 键：{secrets}"
        );
    }
}
