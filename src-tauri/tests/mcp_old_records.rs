//! 0.6.0 写下的 MCP 写入记录和配置在新版里照常认得：不误报、能更新、能移除，写错位置的能搬走。
//!
//! 夹具由 0.6.0 的真实程序生成，见 tests/fixtures/mcp-records-0.6.0；记录里的
//! `__ISO__` 是隔离根目录，`__APP__` 是应用配置目录。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/mcp_cli.rs"]
mod mcp_cli;
#[path = "support/native_path.rs"]
mod native_path;

use mcp_cli::{
    add_agent, add_library_mcp, app_config_dir, confirm_preview, item, json_stdout, preview,
    read_json, ready_instance, run, write_file,
};
use native_path::native;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn fixture(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp-records-0.6.0");
    fs::read_to_string(dir.join(name)).unwrap()
}

/// 夹具里的四个服务，都由 0.6.0 加进资源库。
fn library(iso: &Path) {
    add_library_mcp(
        iso,
        &json!({"mcpServers": {
            "files": {"command": "npx", "args": ["-y", "files-mcp@1"], "env": {"LOG_LEVEL": "info"}},
            "search": {
                "type": "http",
                "url": "https://search.example.invalid/mcp",
                "headers": {"Authorization": "Bearer FAKE-old-search-token"}
            },
            "bearer": {
                "type": "http",
                "url": "https://bearer.example.invalid/mcp",
                "headers": {"Authorization": "Bearer ${SM156_OLD}"}
            },
            "events": {"type": "sse", "url": "https://events.example.invalid/sse"}
        }}),
    );
}

/// 放好 0.6.0 的写入记录。
fn records(iso: &Path, name: &str) {
    let app = app_config_dir(iso);
    let mut records: Value = serde_json::from_str(&fixture(name)).unwrap();
    for record in records["installs"].as_array_mut().unwrap() {
        for key in ["agentId", "configPath"] {
            let text = record[key].as_str().unwrap();
            let text = text
                .replace("__APP__", &app.to_string_lossy())
                .replace("__ISO__", &iso.to_string_lossy());
            let (kind, path) = match key {
                "agentId" => text.split_once(':').unwrap(),
                _ => ("", text.as_str()),
            };
            let path = native(PathBuf::from(path));
            let path = path.to_string_lossy();
            record[key] = match key {
                "agentId" => json!(format!("{kind}:{path}")),
                _ => json!(path),
            };
        }
    }
    let file = iso.join("data/library-mcp-installs.json");
    write_file(&file, &serde_json::to_string_pretty(&records).unwrap());
}

/// 四个工具的配置文件和夹具里的文件名。
fn configs(iso: &Path) -> [(&'static str, &'static str, PathBuf); 4] {
    let home = iso.join("home");
    let trae = app_config_dir(iso).join("Trae/User/mcp.json");
    [
        ("claudeCode", "claude.json", home.join(".claude.json")),
        (
            "opencode",
            "opencode.jsonc",
            home.join(".config/opencode/opencode.jsonc"),
        ),
        ("trae", "trae.json", trae),
        ("codex", "codex.toml", home.join(".codex/config.toml")),
    ]
}

/// 从 0.6.0 升级上来的机器：四个工具都写过。
fn upgraded(temp: &Path) -> PathBuf {
    let iso = ready_instance(temp);
    for (target, name, path) in configs(&iso) {
        write_file(&path, &fixture(&format!("after/{name}")));
        add_agent(&iso, &[target]);
    }
    library(&iso);
    records(&iso, "after/library-mcp-installs.json");
    iso
}

/// 夹具里写过的全部「服务＝目标」；Codex 不支持 SSE，没写过 events。
fn pairs() -> Vec<String> {
    let mut pairs = Vec::new();
    for server in ["files", "search", "bearer", "events"] {
        for target in ["claudeCode", "opencode", "trae", "codex"] {
            if (server, target) != ("events", "codex") {
                pairs.push(format!("{server}={target}"));
            }
        }
    }
    pairs
}

fn flags<'a>(flag: &'a str, pairs: &'a [String]) -> Vec<&'a str> {
    pairs
        .iter()
        .flat_map(|pair| [flag, pair.as_str()])
        .collect()
}

#[test]
fn entries_written_by_the_released_version_are_recognized() {
    let temp = tempfile::tempdir().unwrap();
    let iso = upgraded(temp.path());
    let pairs = pairs();
    let planned = preview(&iso, &flags("--target", &pairs));
    for pair in &pairs {
        let id = pair.replace('=', "@");
        let shown = item(&planned, &id);
        let state = (shown["action"].as_str(), shown["status"].as_str());
        // 0.6.0 给 OpenCode 写的是它不认的 `${X}`，改写成 `{env:X}`。
        let expected = match id.as_str() {
            "bearer@opencode" => (Some("update"), Some("ready")),
            _ => (Some("keep"), Some("unchanged")),
        };
        assert_eq!(state, expected, "{id}：{shown}");
    }
    assert_eq!(
        item(&planned, "bearer@trae")["notes"],
        json!(["Trae 不会展开 headers.Authorization 里的环境变量引用，本机又没有设置 SM156_OLD，这个服务现在用不了"])
    );
    let args = ["--target", "bearer=opencode"];
    let planned = preview(&iso, &args);
    confirm_preview(&iso, &args, &planned, &[]);
    let (_, name, path) = &configs(&iso)[1];
    let expected = fixture(&format!("after/{name}")).replace("${SM156_OLD}", "{env:SM156_OLD}");
    assert_eq!(fs::read_to_string(path).unwrap(), expected);
}

#[test]
fn entries_written_by_the_released_version_can_be_removed() {
    let temp = tempfile::tempdir().unwrap();
    let iso = upgraded(temp.path());
    let pairs = pairs();
    let args = flags("--remove", &pairs);
    let ids: Vec<String> = pairs.iter().map(|pair| pair.replace('=', "@")).collect();
    let done = confirm_preview(&iso, &args, &preview(&iso, &args), &flags("--select", &ids));
    assert_eq!(done["summary"]["succeeded"], json!(15), "{done}");
    for (target, name, path) in configs(&iso) {
        let expected = fixture(&format!("before/{name}"));
        assert_eq!(fs::read_to_string(path).unwrap(), expected, "{target}");
    }
}

#[test]
fn entries_written_by_the_released_version_can_be_updated() {
    let temp = tempfile::tempdir().unwrap();
    let iso = upgraded(temp.path());
    let removed = confirm::write(|| run(&["remove-library-mcp", "files", "--json"], &iso));
    json_stdout(&removed, "remove-library-mcp");
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"files": {
            "command": "npx", "args": ["-y", "files-mcp@2"], "env": {"LOG_LEVEL": "info"}
        }}}),
    );
    let pairs = ["claudeCode", "opencode", "trae", "codex"].map(|target| format!("files={target}"));
    let args = flags("--target", &pairs);
    let done = confirm_preview(&iso, &args, &preview(&iso, &args), &[]);
    assert_eq!(done["summary"]["succeeded"], json!(4), "{done}");
    for (target, name, path) in configs(&iso) {
        let expected = fixture(&format!("after/{name}")).replace("files-mcp@1", "files-mcp@2");
        assert_eq!(fs::read_to_string(path).unwrap(), expected, "{target}");
    }
}

/// 0.6.0 会写进 OpenCode 不读的 `~/.opencode.json`。
#[test]
fn an_entry_in_a_place_the_tool_never_reads_is_moved() {
    let old_place = |temp: &Path| {
        let iso = ready_instance(temp);
        let old = native(iso.join("home/.opencode.json"));
        write_file(&old, &fixture("home-after/opencode.json"));
        add_agent(&iso, &["opencode"]);
        library(&iso);
        records(&iso, "home-after/library-mcp-installs.json");
        (iso, old)
    };
    let temp = tempfile::tempdir().unwrap();
    let (iso, old) = old_place(&temp.path().join("move"));
    let new = native(iso.join("home/.config/opencode/opencode.json"));
    let args = ["--target", "files=opencode"];
    let planned = preview(&iso, &args);
    let shown = item(&planned, "files@opencode");
    assert_eq!(shown["configPath"], json!(new.to_string_lossy()));
    assert_eq!(
        shown["notes"],
        json!([
            format!("会新建 {}", new.display()),
            format!(
                "OpenCode 不读 {}，会改写到 {}，并清掉旧位置的条目",
                old.display(),
                new.display()
            )
        ])
    );
    let done = confirm_preview(&iso, &args, &planned, &[]);
    let result = item(&done, "files@opencode");
    assert_eq!(result["result"], "succeeded", "{done}");
    assert!(result["resultReason"].is_null(), "{done}");
    assert_eq!(read_json(&new)["mcp"]["files"]["command"][2], "files-mcp@1");
    assert_eq!(
        fs::read_to_string(&old).unwrap(),
        fixture("home-before/opencode.json")
    );
    let installs = &read_json(&iso.join("data/library-mcp-installs.json"))["installs"];
    assert_eq!(installs.as_array().unwrap().len(), 1, "{installs}");
    assert_eq!(installs[0]["configPath"], json!(new.to_string_lossy()));
    let planned = preview(&iso, &args);
    assert_eq!(item(&planned, "files@opencode")["status"], "unchanged");

    // 不搬也能直接从旧位置移除。
    let (iso, old) = old_place(&temp.path().join("remove"));
    let args = ["--remove", "files=opencode"];
    let select = ["--select", "files@opencode"];
    let done = confirm_preview(&iso, &args, &preview(&iso, &args), &select);
    assert_eq!(
        item(&done, "files@opencode")["result"],
        "succeeded",
        "{done}"
    );
    assert_eq!(
        fs::read_to_string(&old).unwrap(),
        fixture("home-before/opencode.json")
    );
}
