//! Cursor、Antigravity、Devin、MiMo Code、Alma、Qoder、Qoder CN 和 Kiro 的写入验收。
//!
//! 从这些工具在真实机器上的文件状态出发（0 字节、空服务段、只有别的设置、还没有文件），
//! 只通过真实程序的命令行写入、复查、扫描和移除。预期内容按各工具的官方文档手写。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/harness_program.rs"]
mod harness_program;
#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/mcp_cli.rs"]
mod mcp_cli;
#[path = "support/native_path.rs"]
mod native_path;

use mcp_cli::{
    add_library_mcp, app_config_dir, confirm_preview, distribute, item, json_stdout, preview,
    read_json, ready_instance, run_with_env, scan_mcp, stderr_text, write_file,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const KEY: &str = "FAKE-sm156-key";
const SERVERS: [&str; 6] = ["files", "search", "plain", "events", "refenv", "refweb"];
const EMPTY: &str = "{\n  \"mcpServers\": {}\n}\n";
const MIMO: &str = "{\n\t// 自建网关\n\t\"provider\": { \"gw\": { \"options\": { \"apiKey\": \"{env:GW_KEY}\" } } },\n\t\"mcp\": {\n\t\t\"mine\": { \"type\": \"local\", \"command\": [\"mine-mcp\"], \"enabled\": true },\n\t},\n}\n";

struct Case {
    target: &'static str,
    file: PathBuf,
    /// 写入前的内容；None 是还没有这个文件。
    before: Option<&'static str>,
    /// 写入后每个服务的条目；字符串是不能写的原因。
    entries: Value,
    /// 会明文写入密钥的服务。
    plaintext: &'static [&'static str],
    /// 全部移除之后的内容。
    removed: &'static str,
}

fn cases(iso: &Path) -> Vec<Case> {
    let home = iso.join("home");
    let devin = if cfg!(windows) {
        app_config_dir(iso).join("devin")
    } else {
        home.join(".config/devin")
    };
    let stdio =
        json!({"command": "npx", "args": ["-y", "files-mcp@1"], "env": {"LOG_LEVEL": "info"}});
    let with = |extra: Value, base: &Value| {
        let mut entry = base.clone();
        let object = entry.as_object_mut().unwrap();
        object.extend(extra.as_object().unwrap().clone());
        entry
    };
    let team = json!({"X-Team": "docs"});
    let (web, plain, events, reference) = (
        "https://mcp.example.invalid/mcp",
        "https://plain.example.invalid/mcp",
        "https://events.example.invalid/sse",
        "https://ref.example.invalid/mcp",
    );
    let bearer = |value: &str| json!({"Authorization": format!("Bearer {value}")});
    let refs = |value: &str| json!({"command": "refs-mcp", "env": {"SM156_KEY": value}});
    let no_headers = "Qoder IDE 的文档没有说明请求头写法，带请求头的服务先不写入";
    let ide = json!({
        "files": stdio,
        "search": no_headers,
        "plain": {"url": plain},
        "events": {"type": "sse", "url": events},
        "refenv": refs(KEY),
        "refweb": no_headers,
    });
    let cli = json!({
        "files": with(json!({"type": "stdio"}), &stdio),
        "search": {"type": "http", "url": web, "headers": team},
        "plain": {"type": "http", "url": plain},
        "events": {"type": "sse", "url": events},
        "refenv": with(json!({"type": "stdio"}), &refs("${SM156_KEY}")),
        "refweb": {"type": "http", "url": reference, "headers": bearer("${SM156_KEY}")},
    });
    let settings = "{\n  \"model\": \"auto\"\n}\n";
    let settings_after = "{\n  \"model\": \"auto\",\n  \"mcpServers\": {}\n}\n";
    vec![
        Case {
            target: "cursor",
            file: home.join(".cursor/mcp.json"),
            before: None,
            entries: json!({
                "files": with(json!({"type": "stdio"}), &stdio),
                "search": {"url": web, "headers": team},
                "plain": {"url": plain},
                "events": {"url": events},
                "refenv": with(json!({"type": "stdio"}), &refs("${env:SM156_KEY}")),
                "refweb": {"url": reference, "headers": bearer("${env:SM156_KEY}")},
            }),
            plaintext: &[],
            removed: EMPTY,
        },
        Case {
            target: "antigravity",
            file: home.join(".gemini/config/mcp_config.json"),
            before: Some(""),
            entries: json!({
                "files": stdio,
                "search": {"serverUrl": web, "headers": team},
                "plain": {"serverUrl": plain},
                "events": "Antigravity 只支持 Streamable HTTP，不能写入 SSE 服务",
                "refenv": refs(KEY),
                "refweb": {"serverUrl": reference, "headers": bearer(KEY)},
            }),
            plaintext: &["refenv", "refweb"],
            removed: EMPTY,
        },
        Case {
            target: "devin",
            file: devin.join("mcp_config.json"),
            before: None,
            entries: json!({
                "files": with(json!({"transport": "stdio"}), &stdio),
                "search": {"transport": "http", "url": web, "headers": team},
                "plain": {"transport": "http", "url": plain},
                "events": {"transport": "sse", "url": events},
                "refenv": with(json!({"transport": "stdio"}), &refs(KEY)),
                "refweb": {"transport": "http", "url": reference, "headers": bearer("${SM156_KEY}")},
            }),
            plaintext: &["refenv"],
            removed: EMPTY,
        },
        Case {
            target: "mimocode",
            file: home.join(".config/mimocode/mimocode.jsonc"),
            before: Some(MIMO),
            entries: json!({
                "files": {
                    "type": "local",
                    "command": ["npx", "-y", "files-mcp@1"],
                    "environment": {"LOG_LEVEL": "info"},
                    "enabled": true
                },
                "search": {"type": "remote", "url": web, "headers": team, "enabled": true},
                "plain": {"type": "remote", "url": plain, "enabled": true},
                "events": {"type": "remote", "url": events, "enabled": true},
                "refenv": {
                    "type": "local",
                    "command": ["refs-mcp"],
                    "environment": {"SM156_KEY": "{env:SM156_KEY}"},
                    "enabled": true
                },
                "refweb": {
                    "type": "remote",
                    "url": reference,
                    "headers": bearer("{env:SM156_KEY}"),
                    "enabled": true
                },
            }),
            plaintext: &[],
            removed: MIMO,
        },
        Case {
            target: "alma",
            file: home.join(".config/alma/mcp.json"),
            before: None,
            entries: json!({
                "files": stdio,
                "search": {"url": web, "headers": team},
                "plain": {"url": plain},
                "events": {"transport": "sse", "url": events},
                "refenv": refs(KEY),
                "refweb": {"url": reference, "headers": bearer(KEY)},
            }),
            plaintext: &["refenv", "refweb"],
            removed: EMPTY,
        },
        Case {
            target: "qoder.ide",
            file: home.join(".qoder/mcp.json"),
            before: Some("{\n  \"mcpServers\": {}\n}"),
            entries: ide.clone(),
            plaintext: &["refenv"],
            removed: "{\n  \"mcpServers\": {}\n}",
        },
        Case {
            target: "qoder.cli",
            file: home.join(".qoder/settings.json"),
            before: Some(settings),
            entries: cli.clone(),
            plaintext: &[],
            removed: settings_after,
        },
        Case {
            target: "qoderCn.ide",
            file: home.join(".qoder-cn/mcp.json"),
            before: Some("{\n  \"mcpServers\": {}\n}"),
            entries: ide,
            plaintext: &["refenv"],
            removed: "{\n  \"mcpServers\": {}\n}",
        },
        Case {
            target: "qoderCn.cli",
            file: home.join(".qoder-cn/settings.json"),
            before: Some(settings),
            entries: cli,
            plaintext: &[],
            removed: settings_after,
        },
        Case {
            target: "kiro",
            file: home.join(".kiro/settings/mcp.json"),
            before: None,
            entries: json!({
                "files": stdio,
                "search": {"url": web, "headers": team},
                "plain": {"url": plain},
                "events": "Kiro 的文档没有说明支持 SSE，先不写入",
                "refenv": refs("${SM156_KEY}"),
                "refweb": {"url": reference, "headers": bearer("${SM156_KEY}")},
            }),
            plaintext: &[],
            removed: EMPTY,
        },
    ]
}

/// 八个工具都装了，资源库里有六个服务。
fn machine(temp: &Path) -> PathBuf {
    let iso = ready_instance(temp);
    for case in cases(&iso) {
        fs::create_dir_all(case.file.parent().unwrap()).unwrap();
        if let Some(text) = case.before {
            write_file(&case.file, text);
        }
    }
    // 技能目录存在才认得出 Kiro；Devin 还留着没有 MCP 的旧配置。
    fs::create_dir_all(iso.join("home/.kiro/skills")).unwrap();
    let devin = cases(&iso).remove(2).file;
    write_file(
        &devin.with_file_name("config.json"),
        "{\"theme\": \"dark\"}\n",
    );
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "files": {"command": "npx", "args": ["-y", "files-mcp@1"], "env": {"LOG_LEVEL": "info"}},
            "search": {"type": "http", "url": "https://mcp.example.invalid/mcp", "headers": {"X-Team": "docs"}},
            "plain": {"type": "http", "url": "https://plain.example.invalid/mcp"},
            "events": {"type": "sse", "url": "https://events.example.invalid/sse"},
            "refenv": {"command": "refs-mcp", "env": {"SM156_KEY": "${SM156_KEY}"}},
            "refweb": {
                "type": "http",
                "url": "https://ref.example.invalid/mcp",
                "headers": {"Authorization": "Bearer ${SM156_KEY}"}
            }
        }}),
    );
    iso
}

fn with_key(iso: &Path, args: &[&str], confirmed: bool) -> Value {
    let all = [&["library-mcp-distribute"], args, &["--json"]].concat();
    let call = || run_with_env(&all, iso, &[("SM156_KEY", KEY)]);
    let output = if confirmed {
        confirm::write(call)
    } else {
        call()
    };
    json_stdout(&output, "library-mcp-distribute")
}

/// 文件里的服务段，注释不算。
fn section(case: &Case) -> Value {
    let text = fs::read_to_string(&case.file).unwrap();
    let root = skill_sync_manager_lib::json_edit::parse(&text).unwrap();
    let key = if case.target == "mimocode" {
        "mcp"
    } else {
        "mcpServers"
    };
    root[key].clone()
}

#[test]
fn every_tool_gets_entries_in_its_own_format() {
    let temp = tempfile::tempdir().unwrap();
    let iso = machine(temp.path());
    let cases = cases(&iso);
    let pairs: Vec<(String, &Case, &str)> = cases
        .iter()
        .flat_map(|case| SERVERS.map(|server| (format!("{server}={}", case.target), case, server)))
        .collect();
    let args: Vec<&str> = pairs
        .iter()
        .flat_map(|(pair, ..)| ["--target", pair])
        .collect();

    let planned = with_key(&iso, &args, false);
    let mut selects = Vec::new();
    for (pair, case, server) in &pairs {
        let id = pair.replace('=', "@");
        let shown = item(&planned, &id);
        if let Some(reason) = case.entries[server].as_str() {
            assert_eq!(shown["status"], "blocked", "{shown}");
            assert_eq!(shown["reason"], reason, "{id}");
            continue;
        }
        assert_eq!(shown["status"], "ready", "{shown}");
        let plaintext = case.plaintext.contains(server);
        assert_eq!(shown["defaultSelected"], !plaintext, "{shown}");
        let field = match *server {
            "refenv" => "env.SM156_KEY",
            _ => "headers.Authorization",
        };
        let expected = if plaintext {
            json!([field])
        } else {
            Value::Null
        };
        assert_eq!(shown["plaintextFields"], expected, "{shown}");
        assert_eq!(shown["warning"].is_string(), plaintext, "{shown}");
        if plaintext {
            selects.push(id);
        }
    }
    assert!(!planned.to_string().contains(KEY));

    let id = planned["previewId"].as_str().unwrap();
    let mut confirmed = [&args[..], &["--preview-id", id]].concat();
    confirmed.extend(selects.iter().flat_map(|id| ["--select", id]));
    let done = with_key(&iso, &confirmed, true);
    assert_eq!(
        done["summary"],
        json!({"succeeded": 54, "skipped": 6, "failed": 0}),
        "{done}"
    );
    assert!(!done.to_string().contains(KEY));
    for case in &cases {
        let mut expected = case.entries.clone();
        let entries = expected.as_object_mut().unwrap();
        entries.retain(|_, entry| entry.is_object());
        if case.target == "mimocode" {
            let mine = json!({"type": "local", "command": ["mine-mcp"], "enabled": true});
            entries.insert("mine".into(), mine);
        }
        assert_eq!(section(case), expected, "{}", case.target);
    }

    // 再看一次全都是最新的；扫描能认出和资源库里的是同一个服务。
    let again = with_key(&iso, &args, false);
    for (pair, case, server) in &pairs {
        let shown = item(&again, &pair.replace('=', "@"));
        let expected = if case.entries[server].is_string() {
            "blocked"
        } else {
            "unchanged"
        };
        assert_eq!(shown["status"], expected, "{shown}");
    }
    let scan = scan_mcp(&iso);
    assert_eq!(scan["warnings"], json!([]), "{scan}");
    for server in ["files", "search", "plain", "events"] {
        let candidates = scan["candidates"].as_array().unwrap().iter();
        let found: Vec<&Value> = candidates.filter(|found| found["name"] == server).collect();
        assert_eq!(found.len(), 1, "{server} 应合并成一个候选：{scan}");
        assert_eq!(found[0]["library"], "same", "{server}：{}", found[0]);
        let sources: BTreeSet<&str> = found[0]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|source| source["target"].as_str().unwrap())
            .collect();
        let written = cases.iter().filter(|case| case.entries[server].is_object());
        assert_eq!(
            sources,
            written.map(|case| case.target).collect(),
            "{server}"
        );
    }

    let written = pairs
        .iter()
        .filter(|(_, case, server)| case.entries[server].is_object());
    let written: Vec<(&str, String)> = written
        .map(|(pair, ..)| (pair.as_str(), pair.replace('=', "@")))
        .collect();
    let removes: Vec<&str> = written
        .iter()
        .flat_map(|(pair, _)| ["--remove", pair])
        .collect();
    let selects: Vec<&str> = written
        .iter()
        .flat_map(|(_, id)| ["--select", id.as_str()])
        .collect();
    let done = confirm_preview(&iso, &removes, &preview(&iso, &removes), &selects);
    assert_eq!(done["summary"]["succeeded"], 54, "{done}");
    for case in &cases {
        let text = fs::read_to_string(&case.file).unwrap();
        assert_eq!(text, case.removed, "{}", case.target);
    }
}

#[test]
fn the_ide_and_the_cli_of_qoder_are_separate_targets() {
    let temp = tempfile::tempdir().unwrap();
    let iso = machine(temp.path());
    let settings = iso.join("home/.qoder/settings.json");
    let before = fs::read_to_string(&settings).unwrap();
    let args = ["--target", "files=qoder.ide"];
    let planned = preview(&iso, &args);
    assert_eq!(item(&planned, "files@qoder.ide")["targetName"], "Qoder IDE");
    confirm_preview(&iso, &args, &planned, &[]);
    assert!(read_json(&iso.join("home/.qoder/mcp.json"))["mcpServers"]["files"].is_object());
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        before,
        "命令行版的配置不该动"
    );

    let refused = distribute(&iso, &["--target", "files=qoder"]);
    assert!(!refused.status.success());
    assert!(
        stderr_text(&refused).contains("Qoder 有几份 MCP 配置，请写明 qoder.ide 或 qoder.cli"),
        "{}",
        stderr_text(&refused)
    );
}

/// 旧配置里的服务由新版 Devin 启动时自己搬到 mcp_config.json；还没搬完就不抢在前面写。
#[test]
fn devin_with_unmigrated_servers_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let iso = machine(temp.path());
    let config = cases(&iso).remove(2).file;
    let old = config.with_file_name("config.json");
    fs::write(&old, "{\"mcpServers\": {\"mine\": {\"command\": \"x\"}}}\n").unwrap();
    let args = ["--target", "files=devin"];
    let planned = preview(&iso, &args);
    let shown = item(&planned, "files@devin");
    assert_eq!(shown["status"], "blocked", "{shown}");
    assert_eq!(
        shown["reason"],
        "Devin CLI 还没把旧配置 config.json 里的 MCP 服务搬到 mcp_config.json；先启动一次新版再写入"
    );
    assert!(!config.exists());

    write_file(&config, "{}\n");
    let planned = preview(&iso, &args);
    assert_eq!(
        item(&planned, "files@devin")["status"],
        "ready",
        "{planned}"
    );
}

/// 写进 Antigravity 和 Devin 的服务，真实程序能列出来：断网、只能写隔离根目录，不调用模型。
#[cfg(target_os = "macos")]
#[test]
fn real_antigravity_and_devin_list_the_written_servers() {
    use harness_program::{find_on_path, run_real_harness};
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    fs::create_dir_all(iso.join("work")).unwrap();
    for dir in ["home/.gemini/config", "home/.config/devin"] {
        fs::create_dir_all(iso.join(dir)).unwrap();
    }
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "t4-stdio": {"command": "/nonexistent/sm156-server", "args": ["--stdio"]},
            "t4-http": {"type": "http", "url": "http://127.0.0.1:9/mcp"}
        }}),
    );
    let list = |program: &str, target: &str, args: &[&str]| {
        let Some(binary) = find_on_path(program) else {
            eprintln!("未验证：本机 PATH 中没有 {program}");
            return None;
        };
        let pairs = ["t4-stdio", "t4-http"].map(|server| format!("{server}={target}"));
        let targets = ["--target", &pairs[0], "--target", &pairs[1]];
        let done = confirm_preview(&iso, &targets, &preview(&iso, &targets), &[]);
        assert_eq!(done["summary"]["succeeded"], 2, "{done}");
        let (ok, stdout, stderr) = run_real_harness(&binary, args, &iso);
        assert!(ok, "{program} {args:?} 失败：{stdout}{stderr}");
        Some(stdout)
    };

    if let Some(listed) = list("agy", "antigravity", &["mcp", "list"]) {
        let rows: Vec<String> = listed
            .lines()
            .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        for row in [
            "t4-http http enabled http://127.0.0.1:9/mcp",
            "t4-stdio stdio enabled /nonexistent/sm156-server --stdio",
        ] {
            assert!(rows.iter().any(|line| line == row), "{listed}");
        }
    }
    let args = ["mcp", "list", "--json", "--process-model", "in-process"];
    if let Some(listed) = list("devin", "devin", &args) {
        let listed: Value = serde_json::from_str(&listed).unwrap();
        let shown = |name: &str| {
            let mut servers = listed.as_array().unwrap().iter();
            let found = servers.find(|server| server["name"] == name);
            let server = found.unwrap_or_else(|| panic!("应列出 {name}：{listed}"));
            ["enabled", "transport", "command", "args", "url"].map(|key| server[key].clone())
        };
        assert_eq!(
            json!(shown("t4-stdio")),
            json!([
                true,
                "stdio",
                "/nonexistent/sm156-server",
                ["--stdio"],
                null
            ])
        );
        assert_eq!(
            json!(shown("t4-http")),
            json!([true, "http", null, [], "http://127.0.0.1:9/mcp"])
        );
    }
}
