//! 每个可写目标的往返夹具：新增、更新、移除都只动本程序的条目，用户写的东西一个字节都不变。
//!
//! tests/fixtures/mcp/<目标>/ 里的四份文件都是手写的：before 是用户原来的配置；added 是写入
//! `files` 之后；touched 是用户又在条目里停用、加注释、加字段；updated 是资源库更新之后。

use skill_sync_manager_lib::{
    harness::PRESET_TYPES,
    mcp_config_edit as edit,
    mcp_dialect::{self, Body, Dialect, Sse},
    mcp_spec,
    models::{McpServerConfig, McpTransport},
};
use std::{collections::BTreeSet, fs, path::PathBuf};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp")
}

/// 可写的目标和它的写法；OpenCode 的新结构另算一份。
fn targets() -> Vec<(&'static str, &'static Dialect)> {
    let surfaces = PRESET_TYPES.iter().flat_map(mcp_spec::surfaces);
    let writable = surfaces.filter(|surface| surface.readonly.is_none());
    let mut targets: Vec<_> = writable
        .map(|surface| (surface.id, surface.dialect))
        .collect();
    targets.push(("opencode-v2", &mcp_dialect::OPENCODE));
    targets
}

fn read_fixture(target: &str, name: &str) -> String {
    let mut files = fs::read_dir(dir().join(target)).unwrap();
    let found = files.find_map(|file| {
        let path = file.unwrap().path();
        (path.file_stem().unwrap() == name).then_some(path)
    });
    let path = found.unwrap_or_else(|| panic!("{target} 缺少 {name}"));
    fs::read_to_string(path).unwrap()
}

fn files(version: u8, level: &str) -> McpServerConfig {
    McpServerConfig {
        name: "files".into(),
        transport: McpTransport::Stdio,
        command: Some("npx".into()),
        args: vec!["-y".into(), format!("files-mcp@{version}")],
        env: [("LOG_LEVEL".into(), level.into())].into(),
        url: None,
        headers: Default::default(),
        disabled: false,
    }
}

fn remote(name: &str, transport: McpTransport) -> McpServerConfig {
    McpServerConfig {
        name: name.into(),
        transport,
        command: None,
        args: Vec::new(),
        env: Default::default(),
        url: Some(format!("https://{name}.example.invalid/mcp")),
        headers: Default::default(),
        disabled: false,
    }
}

#[test]
fn every_writable_target_has_fixtures() {
    let found: BTreeSet<String> = fs::read_dir(dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    let expected: BTreeSet<String> = targets().iter().map(|(id, _)| id.to_string()).collect();
    assert_eq!(found, expected);
    assert_eq!(found.len(), 15);
}

#[test]
fn fixtures_round_trip() {
    for (target, dialect) in targets() {
        let [before, added, touched, updated] =
            ["before", "added", "touched", "updated"].map(|name| read_fixture(target, name));
        let write = |text: &str, config: &McpServerConfig| {
            edit::upsert(dialect, text, "files", config)
                .unwrap_or_else(|error| panic!("{target}：{error}"))
        };
        let (first, second) = (files(1, "info"), files(2, "debug"));
        assert_eq!(write(&before, &first), added, "{target} 新增");
        assert_eq!(write(&added, &first), added, "{target} 再写一次");
        assert_eq!(
            edit::remove(dialect, &added, "files").unwrap(),
            before,
            "{target} 移除"
        );
        assert_eq!(write(&touched, &second), updated, "{target} 更新");
        assert_eq!(write(&updated, &second), updated, "{target} 再更新一次");
        assert_eq!(
            edit::remove(dialect, &updated, "files").unwrap(),
            before,
            "{target} 更新后移除"
        );

        let disabled = |text: &str| {
            let entry = edit::read(dialect, text, "files").unwrap().unwrap();
            entry.config.disabled
        };
        // 工具没有停用开关、或者开关不在这份配置里的，夹具里也没写。
        let has_switch = touched.contains("先停用") || touched.contains("disabled\": true");
        assert_eq!(disabled(&touched), has_switch, "{target}");
        assert_eq!(
            disabled(&updated),
            has_switch,
            "{target} 更新后停用状态变了"
        );
        assert!(!disabled(&added), "{target}");
    }
}

/// 各种排版的 JSON 配置：加了再删回到原字节，邻居一个字节不动。
#[test]
fn documents_of_every_style_round_trip() {
    let plain = [
        "{\n  \"a\": 1,\n  \"SECTION\": {\n    \"mine\": NEIGHBOUR\n  }\n}\n",
        "{\n    \"SECTION\": {\n        \"mine\": NEIGHBOUR\n    },\n    \"b\": [1, 2.50]\n}",
        "{\r\n\t\"SECTION\": {\r\n\t\t\"mine\": NEIGHBOUR\r\n\t}\r\n}\r\n",
        "{\"SECTION\":{\"mine\":NEIGHBOUR},\"b\":1}",
        "\u{feff}{\n  \"SECTION\": {\n    \"mine\": NEIGHBOUR\n  }\n}\n",
        "{\n  \"SECTION\": {}\n}\n",
        "{\"SECTION\": {}}",
    ];
    let commented = [
        "{\n  \"SECTION\": {\n    \"mine\": NEIGHBOUR, // 逗号后\n  },\n}\n",
        "{\n  \"SECTION\": {\n    \"mine\": NEIGHBOUR // 没有逗号\n    // \"old\": {}\n  }\n}\n",
        "// 顶部\n{\n  /* 块\n     注释 */\n  \"SECTION\": { // 开头\n    \"mine\": NEIGHBOUR\n    /* 结尾 */\n  }\n}\n// 尾部\n",
        "{\r\n\t\"SECTION\": {\r\n\t\t// 只有注释\r\n\t}\r\n}\r\n",
    ];
    let servers = [
        files(1, "info"),
        remote("plain", McpTransport::Http),
        remote("events", McpTransport::Sse),
    ];
    let mut checked = 0;
    for (target, dialect) in targets() {
        let Body::Json(shape) = &dialect.body else {
            continue;
        };
        let strict = mcp_spec::find(target).is_some_and(|(_, surface)| surface.strict);
        let commented = if strict { &[][..] } else { &commented };
        for document in plain.iter().chain(commented) {
            let neighbour = match shape.section[0] {
                "mcp" => "{\"type\": \"local\", \"command\": [\"x\"]}",
                _ => "{\"command\": \"x\", \"cwd\": \"C:\\\\a\"}",
            };
            let before = document
                .replace("SECTION", shape.section[0])
                .replace("NEIGHBOUR", neighbour);
            for config in &servers {
                let refused = edit::refusal(dialect, &before, config).is_some();
                let sse = config.transport == McpTransport::Sse;
                assert_eq!(
                    refused,
                    sse && matches!(dialect.sse, Sse::No(_)),
                    "{target}"
                );
                if refused {
                    assert!(edit::upsert(dialect, &before, &config.name, config).is_err());
                    continue;
                }
                let after = edit::upsert(dialect, &before, &config.name, config).unwrap();
                let label = format!("{target} {}\n{after}", config.name);
                assert_eq!(
                    after.contains(neighbour),
                    before.contains(neighbour),
                    "{label}"
                );
                let again = edit::upsert(dialect, &after, &config.name, config);
                assert_eq!(again.unwrap(), after, "再写一次：{label}");
                let removed = edit::remove(dialect, &after, &config.name);
                assert_eq!(removed.unwrap(), before, "{label}");
                let names: BTreeSet<String> = edit::read_all(dialect, &after)
                    .unwrap()
                    .into_iter()
                    .map(|entry| entry.config.name)
                    .collect();
                assert!(names.contains(&config.name), "{label}");
                checked += 1;
            }
        }
    }
    assert!(checked > 300, "只比对了 {checked} 组");
}

/// 没有服务段、`{}`、空白和 0 字节的文件：手写的预期结果。
#[test]
fn files_without_a_section_get_one() {
    let config = remote("plain", McpTransport::Http);
    let cases = [
        ("cursor", "", "{\n  \"mcpServers\": {\n    \"plain\": {\n      \"url\": \"https://plain.example.invalid/mcp\"\n    }\n  }\n}\n"),
        ("antigravity", "", "{\n  \"mcpServers\": {\n    \"plain\": {\n      \"serverUrl\": \"https://plain.example.invalid/mcp\"\n    }\n  }\n}\n"),
        ("alma", "  \n", "{\n  \"mcpServers\": {\n    \"plain\": {\n      \"url\": \"https://plain.example.invalid/mcp\"\n    }\n  }\n}\n"),
        ("opencode", "", "{\n  \"mcp\": {\n    \"plain\": {\n      \"type\": \"remote\",\n      \"url\": \"https://plain.example.invalid/mcp\",\n      \"enabled\": true\n    }\n  }\n}\n"),
        ("kiro", "{}", "{\n  \"mcpServers\": {\n    \"plain\": {\n      \"url\": \"https://plain.example.invalid/mcp\"\n    }\n  }\n}"),
        (
            "qoder.cli",
            "{\n  // 设置\n  \"model\": \"auto\"\n}\n",
            "{\n  // 设置\n  \"model\": \"auto\",\n  \"mcpServers\": {\n    \"plain\": {\n      \"type\": \"http\",\n      \"url\": \"https://plain.example.invalid/mcp\"\n    }\n  }\n}\n",
        ),
        (
            "devin",
            "\u{feff}{\r\n\t\"theme\": \"dark\",\r\n}\r\n",
            "\u{feff}{\r\n\t\"theme\": \"dark\",\r\n\t\"mcpServers\": {\r\n\t\t\"plain\": {\r\n\t\t\t\"transport\": \"http\",\r\n\t\t\t\"url\": \"https://plain.example.invalid/mcp\"\r\n\t\t}\r\n\t},\r\n}\r\n",
        ),
        ("codex", "", "[mcp_servers.plain]\nurl = \"https://plain.example.invalid/mcp\"\n"),
    ];
    for (target, before, expected) in cases {
        let (_, surface) = mcp_spec::find(target).unwrap();
        let after = edit::upsert(surface.dialect, before, "plain", &config).unwrap();
        assert_eq!(after, expected, "{target}");
    }
}
