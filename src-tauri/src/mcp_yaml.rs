//! 读 DSH 和 Hermes 的 YAML 配置里的 MCP 服务。只读：改写还保不住注释和 `!!js` 表达式。

use crate::{
    mcp_config_edit::Entry,
    mcp_refs::{self, RefStyle},
    models::{McpServerConfig, McpTransport},
};
use regex::Regex;
use serde_yaml::{Mapping, Value};
use std::sync::OnceLock;

/// DSH 的补丁行：`name` 是 MCP 插件的一行就是一个服务，不论嵌在哪一层。
pub fn read_dsh(text: &str) -> Result<Vec<Entry>, String> {
    static JS: OnceLock<Regex> = OnceLock::new();
    // serde_yaml 会丢掉 `!!js`，换成它保留的本地标签。
    let js = JS.get_or_init(|| Regex::new(r"(^|[\s\[{,])!!js(\s)").expect("内置正则应可编译"));
    let root = parse(&js.replace_all(text, "$1!js$2"))?;
    let mut entries = Vec::new();
    collect(&root, &mut entries);
    Ok(entries)
}

/// Hermes 的 `mcp_servers`。
pub fn read_hermes(text: &str) -> Result<Vec<Entry>, String> {
    let root = parse(text)?;
    let servers = root.get("mcp_servers").and_then(Value::as_mapping);
    let scalar = |value: &Value| {
        let text = plain(value)?;
        Some(mcp_refs::canonical(&text, RefStyle::Dollar))
    };
    Ok(servers
        .into_iter()
        .flatten()
        .filter_map(|(name, server)| {
            let mut entry = entry(name.as_str()?, server.as_mapping()?, &["enabled"], &scalar);
            entry.config.disabled = server.get("enabled") == Some(&Value::Bool(false));
            Some(entry)
        })
        .collect())
}

/// 解析失败时只说在第几行，不带出原文。
fn parse(text: &str) -> Result<Value, String> {
    let place = |error: serde_yaml::Error| match error.location() {
        Some(location) => format!("YAML 第 {} 行有错误", location.line()),
        None => "YAML 有错误".to_string(),
    };
    let mut root: Value = serde_yaml::from_str(text).map_err(place)?;
    root.apply_merge().map_err(place)?;
    Ok(root)
}

fn collect(node: &Value, entries: &mut Vec<Entry>) {
    match node {
        Value::Sequence(items) => items.iter().for_each(|item| collect(item, entries)),
        Value::Tagged(tagged) => collect(&tagged.value, entries),
        Value::Mapping(row) => {
            let plugin = row.get("name").and_then(Value::as_str);
            let is_server = matches!(
                plugin,
                Some("@deepseek-ai/dsh-mcp-client" | "@deepseek-ai/dsh-mcp-manager/server")
            );
            let config = row.get("config").and_then(Value::as_mapping);
            let name = config.and_then(|config| config.get("serverName")?.as_str());
            if let (true, Some(config), Some(name)) = (is_server, config, name) {
                let mut entry = entry(name, config, &["serverName"], &dsh_scalar);
                entry.config.disabled = row.get("disabled") == Some(&Value::Bool(true));
                // 同名时后面的一行生效。
                entries.retain(|other| other.config.name != name);
                entries.push(entry);
            }
            row.values().for_each(|value| collect(value, entries));
        }
        _ => {}
    }
}

/// 一个服务的字段。`scalar` 读不出来的值不要，字段名记进 `dropped`；`known` 由调用方自己处理。
fn entry(
    name: &str,
    fields: &Mapping,
    known: &[&str],
    scalar: &dyn Fn(&Value) -> Option<String>,
) -> Entry {
    let mut config = McpServerConfig {
        name: name.to_string(),
        transport: McpTransport::Stdio,
        command: None,
        args: Vec::new(),
        env: Default::default(),
        url: None,
        headers: Default::default(),
        disabled: false,
    };
    let (mut dropped, mut kind) = (Vec::new(), None);
    for (key, value) in fields {
        let key = key.as_str().unwrap_or_default();
        let mut read = |field: String, value: &Value| {
            let text = scalar(value);
            if text.is_none() && !value.is_null() {
                dropped.push(field);
            }
            text
        };
        match key {
            "command" => config.command = read(key.to_string(), value),
            "url" => config.url = read(key.to_string(), value),
            "transport" | "type" => kind = read(key.to_string(), value),
            "args" => {
                let items = value.as_sequence().into_iter().flatten().enumerate();
                let items = items.filter_map(|(index, item)| read(format!("args[{index}]"), item));
                config.args = items.collect();
            }
            "env" | "headers" => {
                let table = if key == "env" {
                    &mut config.env
                } else {
                    &mut config.headers
                };
                for (name, value) in value.as_mapping().into_iter().flatten() {
                    let name = plain(name).unwrap_or_default();
                    if let Some(value) = read(format!("{key}.{name}"), value) {
                        table.insert(name, value);
                    }
                }
            }
            _ if known.contains(&key) => {}
            _ => dropped.push(key.to_string()),
        }
    }
    let mut unsupported = None;
    config.transport = match kind.as_deref() {
        None if config.url.is_some() => McpTransport::Http,
        None | Some("stdio") => McpTransport::Stdio,
        Some("sse") => McpTransport::Sse,
        Some("http" | "streamable-http" | "streamable_http") => McpTransport::Http,
        Some(_) => {
            unsupported = kind;
            McpTransport::Http
        }
    };
    Entry {
        config,
        dropped,
        unsupported,
    }
}

/// 字符串、数字和布尔都按文字读。
fn plain(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn dsh_scalar(value: &Value) -> Option<String> {
    match value {
        Value::Tagged(tagged) if tagged.tag == "js" => js_text(&plain(&tagged.value)?),
        // 凭据存在 DSH 自己的库里，读不到真实值。
        value => plain(value).filter(|text| !text.contains("${credential:")),
    }
}

/// `!!js` 表达式里能换成引用的几种：`process.env.X`、`process.env["X"]`、文字，以及它们的拼接和模板字符串。
fn js_text(source: &str) -> Option<String> {
    static TERM: OnceLock<Regex> = OnceLock::new();
    let term = TERM.get_or_init(|| {
        let pattern = r#"^\s*(?:process\.env(?:\.(\w+)|\[\s*(?:'(\w+)'|"(\w+)")\s*\])|'([^'\\]*)'|"([^"\\]*)"|`([^`\\]*)`)\s*"#;
        Regex::new(pattern).expect("内置正则应可编译")
    });
    let mut rest = source.trim().trim_end_matches(';');
    let mut out = String::new();
    loop {
        let found = term.captures(rest)?;
        let group = |index| found.get(index).map(|part| part.as_str());
        if let Some(name) = group(1).or(group(2)).or(group(3)) {
            out += &format!("${{{name}}}");
        } else if let Some(text) = group(4).or(group(5)) {
            out += text;
        } else {
            let mut parts = group(6)?.split("${");
            out += parts.next()?;
            for part in parts {
                let (inner, text) = part.split_once('}')?;
                out += &js_text(inner)?;
                out += text;
            }
        }
        rest = &rest[found.get(0)?.end()..];
        match rest.strip_prefix('+') {
            Some(next) => rest = next,
            None => return rest.is_empty().then_some(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(entries: Vec<Entry>) -> Vec<String> {
        let sorted = |table: &std::collections::HashMap<String, String>| {
            let mut fields: Vec<String> = table.iter().map(|(k, v)| format!("{k}={v}")).collect();
            fields.sort();
            fields.join(",")
        };
        entries
            .iter()
            .map(
                |Entry {
                     config,
                     dropped,
                     unsupported,
                 }| {
                    format!(
                        "{} {:?} {} {:?} {} | {} | {} 停用={} 不带={} {}",
                        config.name,
                        config.transport,
                        config.command.as_deref().unwrap_or("-"),
                        config.args,
                        sorted(&config.env),
                        config.url.as_deref().unwrap_or("-"),
                        sorted(&config.headers),
                        config.disabled,
                        dropped.join(","),
                        unsupported.as_deref().unwrap_or(""),
                    )
                },
            )
            .collect()
    }

    #[test]
    fn dsh_rows_are_found_at_any_depth_and_the_last_one_wins() {
        let text = r#"# don't touch: 注释里的撇号不影响后面的 !!js
- op: add
  name: "@deepseek-ai/dsh-mcp-client"
  config: { serverName: 文档, transport: stdio, command: old }
- name: "@deepseek-ai/dsh-group"
  config:
    children:
      - name: "@deepseek-ai/dsh-mcp-manager/server"
        disabled: true
        config:
          serverName: web
          transport: streamable-http
          url: !!js "`https://${process.env.HOST}/mcp`"
          headers:
            Authorization: !!js "'Bearer ' + process.env.TOKEN"
            X-Bad: !!js new Date().toISOString()
          timeout: 5
      - name: 别的插件
        config: { serverName: 不是服务, command: x }
- name: "@deepseek-ai/dsh-mcp-client"
  config:
    serverName: 文档
    transport: stdio
    command: npx
    args: [-y, 文档-mcp, 8080, !!js process.env.A]
    env:
      A: !!js process.env.AA
      B: !!js process.env["BB"]
      C: !!js process.env['CC'];
      D: !!js process.env.DD ?? 'x'
      E: ${credential:abc}
      F: ${NOT_EXPANDED}
      G: true
      H: ~
"#;
        let expected = [
            r#"web Http - []  | https://${HOST}/mcp | Authorization=Bearer ${TOKEN} 停用=true 不带=headers.X-Bad,timeout "#,
            r#"文档 Stdio npx ["-y", "文档-mcp", "8080", "${A}"] A=${AA},B=${BB},C=${CC},F=${NOT_EXPANDED},G=true | - |  停用=false 不带=env.D,env.E "#,
        ];
        for text in [text.to_string(), text.replace('\n', "\r\n")] {
            assert_eq!(shown(read_dsh(&text).unwrap()), expected);
        }
    }

    #[test]
    fn hermes_servers_are_read_with_merge_keys_and_references() {
        let text = "base: &base\n  command: he-mcp\n  args: [serve]\nmcp_servers:\n  he:\n    <<: *base\n    enabled: false\n    env: { PORT: 8080, TOKEN: \"${env:T}\", FLAG: true }\n    tools: { include: [a] }\n  sse: { transport: sse, url: https://s.example/sse }\n  web: { url: https://h.example/mcp, headers: { X: \"${X}\" } }\n  socket: { transport: websocket, url: wss://x.example }\n  broken: 1\n";
        assert_eq!(
            shown(read_hermes(text).unwrap()),
            [
                r#"he Stdio he-mcp ["serve"] FLAG=true,PORT=8080,TOKEN=${T} | - |  停用=true 不带=tools "#,
                r#"sse Sse - []  | https://s.example/sse |  停用=false 不带= "#,
                r#"web Http - []  | https://h.example/mcp | X=${X} 停用=false 不带= "#,
                r#"socket Http - []  | wss://x.example |  停用=false 不带= websocket"#,
            ]
        );
    }

    #[test]
    fn js_expressions_are_only_accepted_when_fully_understood() {
        for (source, expected) in [
            ("process.env.A", Some("${A}")),
            (
                "`a-${process.env.A}-${ process.env['B'] }`",
                Some("a-${A}-${B}"),
            ),
            ("'a+' + process.env.A + \"c\"", Some("a+${A}c")),
            ("'文字'", Some("文字")),
            ("process.env[name]", None),
            ("process.env.A || 'x'", None),
            ("`a-${fn()}`", None),
            ("'a' + fn(process.env.A)", None),
            ("", None),
        ] {
            assert_eq!(js_text(source).as_deref(), expected, "{source}");
        }
    }

    #[test]
    fn empty_and_broken_files() {
        for text in ["", "  \n", "# 只有注释\n"] {
            assert!(read_dsh(text).unwrap().is_empty());
            assert!(read_hermes(text).unwrap().is_empty());
        }
        let text = "- ok: 好的\n  不能露出来: [没写完\n";
        for error in [read_dsh(text).map(drop), read_hermes(text).map(drop)] {
            let error = error.unwrap_err();
            assert!(
                error.starts_with("YAML 第 ") && error.ends_with(" 行有错误"),
                "{error}"
            );
        }
    }
}
