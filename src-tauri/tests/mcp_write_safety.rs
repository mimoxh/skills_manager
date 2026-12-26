//! MCP 写入安全验收：用户在工具里手改的字段在更新后保留；OpenCode 2.x 的 mcp.servers 结构；
//! 扫描展示停用状态与导入后留不住的字段；环境变量引用按各工具的展开写法写入；
//! 安装后移除恢复文件原字节；空文件与带 BOM 的配置按空配置处理。
//!
//! 只通过真实程序的 CLI 验收，Harness 配置都在隔离用户目录里合成。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/native_path.rs"]
mod native_path;

#[path = "support/mcp_cli.rs"]
mod mcp_cli;

use mcp_cli::{
    add_agent, add_library_mcp, app_config_dir, confirm_preview, item, preview, ready_instance,
    run, scan_mcp, stderr_text, write_file,
};
use native_path::native;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap();
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .unwrap_or_else(|error| panic!("{} 应为合法 JSON：{error}", path.display()))
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn files_v1() -> Value {
    json!({"mcpServers": {"files": {
        "command": "npx",
        "args": ["-y", "files-mcp@1"]
    }}})
}

fn files_v2() -> Value {
    json!({"mcpServers": {"files": {
        "command": "npx",
        "args": ["-y", "files-mcp@2"]
    }}})
}

fn distribute_files(iso: &Path, extra: &[&str]) -> Value {
    let targets = [
        "--target",
        "files=opencode",
        "--target",
        "files=codex",
        "--target",
        "files=claudeCode",
        "--target",
        "files=trae",
    ];
    let planned = preview(iso, &targets);
    confirm_preview(iso, &targets, &planned, extra)
}

/// 更新不碰用户在工具里手改的字段：opencode 的 enabled/timeout、codex 的 enabled/startup_timeout_sec、
/// claude 的 timeout、trae 的 disabled 都原样保留，只有 args 升到 @2。
#[test]
fn an_update_keeps_what_the_user_changed_in_the_tool() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");

    add_library_mcp(&iso, &files_v1());
    add_agent(&iso, &["claudeCode"]);
    add_agent(&iso, &["opencode"]);
    add_agent(&iso, &["codex"]);
    add_agent(&iso, &["trae"]);

    let done = distribute_files(&iso, &[]);
    for target in ["opencode", "codex", "claudeCode", "trae"] {
        assert_eq!(
            item(&done, &format!("files@{target}"))["result"],
            "succeeded",
            "{done}"
        );
    }

    let opencode_config = native(home.join(".config/opencode/opencode.json"));
    let codex_config = native(home.join(".codex/config.toml"));
    let claude_config = home.join(".claude.json");
    let trae_config = native(app_config_dir(&iso).join("Trae/User/mcp.json"));

    // 用户在四个工具里各自手改。
    let mut opencode = read_json(&opencode_config);
    opencode["mcp"]["files"]["enabled"] = json!(false);
    opencode["mcp"]["files"]["timeout"] = json!(90000);
    write_json(&opencode_config, &opencode);

    let codex_text = fs::read_to_string(&codex_config).unwrap();
    let header = "[mcp_servers.files]\n";
    assert!(
        codex_text.contains(header),
        "codex 应有 files 表：\n{codex_text}"
    );
    let edited = codex_text.replacen(
        header,
        &format!("{header}enabled = false\nstartup_timeout_sec = 90\n"),
        1,
    );
    fs::write(&codex_config, edited).unwrap();

    let mut claude = read_json(&claude_config);
    claude["mcpServers"]["files"]["timeout"] = json!(600000);
    write_json(&claude_config, &claude);

    let mut trae = read_json(&trae_config);
    trae["mcpServers"]["files"]["disabled"] = json!(true);
    write_json(&trae_config, &trae);

    // 资源库里的条目换成 files-mcp@2，更新四个目标。
    let removed = confirm::write(|| run(&["remove-library-mcp", "files", "--json"], &iso));
    assert!(
        removed.status.success(),
        "remove-library-mcp 失败：\n{}",
        stderr_text(&removed)
    );
    add_library_mcp(&iso, &files_v2());

    let targets = [
        "--target",
        "files=opencode",
        "--target",
        "files=codex",
        "--target",
        "files=claudeCode",
        "--target",
        "files=trae",
    ];
    let planned = preview(&iso, &targets);
    for target in ["opencode", "codex", "claudeCode", "trae"] {
        assert_eq!(
            item(&planned, &format!("files@{target}"))["action"],
            "update",
            "{planned}"
        );
    }
    let done = confirm_preview(&iso, &targets, &planned, &[]);
    for target in ["opencode", "codex", "claudeCode", "trae"] {
        assert_eq!(
            item(&done, &format!("files@{target}"))["result"],
            "succeeded",
            "{done}"
        );
    }

    let opencode = read_json(&opencode_config);
    assert_eq!(
        opencode["mcp"]["files"]["command"],
        json!(["npx", "-y", "files-mcp@2"]),
        "opencode args 应升到 @2：{opencode}"
    );
    assert_eq!(
        opencode["mcp"]["files"]["enabled"],
        json!(false),
        "用户停用应保留"
    );
    assert_eq!(
        opencode["mcp"]["files"]["timeout"],
        json!(90000),
        "用户 timeout 应保留"
    );

    let codex: toml::Value = toml::from_str(&fs::read_to_string(&codex_config).unwrap()).unwrap();
    let entry = &codex["mcp_servers"]["files"];
    assert_eq!(
        entry["args"],
        toml::Value::Array(vec!["-y".into(), "files-mcp@2".into()]),
        "codex args 应升到 @2：{entry}"
    );
    assert_eq!(
        entry["enabled"].as_bool(),
        Some(false),
        "codex 用户停用应保留"
    );
    assert_eq!(
        entry["startup_timeout_sec"].as_integer(),
        Some(90),
        "codex 用户 startup_timeout_sec 应保留"
    );

    let claude = read_json(&claude_config);
    assert_eq!(
        claude["mcpServers"]["files"]["args"],
        json!(["-y", "files-mcp@2"]),
        "claude args 应升到 @2"
    );
    assert_eq!(
        claude["mcpServers"]["files"]["timeout"],
        json!(600000),
        "claude 用户 timeout 应保留"
    );

    let trae = read_json(&trae_config);
    assert_eq!(
        trae["mcpServers"]["files"]["args"],
        json!(["-y", "files-mcp@2"]),
        "trae args 应升到 @2"
    );
    assert_eq!(
        trae["mcpServers"]["files"]["disabled"],
        json!(true),
        "trae 用户 disabled 应保留"
    );
}

/// OpenCode 2.x 的配置：mcp.servers 里的条目能扫出来；新写的条目进 mcp.servers 且不带 enabled；
/// 往这个文件写 SSE 服务被拦下，原因写明 SSE。
#[test]
fn opencode_v2_files_are_read_and_written_in_their_own_structure() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");

    let opencode_config = native(home.join(".config/opencode/opencode.json"));
    write_file(
        &opencode_config,
        r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "docs": {
        "type": "remote",
        "url": "https://docs-sm156.example.invalid/mcp"
      }
    }
  }
}
"#,
    );
    add_agent(&iso, &["opencode"]);

    let scan = scan_mcp(&iso);
    let candidates = scan["candidates"].as_array().expect("应有 candidates");
    assert_eq!(candidates.len(), 1, "只扫出 docs：{scan}");
    assert_eq!(candidates[0]["name"], "docs", "{scan}");

    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "notes": {"command": "npx", "args": ["-y", "notes-mcp"]},
            "events": {"type": "sse", "url": "https://events-sm156.example.invalid/sse"}
        }}),
    );

    let planned = preview(&iso, &["--target", "notes=opencode"]);
    let done = confirm_preview(&iso, &["--target", "notes=opencode"], &planned, &[]);
    assert_eq!(
        item(&done, "notes@opencode")["result"],
        "succeeded",
        "{done}"
    );

    let written = read_json(&opencode_config);
    let notes = &written["mcp"]["servers"]["notes"];
    assert_eq!(notes["type"], "local", "新条目进 mcp.servers：{written}");
    assert_eq!(
        notes["command"],
        json!(["npx", "-y", "notes-mcp"]),
        "{written}"
    );
    assert!(
        notes.get("enabled").is_none(),
        "V2 新条目不带 enabled：{written}"
    );
    assert!(
        written["mcp"]["servers"]["docs"]["url"].is_string(),
        "原有 docs 不动：{written}"
    );

    let planned = preview(&iso, &["--target", "events=opencode"]);
    let events = item(&planned, "events@opencode");
    assert_eq!(events["status"], "blocked", "SSE 应被拦下：{events}");
    assert!(
        events["reason"].as_str().is_some_and(|r| r.contains("SSE")),
        "原因应写明 SSE：{events}"
    );
    assert!(
        read_json(&opencode_config)["mcp"]["servers"]
            .get("events")
            .is_none(),
        "被拦的 SSE 不得写入"
    );
}

/// 扫描展示停用状态与导入后留不住的字段；不支持的传输不进候选、出现在警告里且不泄露值。
#[test]
fn scan_shows_disabled_servers_and_what_will_not_be_imported() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");

    let codex_config = native(home.join(".codex/config.toml"));
    write_file(
        &codex_config,
        "[mcp_servers.alpha]\ncommand = \"alpha-mcp\"\nenabled = false\ncwd = \"/opt/sm156-alpha\"\n",
    );
    let claude_config = home.join(".claude.json");
    write_file(
        &claude_config,
        "{\n  \"mcpServers\": {\n    \"wsrv\": {\n      \"type\": \"ws\",\n      \"url\": \"wss://ws-sm156-secret-path.example.invalid/socket\"\n    }\n  }\n}\n",
    );
    add_agent(&iso, &["codex"]);
    add_agent(&iso, &["claudeCode"]);

    let scan = scan_mcp(&iso);
    let candidates = scan["candidates"].as_array().expect("应有 candidates");
    let alpha = candidates
        .iter()
        .find(|c| c["name"] == "alpha")
        .unwrap_or_else(|| panic!("应有 alpha 候选：{scan}"));
    assert_eq!(
        alpha["sources"][0]["disabled"],
        json!(true),
        "codex enabled=false 应展示为停用：{alpha}"
    );
    assert!(
        alpha["dropped"]
            .as_array()
            .is_some_and(|d| d.iter().any(|x| x == "cwd")),
        "dropped 应含 cwd：{alpha}"
    );
    assert!(
        candidates.iter().all(|c| c["name"] != "wsrv"),
        "ws 服务不得成为候选：{scan}"
    );
    let warnings = scan["warnings"].as_array().expect("应有 warnings");
    let warning = warnings
        .iter()
        .filter_map(|w| w.as_str())
        .find(|w| w.contains("wsrv"))
        .unwrap_or_else(|| panic!("警告应提到 wsrv：{scan}"));
    assert!(warning.contains("ws"), "警告应写明传输方式：{warning}");
    assert!(
        warning.contains("暂不支持"),
        "警告应写明暂不支持：{warning}"
    );
    for w in warnings.iter().filter_map(|w| w.as_str()) {
        assert!(
            !w.contains("ws-sm156-secret-path") && !w.contains("/opt/sm156-alpha"),
            "警告不得泄露任何字段的值：{w}"
        );
    }
}

/// 资源库里的引用按各工具的展开写法写入：claude 的 ${…}、opencode 的 {env:…}、
/// codex 的 bearer_token_env_var 与 env_http_headers；扫回来合并成一个与资源库一致的候选。
#[test]
fn references_are_written_the_way_each_tool_expands_them() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");

    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"refs": {
            "type": "http",
            "url": "https://refs-sm156.example.invalid/mcp",
            "headers": {
                "Authorization": "Bearer ${SM156_T}",
                "X-Key": "${SM156_K}"
            }
        }}}),
    );
    add_agent(&iso, &["claudeCode"]);
    add_agent(&iso, &["opencode"]);
    add_agent(&iso, &["codex"]);

    let targets = [
        "--target",
        "refs=claudeCode",
        "--target",
        "refs=opencode",
        "--target",
        "refs=codex",
    ];
    let planned = preview(&iso, &targets);
    let done = confirm_preview(&iso, &targets, &planned, &[]);
    for target in ["claudeCode", "opencode", "codex"] {
        assert_eq!(
            item(&done, &format!("refs@{target}"))["result"],
            "succeeded",
            "{done}"
        );
    }

    let claude = read_json(&home.join(".claude.json"));
    assert_eq!(
        claude["mcpServers"]["refs"]["headers"]["Authorization"],
        json!("Bearer ${SM156_T}"),
        "claude 保持 ${{…}} 写法：{claude}"
    );
    assert_eq!(
        claude["mcpServers"]["refs"]["headers"]["X-Key"],
        json!("${SM156_K}"),
        "{claude}"
    );

    let opencode = read_json(&native(home.join(".config/opencode/opencode.json")));
    assert_eq!(
        opencode["mcp"]["refs"]["headers"]["Authorization"],
        json!("Bearer {env:SM156_T}"),
        "opencode 用 {{env:…}} 写法：{opencode}"
    );
    assert_eq!(
        opencode["mcp"]["refs"]["headers"]["X-Key"],
        json!("{env:SM156_K}"),
        "{opencode}"
    );

    let codex: toml::Value =
        toml::from_str(&fs::read_to_string(native(home.join(".codex/config.toml"))).unwrap())
            .unwrap();
    let entry = &codex["mcp_servers"]["refs"];
    assert_eq!(
        entry["bearer_token_env_var"].as_str(),
        Some("SM156_T"),
        "codex 用 bearer_token_env_var：{entry}"
    );
    assert_eq!(
        entry["env_http_headers"]["X-Key"].as_str(),
        Some("SM156_K"),
        "codex 其他引用用 env_http_headers：{entry}"
    );
    assert!(
        entry.get("http_headers").is_none(),
        "两个请求头都是引用，不应有 http_headers：{entry}"
    );

    let scan = scan_mcp(&iso);
    let candidates = scan["candidates"].as_array().expect("应有 candidates");
    let matching: Vec<&Value> = candidates.iter().filter(|c| c["name"] == "refs").collect();
    assert_eq!(matching.len(), 1, "三处副本应合并成一个候选：{scan}");
    assert_eq!(
        matching[0]["sources"].as_array().map(|s| s.len()),
        Some(3),
        "三个来源：{scan}"
    );
    assert_eq!(
        matching[0]["library"], "same",
        "扫回来应与资源库一致：{scan}"
    );
}

/// OpenCode 的 jsonc 里有注释掉的服务与行尾注释：安装再移除后文件恢复原字节。
#[test]
fn removing_a_server_keeps_the_comments_around_it() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");

    let original = "{\n  // 主题：用户注释\n  \"theme\": \"system\",\n  \"mcp\": {\n    // \"old\": { \"type\": \"local\", \"command\": [\"old-mcp\"] },\n    \"mine\": { \"type\": \"local\", \"command\": [\"mine\"] } // 我自己的服务\n  }\n}\n";
    let opencode_config = native(home.join(".config/opencode/opencode.jsonc"));
    write_file(&opencode_config, original);
    add_agent(&iso, &["opencode"]);

    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"alpha": {"command": "npx", "args": ["-y", "alpha-mcp"]}}}),
    );
    let planned = preview(&iso, &["--target", "alpha=opencode"]);
    let done = confirm_preview(&iso, &["--target", "alpha=opencode"], &planned, &[]);
    assert_eq!(
        item(&done, "alpha@opencode")["result"],
        "succeeded",
        "{done}"
    );
    let installed = "{\n  // 主题：用户注释\n  \"theme\": \"system\",\n  \"mcp\": {\n    // \"old\": { \"type\": \"local\", \"command\": [\"old-mcp\"] },\n    \"mine\": { \"type\": \"local\", \"command\": [\"mine\"] }, // 我自己的服务\n    \"alpha\": {\n      \"type\": \"local\",\n      \"command\": [\n        \"npx\",\n        \"-y\",\n        \"alpha-mcp\"\n      ],\n      \"enabled\": true\n    }\n  }\n}\n";
    assert_eq!(
        fs::read_to_string(&opencode_config).unwrap(),
        installed,
        "写入后注释应留在 mine 的行上"
    );

    let remove_args = ["--remove", "alpha=opencode"];
    let planned = preview(&iso, &remove_args);
    let done = confirm_preview(
        &iso,
        &remove_args,
        &planned,
        &["--select", "alpha@opencode"],
    );
    assert_eq!(
        item(&done, "alpha@opencode")["result"],
        "succeeded",
        "{done}"
    );
    assert_eq!(
        fs::read_to_string(&opencode_config).unwrap(),
        original,
        "安装再移除应恢复原字节"
    );
}

/// 0 字节与只带 BOM 的空配置都按空配置对待：扫描没有警告，写入正常且 BOM 保留。
#[test]
fn an_empty_or_bom_config_reads_as_an_empty_config() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");

    let claude_config = home.join(".claude.json");
    write_file(&claude_config, "");
    add_agent(&iso, &["claudeCode"]);

    let scan = scan_mcp(&iso);
    assert_eq!(
        scan["warnings"],
        json!([]),
        "0 字节配置扫描不得有警告：{scan}"
    );

    add_library_mcp(
        &iso,
        &json!({"mcpServers": {
            "alpha": {"command": "npx", "args": ["-y", "alpha-mcp"]},
            "beta": {"command": "npx", "args": ["-y", "beta-mcp"]}
        }}),
    );
    let planned = preview(&iso, &["--target", "alpha=claudeCode"]);
    let done = confirm_preview(&iso, &["--target", "alpha=claudeCode"], &planned, &[]);
    assert_eq!(
        item(&done, "alpha@claudeCode")["result"],
        "succeeded",
        "{done}"
    );
    assert!(read_json(&claude_config)["mcpServers"]["alpha"].is_object());

    // 带 BOM 的空配置。
    fs::write(&claude_config, "\u{feff}{\"mcpServers\":{}}").unwrap();
    let scan = scan_mcp(&iso);
    assert_eq!(
        scan["warnings"],
        json!([]),
        "BOM 空配置扫描不得有警告：{scan}"
    );
    let planned = preview(&iso, &["--target", "beta=claudeCode"]);
    let done = confirm_preview(&iso, &["--target", "beta=claudeCode"], &planned, &[]);
    assert_eq!(
        item(&done, "beta@claudeCode")["result"],
        "succeeded",
        "{done}"
    );
    let bytes = fs::read(&claude_config).unwrap();
    assert_eq!(
        &bytes[..3],
        &[0xEF, 0xBB, 0xBF],
        "写入后 BOM 应保留：{:02x?}",
        &bytes[..8.min(bytes.len())]
    );
    assert!(read_json(&claude_config)["mcpServers"]["beta"].is_object());
}
