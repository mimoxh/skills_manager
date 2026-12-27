//! 批次 2 扫描验收：每个声明了 MCP 配置的工具都只读扫描；后生效的文件覆盖同名；
//! 停用、引用、dropped 字段照实展示；损坏文件只报位置不泄露内容。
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

use mcp_cli::{app_config_dir, run, scan_mcp, single_instance, write_file};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn home(iso: &Path) -> PathBuf {
    iso.join("home")
}

/// Devin 的配置目录：Windows 在 %APPDATA%/devin，其他平台在 ~/.config/devin。
fn devin_config_dir(iso: &Path) -> PathBuf {
    if cfg!(windows) {
        app_config_dir(iso).join("devin")
    } else {
        home(iso).join(".config/devin")
    }
}

/// 合成各工具的安装痕迹（含技能目录），让自动识别找到它们。
fn detect_dirs(iso: &Path, kinds: &[&str]) {
    let home = home(iso);
    for kind in kinds {
        let dir = match *kind {
            "cursor" => home.join(".cursor"),
            "antigravity" => home.join(".gemini/config"),
            "devin" => devin_config_dir(iso),
            "mimocode" => home.join(".config/mimocode"),
            "alma" => home.join(".config/alma"),
            "qoder" => home.join(".qoder"),
            "qoderCn" => home.join(".qoder-cn"),
            "dsh" => home.join(".dsh"),
            "kiro" => home.join(".kiro"),
            "hermes" => home.join(".hermes"),
            "opencode" => home.join(".config/opencode"),
            "claudeCode" => home.join(".claude"),
            "codex" => home.join(".codex"),
            other => panic!("未覆盖 {other}"),
        };
        std::fs::create_dir_all(&dir).unwrap();
    }
    // kiro 与 hermes 要技能目录确实存在才算识别到。
    for kind in kinds {
        if matches!(*kind, "kiro" | "hermes") {
            std::fs::create_dir_all(home.join(format!(".{kind}")).join("skills")).unwrap();
        }
    }
}

fn candidate<'a>(scan: &'a Value, name: &str) -> &'a Value {
    scan["candidates"]
        .as_array()
        .unwrap_or_else(|| panic!("应有 candidates：{scan}"))
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("应有候选 {name}：{scan}"))
}

fn no_warnings(scan: &Value) {
    assert_eq!(
        scan["warnings"].as_array().map(Vec::len),
        Some(0),
        "不应有警告：{scan}"
    );
}

#[test]
fn cursor_is_scanned_with_dollar_env_references() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["cursor"]);
    write_file(
        &home(&iso).join(".cursor/mcp.json"),
        "{\n  \"mcpServers\": {\n    \"cur\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"cur-pkg@1.2.0\"],\n      \"env\": { \"CUR_KEY\": \"${env:CUR_K}\" }\n    }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let cur = candidate(&scan, "cur");
    assert_eq!(cur["transport"], json!("stdio"));
    assert_eq!(cur["command"], json!("npx"));
    assert_eq!(cur["args"], json!(["-y", "cur-pkg@1.2.0"]));
    assert_eq!(cur["env"], json!({"CUR_KEY": "${CUR_K}"}));
    assert_eq!(cur["sources"].as_array().unwrap().len(), 1);
    assert_eq!(cur["sources"][0]["harnessName"], json!("Cursor"));
    assert_eq!(cur["sources"][0]["target"], json!("cursor"));
}

#[test]
fn antigravity_reads_server_url_and_url_alias() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["antigravity"]);
    write_file(
        &home(&iso).join(".gemini/config/mcp_config.json"),
        "{\n  \"mcpServers\": {\n    \"a-one\": { \"serverUrl\": \"https://a-sm156.example.invalid/mcp\" },\n    \"b-two\": { \"url\": \"https://b-sm156.example.invalid/mcp\" }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    for (name, url) in [
        ("a-one", "https://a-sm156.example.invalid/mcp"),
        ("b-two", "https://b-sm156.example.invalid/mcp"),
    ] {
        let c = candidate(&scan, name);
        assert_eq!(c["url"], json!(url), "{name}");
        assert_eq!(c["transport"], json!("http"), "{name}");
        assert_eq!(c["sources"][0]["target"], json!("antigravity"), "{name}");
    }
}

#[test]
fn devin_reads_jsonc_comments_trailing_commas_sse_and_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["devin"]);
    write_file(
        &devin_config_dir(&iso).join("mcp_config.json"),
        "{\n  // devin 的注释\n  \"mcpServers\": {\n    \"dv\": {\n      \"transport\": \"sse\",\n      \"url\": \"https://dv-sm156.example.invalid/sse\",\n      \"disabled\": true,\n    },\n  },\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let dv = candidate(&scan, "dv");
    assert_eq!(dv["transport"], json!("sse"));
    assert_eq!(dv["url"], json!("https://dv-sm156.example.invalid/sse"));
    assert_eq!(dv["sources"][0]["disabled"], json!(true));
    assert_eq!(dv["sources"][0]["target"], json!("devin"));
}

#[test]
fn mimocode_later_file_wins_and_brace_references_are_read() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["mimocode"]);
    let dir = home(&iso).join(".config/mimocode");
    write_file(
        &dir.join("config.json"),
        "{\n  \"mcp\": {\n    \"mm\": { \"type\": \"local\", \"command\": [\"npx\", \"mm-old\"] }\n  }\n}\n",
    );
    write_file(
        &dir.join("mimocode.jsonc"),
        "{\n  // jsonc 后生效\n  \"mcp\": {\n    \"mm\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"mm-new@2\"],\n      \"environment\": { \"MM_KEY\": \"{env:MM_K}\" }\n    }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let mm = candidate(&scan, "mm");
    assert_eq!(mm["command"], json!("npx"), "jsonc 应覆盖 config.json");
    assert_eq!(mm["args"], json!(["-y", "mm-new@2"]));
    assert_eq!(mm["env"], json!({"MM_KEY": "${MM_K}"}));
    assert_eq!(
        mm["sources"].as_array().unwrap().len(),
        1,
        "同名覆盖后只剩一个来源"
    );
    assert!(
        mm["sources"][0]["configPath"]
            .as_str()
            .unwrap()
            .ends_with("mimocode.jsonc"),
        "来源应是 jsonc：{mm}"
    );
}

#[test]
fn alma_is_scanned() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["alma"]);
    write_file(
        &home(&iso).join(".config/alma/mcp.json"),
        "{\n  \"mcpServers\": {\n    \"al\": { \"command\": \"al-mcp\", \"args\": [] }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let al = candidate(&scan, "al");
    assert_eq!(al["command"], json!("al-mcp"));
    assert_eq!(al["sources"][0]["harnessName"], json!("Alma"));
}

#[test]
fn qoder_ide_and_cli_are_two_sources_of_one_candidate() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["qoder"]);
    let body = "{\n  \"mcpServers\": {\n    \"qq\": { \"command\": \"qq-mcp\", \"args\": [\"a\"] }\n  }\n}\n";
    write_file(&home(&iso).join(".qoder/mcp.json"), body);
    write_file(&home(&iso).join(".qoder/settings.json"), body);
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let qq = candidate(&scan, "qq");
    let sources = qq["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2, "IDE 与 CLI 应是一个候选的两个来源：{qq}");
    let names: Vec<&str> = sources
        .iter()
        .map(|s| s["harnessName"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Qoder IDE"), "{names:?}");
    assert!(names.contains(&"Qoder CLI"), "{names:?}");
    let targets: Vec<&str> = sources
        .iter()
        .map(|s| s["target"].as_str().unwrap())
        .collect();
    assert!(targets.contains(&"qoder.ide"), "{targets:?}");
    assert!(targets.contains(&"qoder.cli"), "{targets:?}");
}

#[test]
fn qoder_cn_is_scanned() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["qoderCn"]);
    write_file(
        &home(&iso).join(".qoder-cn/mcp.json"),
        "{\n  \"mcpServers\": {\n    \"cn\": { \"type\": \"sse\", \"url\": \"https://cn-sm156.example.invalid/sse\" }\n  }\n}\n",
    );
    write_file(
        &home(&iso).join(".qoder-cn/settings.json"),
        "{\n  \"mcpServers\": {\n    \"cn-cli\": { \"type\": \"stdio\", \"command\": \"cn-mcp\" }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let cn = candidate(&scan, "cn");
    assert_eq!(cn["transport"], json!("sse"));
    assert_eq!(cn["sources"][0]["harnessName"], json!("Qoder CN IDE"));
    let cli = candidate(&scan, "cn-cli");
    assert_eq!(cli["sources"][0]["harnessName"], json!("Qoder CN CLI"));
    assert_eq!(cli["transport"], json!("stdio"));
}

#[test]
fn kiro_is_scanned() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["kiro"]);
    write_file(
        &home(&iso).join(".kiro/settings/mcp.json"),
        "{\n  \"mcpServers\": {\n    \"ki\": { \"command\": \"ki-mcp\", \"env\": { \"KI_K\": \"${KI_V}\" }, \"disabled\": true }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let ki = candidate(&scan, "ki");
    assert_eq!(ki["command"], json!("ki-mcp"));
    assert_eq!(ki["env"], json!({"KI_K": "${KI_V}"}));
    assert_eq!(ki["sources"][0]["disabled"], json!(true));
    assert_eq!(ki["sources"][0]["target"], json!("kiro"));
}

#[test]
fn dsh_rows_are_read_with_js_references_and_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["dsh"]);
    write_file(
        &home(&iso).join(".dsh/cordis.patch.yml"),
        r#"- op: add
  name: "@deepseek-ai/dsh-mcp-client"
  config:
    serverName: plain
    transport: stdio
    command: npx
    args:
      - "-y"
      - plain-pkg
    env:
      PORT: 2024
      PLAIN_A: !!js process.env.PLAIN_AA
      PLAIN_B: !!js process.env["PLAIN_BB"]
      PLAIN_C: !!js process.env['PLAIN_CC']
- op: add
  name: "@deepseek-ai/dsh-mcp-manager/server"
  disabled: true
  config:
    serverName: tmpl
    transport: streamable-http
    url: !!js "`${process.env.TMPL_URL}`"
    headers:
      Authorization: !!js "'Bearer ' + process.env.TMPL_T"
      X-Skip: !!js "new Date().toISOString()"
    extraField: kept-out
"#,
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let plain = candidate(&scan, "plain");
    assert_eq!(plain["command"], json!("npx"));
    assert_eq!(plain["args"], json!(["-y", "plain-pkg"]));
    assert_eq!(
        plain["env"],
        json!({"PORT": "2024", "PLAIN_A": "${PLAIN_AA}", "PLAIN_B": "${PLAIN_BB}", "PLAIN_C": "${PLAIN_CC}"}),
        "YAML 数字按字符串读"
    );
    assert_eq!(plain["sources"][0]["target"], json!("dsh"));
    let tmpl = candidate(&scan, "tmpl");
    assert_eq!(tmpl["transport"], json!("http"));
    assert!(
        tmpl["url"].as_str().is_some_and(|url| !url.is_empty()),
        "模板字面量应读出（扫描输出遮盖embedded引用之外的值）：{tmpl}"
    );
    assert!(
        tmpl["headers"]
            .as_object()
            .unwrap()
            .contains_key("Authorization"),
        "拼接写法应读出（值在扫描输出里被遮盖）：{tmpl}"
    );
    assert_eq!(tmpl["sources"][0]["disabled"], json!(true), "行级 disabled");
    let dropped: Vec<&str> = tmpl["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d.as_str())
        .collect();
    assert_eq!(
        dropped,
        ["headers.X-Skip", "extraField"],
        "认不出的 !!js 只丢它自己，未知字段也列出来"
    );
}

#[test]
fn hermes_is_scanned_with_merge_keys_sse_and_numbers() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["hermes"]);
    write_file(
        &home(&iso).join(".hermes/config.yaml"),
        "base: &base\n  command: he-mcp\nmcp_servers:\n  he:\n    <<: *base\n    enabled: false\n    env:\n      PORT: 8080\n      TOKEN: ${env:HE_T}\n  he-sse:\n    transport: sse\n    url: https://he-sm156.example.invalid/sse\n",
    );
    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let he = candidate(&scan, "he");
    assert_eq!(he["command"], json!("he-mcp"), "合并键应生效");
    assert_eq!(he["transport"], json!("stdio"));
    assert_eq!(he["env"], json!({"PORT": "8080", "TOKEN": "${HE_T}"}));
    assert_eq!(he["sources"][0]["disabled"], json!(true));
    let sse = candidate(&scan, "he-sse");
    assert_eq!(sse["transport"], json!("sse"));
    assert_eq!(sse["sources"][0]["target"], json!("hermes"));
}

#[test]
fn a_broken_config_warns_without_content_and_does_not_stop_the_others() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["hermes", "alma"]);
    write_file(
        &home(&iso).join(".hermes/config.yaml"),
        "mcp_servers:\n  broken-secret-value-sm156: [unclosed\n",
    );
    write_file(
        &home(&iso).join(".config/alma/mcp.json"),
        "{\n  \"mcpServers\": {\n    \"al\": { \"command\": \"al-mcp\" }\n  }\n}\n",
    );
    let scan = scan_mcp(&iso);
    candidate(&scan, "al");
    let warnings: Vec<&str> = scan["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w.as_str())
        .collect();
    assert_eq!(warnings.len(), 1, "应只有一条警告：{warnings:?}");
    assert!(
        warnings[0].contains("Hermes") && warnings[0].contains("第") && warnings[0].contains("行"),
        "警告应写明工具与行号：{}",
        warnings[0]
    );
    assert!(
        !warnings[0].contains("broken-secret-value-sm156") && !warnings[0].contains("unclosed"),
        "警告不得引用文件内容：{}",
        warnings[0]
    );
}

/// 负责人本机的布局：空文件、缺段、老配置都不该是警告；只有 mimocode 与 dsh 出候选。
#[test]
fn the_owners_machine_scans_without_warnings() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(
        &iso,
        &[
            "antigravity",
            "devin",
            "mimocode",
            "qoder",
            "qoderCn",
            "dsh",
            "opencode",
        ],
    );
    let home = home(&iso);
    // antigravity 的 mcp_config.json 是 0 字节。
    write_file(&home.join(".gemini/config/mcp_config.json"), "");
    // devin 只有一份没有 mcpServers 的老 config.json，没有 mcp_config.json。
    write_file(
        &home.join(".config/devin/config.json"),
        "{\"theme\": \"dark\"}\n",
    );
    // mimocode 只有 mimocode.jsonc，带 mcp 段与注释。
    write_file(
        &home.join(".config/mimocode/mimocode.jsonc"),
        "{\n  // 主题设置\n  \"theme\": \"dark\",\n  \"mcp\": {\n    \"mm-docs\": { \"type\": \"local\", \"command\": [\"mm-docs-mcp\"] }\n  }\n}\n",
    );
    // qoder 与 qoder-cn：IDE 的 mcp.json 是空服务段，CLI 的 settings.json 没有 mcpServers。
    for dir in [".qoder", ".qoder-cn"] {
        write_file(&home.join(dir).join("mcp.json"), "{\"mcpServers\": {}}\n");
        write_file(
            &home.join(dir).join("settings.json"),
            "{\"model\": \"x\"}\n",
        );
    }
    // dsh 有一行 MCP。
    write_file(
        &home.join(".dsh/cordis.patch.yml"),
        "- op: add\n  name: \"@deepseek-ai/dsh-mcp-client\"\n  config:\n    serverName: dsh-docs\n    transport: stdio\n    command: dsh-docs-mcp\n",
    );
    // opencode 只有 opencode.jsonc，没有 mcp 段。
    write_file(
        &home.join(".config/opencode/opencode.jsonc"),
        "{\n  // 用户主题\n  \"theme\": \"system\"\n}\n",
    );

    let scan = scan_mcp(&iso);
    no_warnings(&scan);
    let names: Vec<&str> = scan["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["dsh-docs", "mm-docs"],
        "只应有 mimocode 与 dsh 的候选：{names:?}"
    );
}

/// scan-mcp 的人类可读输出不崩溃。
#[test]
fn scan_text_output_works() {
    let temp = tempfile::tempdir().unwrap();
    let iso = single_instance(temp.path());
    detect_dirs(&iso, &["cursor"]);
    write_file(
        &home(&iso).join(".cursor/mcp.json"),
        "{\"mcpServers\": {\"cur\": {\"type\": \"stdio\", \"command\": \"cur-mcp\"}}}\n",
    );
    let output = run(&["scan-mcp"], &iso);
    assert!(output.status.success(), "scan-mcp 应成功");
}
