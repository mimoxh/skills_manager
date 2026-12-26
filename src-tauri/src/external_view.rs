//! MCP 服务与命令行的结果统一从这里出去：启动参数默认遮盖，只留明确安全的值。
//! 两者外部 Agent 都能调用，因此都不当作本人；完整内容只在桌面界面显示。
//!
//! 只改输出，不碰资源库、申请登记和 Harness 配置。
//! 遮盖后的占位交回来时由 资源库的写入检查 拒绝。

use crate::{
    mcp_config_edit,
    mcp_library::{classify_args, classify_env_or_header, looks_like_local_path, Class},
    models::{McpServerConfig, McpTransport},
};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, sync::OnceLock};

/// 工具结果：正文与 metadata 里的 MCP 定义都换成外部视图，报错文字不带配置内容。
pub(crate) fn result(mut result: Value) -> Value {
    let failed = result["isError"] == json!(true);
    for part in result["content"].as_array_mut().into_iter().flatten() {
        let Some(text) = part["text"].as_str() else {
            continue;
        };
        if failed {
            part["text"] = json!(error_text(text));
        } else if let Some(shown) = json_text(text) {
            part["text"] = json!(shown);
        }
    }
    if let Some(metadata) = result.get_mut("metadata") {
        value(metadata);
    }
    result
}

/// 含有要遮盖的内容时给出遮盖后的 JSON 文本；不需要改时返回 `None`，保留原来的排版与顺序。
pub(crate) fn json_text(text: &str) -> Option<String> {
    let original: Value = serde_json::from_str(text).ok()?;
    let mut shown = original.clone();
    value(&mut shown);
    (shown != original).then(|| serde_json::to_string_pretty(&shown).unwrap_or_default())
}

/// 报错与警告：去掉 TOML 报错引用的原文行，以及「类型不对」时带出的那个值。
pub(crate) fn error_text(text: &str) -> String {
    static RULES: OnceLock<[(Regex, &str); 3]> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        [
            (r"(?m)^[ \t]*\d*[ \t]*\|.*(?:\n|$)", ""),
            (
                r#"(invalid (?:type|value|length): [a-z ]+?|unknown variant) (?:"(?:[^"\\]|\\.)*"|`[^`]*`)"#,
                "$1 <hidden>",
            ),
            (r"(不支持的传输类型) '[^']*'", "$1"),
        ]
        .map(|(pattern, with)| (Regex::new(pattern).expect("内置正则应可编译"), with))
    });
    rules.iter().fold(text.to_string(), |text, (rule, with)| {
        rule.replace_all(&text, *with).into_owned()
    })
}

/// 任意层级里的 MCP 定义都换成外部视图。
pub(crate) fn value(node: &mut Value) {
    match node {
        Value::Array(items) => items.iter_mut().for_each(value),
        Value::Object(map) => {
            rendered_entry(map);
            for (key, child) in map.iter_mut() {
                match key.as_str() {
                    "reason" | "resultReason" | "error" | "message" | "warnings" => messages(child),
                    _ => value(child),
                }
            }
            definition(map);
        }
        _ => {}
    }
}

fn messages(node: &mut Value) {
    match node {
        Value::String(text) => *text = error_text(text),
        Value::Array(items) => items.iter_mut().for_each(messages),
        other => value(other),
    }
}

/// 一份 MCP 定义：有参数列表、环境变量表、请求头表或传输方式。
fn definition(map: &mut Map<String, Value>) {
    if map.contains_key("rawConfig") {
        // 配置原文，以及由原值算出、可用来试猜的指纹。
        map.remove("rawConfig");
        map.remove("fingerprint");
    }
    if let Some(Value::Object(paths)) = map.get_mut("localPaths") {
        for (field, path) in paths {
            if field != "command" {
                *path = json!(format!("<local:{field}>"));
            }
        }
    }
    let known = map.get("args").is_some_and(Value::is_array)
        || map.get("env").is_some_and(Value::is_object)
        || map.get("headers").is_some_and(Value::is_object)
        || map.get("transport").is_some_and(Value::is_string);
    if !known {
        return;
    }
    let program = map.get("command").and_then(Value::as_str);
    let program = program.unwrap_or_default().to_string();
    if let Some(Value::Array(items)) = map.get_mut("args") {
        let raw: Vec<String> = items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_string)
            })
            .collect();
        *items = args(&program, &raw).into_iter().map(Value::from).collect();
    }
    if let Some(Value::String(text)) = map.get_mut("command") {
        *text = command(text);
    }
    if let Some(Value::String(text)) = map.get_mut("url") {
        *text = own_mark(text, "url").unwrap_or_else(|| address(text, "url"));
    }
    for (table, is_header) in [("env", false), ("headers", true)] {
        for (name, item) in map
            .get_mut(table)
            .and_then(Value::as_object_mut)
            .into_iter()
            .flatten()
        {
            let field = format!("{table}.{name}");
            let raw = item
                .as_str()
                .map_or_else(|| item.to_string(), str::to_string);
            *item = json!(own_mark(&raw, &field).unwrap_or_else(|| {
                match classify_env_or_header(name, &raw, is_header) {
                    Class::Secret => format!("<secret:{field}>"),
                    Class::Local => format!("<local:{field}>"),
                    Class::Plain => clear(name, &raw).unwrap_or_else(|| address(&raw, &field)),
                }
            }));
        }
    }
}

/// 预览里按 Harness 格式写好的条目文本：读回来、遮盖、再按同样格式写出。
fn rendered_entry(map: &mut Map<String, Value>) {
    let text = |key: &str| map.get(key).and_then(Value::as_str).map(str::to_string);
    let (Some(entry), Some(format), Some(server)) = (text("entry"), text("format"), text("server"))
    else {
        return;
    };
    let Some(dialect) = crate::mcp_dialect::named(&format) else {
        return;
    };
    let shown = mcp_config_edit::read_rendered(dialect, &entry, &server)
        .ok()
        .flatten()
        .and_then(|entry| {
            let normalized = mcp_config_edit::normalized(dialect, &entry.config);
            let mut shown = serde_json::to_value(normalized).ok()?;
            definition(shown.as_object_mut()?);
            let transport = match shown["transport"].as_str()? {
                "stdio" => McpTransport::Stdio,
                "sse" => McpTransport::Sse,
                _ => McpTransport::Http,
            };
            let config = McpServerConfig {
                name: server.clone(),
                transport,
                command: serde_json::from_value(shown["command"].take()).ok()?,
                args: serde_json::from_value(shown["args"].take()).ok()?,
                env: serde_json::from_value(shown["env"].take()).ok()?,
                url: serde_json::from_value(shown["url"].take()).ok()?,
                headers: serde_json::from_value(shown["headers"].take()).ok()?,
                disabled: false,
                timeout_sec: None,
            };
            mcp_config_edit::render(dialect, &server, &config).ok()
        });
    map.insert(
        "entry".into(),
        json!(shown.unwrap_or_else(|| "<hidden:entry>".into())),
    );
}

/// 入库时就换好的占位，字段对得上才照原样保留。
fn own_mark(text: &str, field: &str) -> Option<String> {
    [format!("<secret:{field}>"), format!("<local:{field}>")]
        .into_iter()
        .find(|mark| mark == text)
}

fn command(text: &str) -> String {
    let path = looks_like_local_path(text)
        && !text.starts_with("file:")
        && !text.contains(['=', '?', '<', '"'])
        && !text.contains(" -")
        && !text.contains(" /");
    if own_mark(text, "command").is_some()
        || path
        || matches(text, r"^[A-Za-z][A-Za-z0-9._-]{0,63}$")
    {
        text.to_string()
    } else {
        "<hidden:command>".to_string()
    }
}

fn args(command: &str, raw: &[String]) -> Vec<String> {
    let known = launcher_words(command, raw);
    let classes = classify_args(raw);
    raw.iter()
        .enumerate()
        .map(|(index, arg)| {
            let field = format!("args[{index}]");
            let hidden = format!("<hidden:{field}>");
            if let Some(mark) = own_mark(arg, &field) {
                return mark;
            }
            if known.contains(&index) || arg == "--" || is_option_name(arg) {
                return arg.clone();
            }
            match classes[index] {
                Class::Secret => return format!("<secret:{field}>"),
                Class::Local => return format!("<local:{field}>"),
                Class::Plain => {}
            }
            if let Some((name, value)) =
                arg.split_once('=').filter(|(name, _)| is_option_name(name))
            {
                let shown = clear(name, value).unwrap_or_else(|| address(value, &field));
                return format!("{name}={shown}");
            }
            if arg.starts_with('-') {
                return hidden;
            }
            let option = index
                .checked_sub(1)
                .map(|before| raw[before].as_str())
                .filter(|before| is_option_name(before));
            clear(option.unwrap_or_default(), arg).unwrap_or_else(|| address(arg, &field))
        })
        .collect()
}

/// `-y`、`--read-only` 这样的选项名；粘着值的短选项（`-p密码`）不算。
fn is_option_name(text: &str) -> bool {
    matches(
        text,
        r"^(?:-[A-Za-z]|--[A-Za-z]{1,20}(?:-[A-Za-z]{1,20}){0,5})$",
    )
}

/// 从启动器的固定位置就能确定含义的参数：子命令、要运行的包名或模块名。
fn launcher_words(command: &str, args: &[String]) -> BTreeSet<usize> {
    const PACKAGE: &str = r"^(?:@[a-z0-9][a-z0-9._-]{0,60}/)?[a-z0-9][a-z0-9._-]{0,80}(?:(?:@|==)[A-Za-z0-9^~][A-Za-z0-9.^~-]{0,30})?$";
    const MODULE: &str = r"^[A-Za-z_][A-Za-z0-9_]{0,60}(?:\.[A-Za-z_][A-Za-z0-9_]{0,60})*$";
    const IMAGE: &str = r"^[a-z0-9]+(?:[._/-][a-z0-9]+)*(?::[A-Za-z0-9][A-Za-z0-9._-]{0,60})?$";
    let base = |text: &str| {
        let name = text
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(text)
            .to_lowercase();
        [".exe", ".cmd", ".bat"]
            .iter()
            .find_map(|end| name.strip_suffix(end).map(str::to_string))
            .unwrap_or(name)
    };
    let at = |index: usize| args.get(index).map(String::as_str).unwrap_or_default();
    let mut known = BTreeSet::new();
    let mut index = 0;
    let mut program = base(command);
    if program == "cmd" {
        while matches(&at(index).to_lowercase(), "^/[ckdsq]$") {
            known.insert(index);
            index += 1;
        }
        program = at(index).to_lowercase();
        if !matches(
            &program,
            r"^(?:npx|bunx|pnpx|uvx|uv|npm|pnpm|yarn|bun|python3?|py|docker)(?:\.(?:exe|cmd))?$",
        ) {
            return known;
        }
        known.insert(index);
        index += 1;
        program = base(&program);
    }
    let (words, shape): (&[&str], &str) = match program.as_str() {
        "npx" | "bunx" | "pnpx" | "uvx" => (&[], PACKAGE),
        "npm" => (&["exec", "x"], PACKAGE),
        "pnpm" | "yarn" => (&["dlx"], PACKAGE),
        "bun" => (&["x"], PACKAGE),
        "docker" | "podman" => (&["run"], IMAGE),
        "python" | "python3" | "py" => (&[], MODULE),
        _ => return known,
    };
    if !words.is_empty() {
        if !words.contains(&at(index)) {
            return known;
        }
        known.insert(index);
        index += 1;
    }
    // 只越过确定不带值的开关；遇到别的选项就不能再凭位置断定含义。
    while matches(at(index), "^(?:-[yqitIuBEs]|-it|--(?:yes|quiet|silent|offline|prefer-offline|prefer-online|no-install|no-cache|isolated|rm|init|interactive|tty))$") {
        known.insert(index);
        index += 1;
    }
    if shape == MODULE {
        if at(index) != "-m" {
            return known;
        }
        index += 1;
    }
    if matches(at(index), shape) {
        known.insert(index);
    }
    known
}

/// 值本身就能看出不敏感时原样给出；数字只在名称说明了用途时给出。
fn clear(name: &str, value: &str) -> Option<String> {
    let numeric = matches(value, r"^-?\d{1,9}(?:\.\d{1,3})?$")
        && name
            .split(['-', '_'])
            .any(|part| matches(&part.to_lowercase(), "^(?:port|timeout|interval|delay|retries|retry|max|min|limit|size|count|depth|level|workers|threads|concurrency|items|seconds|ms|ttl|width|height|debug|verbose)$"));
    let safe = value.is_empty()
        || numeric
        || matches(
            &value.to_lowercase(),
            "^(?:true|false|yes|no|on|off|trace|debug|info|warn|warning|error|fatal|silent|stdio|http|sse|streamable-http|json|text|utf-8|production|development|staging|test|localhost|127\\.0\\.0\\.1|0\\.0\\.0\\.0|application/json|text/event-stream|application/json, text/event-stream)$",
        )
        || matches(value, r"^(?:\$\{(?:env:)?[A-Z_][A-Z0-9_]*\}|\{env:[A-Z_][A-Z0-9_]*\}|%[A-Z_][A-Z0-9_]*%)$")
        || (matches(&name.to_lowercase(), "(?:^|[-_])region$") && matches(value, r"^[a-z]{2}(?:-[a-z]{1,10}){1,2}-\d{1,2}$"));
    safe.then(|| value.to_string())
}

/// 连接地址只留协议与主机；路径里可能带有凭据，常见端点以外的一律遮盖。其他内容整段遮盖。
fn address(text: &str, field: &str) -> String {
    static URL: OnceLock<Regex> = OnceLock::new();
    let url = URL.get_or_init(|| {
        Regex::new(r"^((?:https?|wss?)://[A-Za-z0-9.-]+(?::\d{1,5})?)((?:/[^?#\s]*)?)$")
            .expect("内置正则应可编译")
    });
    match url.captures(text) {
        Some(parts)
            if matches(
                &parts[2],
                "^(?:/(?:mcp|sse|api|rpc|http|messages?|stream|v[0-9]{1,2}))*/?$",
            ) =>
        {
            text.to_string()
        }
        Some(parts) => format!("{}/<hidden:{field}>", &parts[1]),
        None => format!("<hidden:{field}>"),
    }
}

/// 内置规则匹配；编译后的正则按规则缓存。
fn matches(text: &str, pattern: &'static str) -> bool {
    use std::{cell::RefCell, collections::HashMap};
    thread_local! {
        static COMPILED: RefCell<HashMap<&'static str, Regex>> = RefCell::default();
    }
    COMPILED.with(|compiled| {
        compiled
            .borrow_mut()
            .entry(pattern)
            .or_insert_with(|| Regex::new(pattern).expect("内置正则应可编译"))
            .is_match(text)
    })
}
