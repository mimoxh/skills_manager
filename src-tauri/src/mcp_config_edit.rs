//! 在工具的配置文件里读、写、删一个 MCP 条目。写法由 [`Dialect`] 决定，文件其余部分原样保留。

use crate::{
    json_edit::{self, Node},
    mcp_codex_toml,
    mcp_dialect::{self, Body, Dialect, JsonShape, Sse, OPENCODE, OPENCODE_V2},
    mcp_refs::{self, RefStyle},
    mcp_yaml,
    models::{McpServerConfig, McpTransport},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedMcpEntry {
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
}

/// 配置文件里的一个 MCP 条目。
pub struct Entry {
    /// 引用已统一成 `${NAME}`；`disabled` 是它在工具里的停用状态。
    pub config: McpServerConfig,
    /// 条目里有、但导入资源库后不会保留的字段名。
    pub dropped: Vec<String>,
    /// 本程序不支持的传输方式。
    pub unsupported: Option<String>,
}

/// 目标写不出来的引用换成真实值之后的配置。
pub struct Fitted {
    pub config: McpServerConfig,
    /// 换成了真实值的字段，和用到的变量。
    pub plaintext: Vec<String>,
    pub variables: Vec<String>,
    /// 需要真实值、但本机没有设置的：（字段，变量名）。
    pub unset: Vec<(String, String)>,
}

/// YAML 配置还不能保住注释，只读。
const READ_ONLY: &str = "这种配置只能读取，还不能写入";

/// 文件里的全部 MCP 条目。
pub fn read_all(dialect: &'static Dialect, text: &str) -> Result<Vec<Entry>, String> {
    let (_, text) = split_bom(text);
    match dialect.body {
        Body::Json(_) => read_value(dialect, &json_edit::parse(text)?),
        Body::Codex => mcp_codex_toml::read_all(text),
        Body::Dsh => mcp_yaml::read_dsh(text),
        Body::Hermes => mcp_yaml::read_hermes(text),
    }
}

/// 已经解析好的 JSON 配置里的全部条目。
pub fn read_value(dialect: &'static Dialect, root: &Value) -> Result<Vec<Entry>, String> {
    let slots = slots(dialect, root)?;
    Ok(slots
        .iter()
        .filter_map(|slot| slot.server(dialect))
        .collect())
}

pub fn read(dialect: &'static Dialect, text: &str, name: &str) -> Result<Option<Entry>, String> {
    let (_, text) = split_bom(text);
    match dialect.body {
        Body::Json(_) => {
            let root = json_edit::parse(text)?;
            let slot = find(dialect, &root, name)?;
            slot.map(|slot| slot.entry(dialect)).transpose()
        }
        Body::Codex => mcp_codex_toml::read(text, name),
        _ => {
            let entries = read_all(dialect, text)?;
            Ok(entries.into_iter().find(|entry| entry.config.name == name))
        }
    }
}

/// 新增或修改一个条目。修改只动本程序负责的键，停用、超时等用户字段和注释都留着。
pub fn upsert(
    dialect: &'static Dialect,
    text: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let (bom, text) = split_bom(text);
    let config = &library_form(config);
    if let Some(reason) = refusal(dialect, text, config) {
        return Err(reason);
    }
    let fitted = fit(dialect, config, &|_| None);
    let unset = fitted.unset.iter().map(|(field, _)| field);
    if let Some(field) = fitted.plaintext.iter().chain(unset).next() {
        return Err(format!("{field} 里的环境变量引用不能写成这个工具的写法"));
    }
    let out = match dialect.body {
        Body::Codex => mcp_codex_toml::upsert(text, name, config)?,
        Body::Json(_) => upsert_json(dialect, text, name, config)?,
        _ => return Err(READ_ONLY.to_string()),
    };
    Ok(format!("{bom}{out}"))
}

/// 删除一个条目；没有时原样返回。
pub fn remove(dialect: &'static Dialect, text: &str, name: &str) -> Result<String, String> {
    let (bom, text) = split_bom(text);
    let out = match dialect.body {
        Body::Json(_) => {
            let root = json_edit::parse(text)?;
            let Some(slot) = find(dialect, &root, name)? else {
                return Ok(format!("{bom}{text}"));
            };
            let path = slot.path();
            let out = json_edit::remove(text, &path)?;
            unchanged_elsewhere(text, &out, &path)?;
            out
        }
        Body::Codex => mcp_codex_toml::remove(text, name)?,
        _ => return Err(READ_ONLY.to_string()),
    };
    Ok(format!("{bom}{out}"))
}

/// 预览里的条目文本；只传已遮盖的配置。工具写不出来的引用按 `${NAME}` 显示。
pub fn render(dialect: &'static Dialect, name: &str, config: &McpServerConfig) -> String {
    let config = &library_form(config);
    match &dialect.body {
        Body::Codex => mcp_codex_toml::render(name, config),
        Body::Json(shape) => format!(
            "{}: {}",
            Value::from(name),
            json_edit::to_text(&new_entry(shape, members(dialect, shape, config)))
        ),
        _ => String::new(),
    }
}

/// 读回 [`render`] 写出的条目文本。
pub fn read_rendered(
    dialect: &'static Dialect,
    entry: &str,
    name: &str,
) -> Result<Option<Entry>, String> {
    let Body::Json(shape) = &dialect.body else {
        return read(dialect, entry, name);
    };
    let text = shape
        .section
        .iter()
        .rev()
        .fold(entry.to_string(), |text, key| {
            format!("{}: {{{text}}}", Value::from(*key))
        });
    read(dialect, &format!("{{{text}}}"), name)
}

/// 用来比对与算指纹的条目，不含停用状态等用户字段。
pub fn normalized(dialect: &'static Dialect, config: &McpServerConfig) -> NormalizedMcpEntry {
    let transport = match (&config.transport, &dialect.sse) {
        (McpTransport::Stdio, _) => "stdio",
        (McpTransport::Http, _) | (McpTransport::Sse, Sse::Same) => "http",
        (McpTransport::Sse, _) => "sse",
    };
    NormalizedMcpEntry {
        transport: transport.to_string(),
        command: config.command.clone(),
        args: config.args.clone(),
        env: config.env.clone().into_iter().collect(),
        url: config.url.clone(),
        headers: config.headers.clone().into_iter().collect(),
    }
}

/// 这个目标为什么不能写这个服务（SSE、请求头）；可以写时为 None。
pub fn refusal(dialect: &'static Dialect, text: &str, config: &McpServerConfig) -> Option<String> {
    let dialect = mcp_dialect::effective(dialect, split_bom(text).1);
    match (&dialect.sse, &dialect.body) {
        (Sse::No(reason), _) if config.transport == McpTransport::Sse => Some(reason.to_string()),
        (_, Body::Json(shape)) if !config.headers.is_empty() => {
            shape.headers.err().map(str::to_string)
        }
        _ => None,
    }
}

// ── 环境变量引用 ──────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Group {
    /// command、args、url
    Launch,
    Env,
    Headers,
}

impl Group {
    fn style(self, dialect: &Dialect) -> RefStyle {
        match self {
            Group::Launch => dialect.refs.launch,
            Group::Env => dialect.refs.env,
            Group::Headers => dialect.refs.headers,
        }
    }

    /// `$NAME` 这类没有括号的写法，只在环境变量和请求头里认。
    fn bare(self) -> bool {
        self != Group::Launch
    }
}

/// 逐个换掉配置里的值；`change` 拿到字段名、所属的组和原值。
fn each(
    config: &McpServerConfig,
    mut change: impl FnMut(&str, Group, &str) -> String,
) -> McpServerConfig {
    let mut out = config.clone();
    if let Some(command) = &mut out.command {
        *command = change("command", Group::Launch, command);
    }
    for (index, arg) in out.args.iter_mut().enumerate() {
        *arg = change(&format!("args[{index}]"), Group::Launch, arg);
    }
    if let Some(url) = &mut out.url {
        *url = change("url", Group::Launch, url);
    }
    for (prefix, group, values) in [
        ("env", Group::Env, &mut out.env),
        ("headers", Group::Headers, &mut out.headers),
    ] {
        let mut values: Vec<_> = values.iter_mut().collect();
        values.sort();
        for (name, value) in values {
            *value = change(&format!("{prefix}.{name}"), group, value);
        }
    }
    out
}

/// 把各种写法的引用统一成 `${NAME}`。
pub fn library_form(config: &McpServerConfig) -> McpServerConfig {
    each(config, |_, group, value| {
        mcp_refs::library_form(value, group.bare())
    })
}

/// 目标能自己展开的引用留着，不能的换成 `lookup` 给出的真实值。
pub fn fit(
    dialect: &'static Dialect,
    config: &McpServerConfig,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Fitted {
    let (mut plaintext, mut variables, mut unset) = (Vec::new(), Vec::new(), Vec::new());
    let config = each(&library_form(config), |field, group, value| {
        let expressible = match dialect.body {
            Body::Codex => mcp_codex_toml::expresses(field, value),
            _ => mcp_refs::express(value, group.style(dialect), group.bare()).is_some(),
        };
        if expressible {
            return value.to_string();
        }
        match mcp_refs::resolve(value, group.bare(), lookup) {
            Ok(real) => {
                plaintext.push(field.to_string());
                variables.extend(mcp_refs::names(value, group.bare()));
                real
            }
            Err(names) => {
                unset.extend(names.into_iter().map(|name| (field.to_string(), name)));
                value.to_string()
            }
        }
    });
    Fitted {
        config,
        plaintext,
        variables,
        unset,
    }
}

// ── JSON：找到条目 ────────────────────────────────────────────────────

fn split_bom(text: &str) -> (&str, &str) {
    text.split_at(if text.starts_with('\u{feff}') { 3 } else { 0 })
}

/// 一个名字在配置里的位置。
struct Slot<'a> {
    shape: &'static JsonShape,
    name: &'a str,
    value: &'a Value,
}

fn slots<'a>(dialect: &'static Dialect, root: &'a Value) -> Result<Vec<Slot<'a>>, String> {
    // OpenCode 的新旧两种结构可以同时出现在一个文件里，新的优先；其他工具只有一种。
    let layouts: &[&'static Dialect] = if dialect.name == OPENCODE.name {
        &[&OPENCODE_V2, &OPENCODE]
    } else {
        &[dialect]
    };
    let mut slots: Vec<Slot> = Vec::new();
    for layout in layouts {
        let Body::Json(shape) = &layout.body else {
            continue;
        };
        for (name, value) in section(root, shape)?.into_iter().flatten() {
            // `mcp` 下面的 servers 和 timeout 是设置，写明了 type 才是同名的服务。
            let setting = shape.section == ["mcp"]
                && matches!(name.as_str(), "servers" | "timeout")
                && !value["type"].is_string();
            if !setting && slots.iter().all(|slot| slot.name != name) {
                slots.push(Slot { shape, name, value });
            }
        }
    }
    Ok(slots)
}

fn section<'a>(
    root: &'a Value,
    shape: &JsonShape,
) -> Result<Option<&'a Map<String, Value>>, String> {
    let mut current = root;
    for (depth, key) in shape.section.iter().enumerate() {
        match current.get(key) {
            None => return Ok(None),
            // `mcp.servers` 写明了 type，是旧结构里名叫 servers 的服务。
            Some(value) if depth > 0 && value["type"].is_string() => return Ok(None),
            Some(value) if value.is_object() => current = value,
            Some(_) => return Err(format!("配置里的 {key} 不是 JSON 对象")),
        }
    }
    Ok(current.as_object())
}

fn find<'a>(
    dialect: &'static Dialect,
    root: &'a Value,
    name: &str,
) -> Result<Option<Slot<'a>>, String> {
    let slots = slots(dialect, root)?;
    Ok(slots.into_iter().find(|slot| slot.name == name))
}

impl<'a> Slot<'a> {
    fn path(&self) -> Vec<&'a str> {
        [self.shape.section, &[self.name]].concat()
    }

    fn object(&self) -> Result<&'a Map<String, Value>, String> {
        let object = self.value.as_object();
        object.ok_or_else(|| format!("MCP 条目 {} 不是 JSON 对象", self.name))
    }

    /// 扫描时用：不像服务的条目（例如只写了 `enabled` 的覆盖项）不算。
    fn server(&self, dialect: &Dialect) -> Option<Entry> {
        let described = ["type", "command", "url"]
            .iter()
            .any(|key| !self.value[key].is_null());
        let entry = self.entry(dialect).ok()?;
        (described || self.shape.section[0] != "mcp").then_some(entry)
    }

    fn entry(&self, dialect: &Dialect) -> Result<Entry, String> {
        let shape = self.shape;
        let object = self.object()?;
        let mut dropped = Vec::new();
        let mut list = |key: &str, value: &Value| -> Vec<String> {
            let items = match value {
                Value::Array(items) => items.as_slice(),
                value => std::slice::from_ref(value),
            };
            if items.iter().any(|item| !item.is_string()) {
                dropped.push(key.to_string());
            }
            let items = items.iter().filter_map(Value::as_str);
            items.map(str::to_string).collect()
        };
        // 命令和参数可以写成一个数组，也可以分开写。
        let mut args = object
            .get("command")
            .map_or(Vec::new(), |v| list("command", v));
        let command = (!args.is_empty()).then(|| args.remove(0));
        args.extend(object.get("args").map_or(Vec::new(), |v| list("args", v)));
        let mut table = |key: &str| -> HashMap<String, String> {
            let mut values = HashMap::new();
            for (name, value) in object
                .get(key)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                match value.as_str() {
                    Some(value) => drop(values.insert(name.clone(), value.to_string())),
                    None => dropped.push(format!("{key}.{name}")),
                }
            }
            values
        };
        let env = table(shape.env);
        let headers = shape.headers.map(|key| table(key)).unwrap_or_default();
        let text = |key: &str| object.get(key).and_then(Value::as_str);
        let url = text(shape.url).or_else(|| text(shape.url_alias?));
        let kind = text("type").or_else(|| text("transport"));
        let (transport, unsupported) = match kind.map(str::to_lowercase).as_deref() {
            None if url.is_some() => (McpTransport::Http, None),
            None | Some("stdio" | "local") => (McpTransport::Stdio, None),
            Some("sse") => (McpTransport::Sse, None),
            Some("http" | "streamable-http" | "streamablehttp" | "streamable_http" | "remote") => {
                (McpTransport::Http, None)
            }
            Some(_) => (McpTransport::Http, kind.map(str::to_string)),
        };
        let known = |key: &str| {
            [
                "type",
                "transport",
                "command",
                "args",
                "enabled",
                "disabled",
            ]
            .contains(&key)
                || [
                    Some(shape.env),
                    Some(shape.url),
                    shape.url_alias,
                    shape.headers.ok(),
                ]
                .contains(&Some(key))
        };
        dropped.extend(object.keys().filter(|key| !known(key)).cloned());
        let config = McpServerConfig {
            name: self.name.to_string(),
            transport,
            command,
            args,
            env,
            url: url.map(str::to_string),
            headers,
            disabled: shape
                .disabled
                .is_some_and(|(key, value)| object.get(key) == Some(&value.into())),
        };
        Ok(Entry {
            config: each(&config, |_, group, value| {
                mcp_refs::canonical(value, group.style(dialect))
            }),
            dropped,
            unsupported,
        })
    }
}

// ── JSON：写条目 ──────────────────────────────────────────────────────

/// 本程序负责的成员，按写入顺序；空的参数、环境变量和请求头也列出来。
fn members(
    dialect: &Dialect,
    shape: &JsonShape,
    config: &McpServerConfig,
) -> Vec<(&'static str, Node)> {
    let config = each(config, |_, group, value| {
        mcp_refs::express(value, group.style(dialect), group.bare())
            .unwrap_or_else(|| value.to_string())
    });
    let text = |text: &String| Node::String(text.clone());
    let table = |values: &HashMap<String, String>| {
        let values: BTreeMap<_, _> = values.iter().collect();
        let values = values
            .into_iter()
            .map(|(name, value)| (name.clone(), text(value)));
        Node::Object(values.collect())
    };
    let word = shape.kind.as_ref().and_then(|kind| {
        let word = match config.transport {
            McpTransport::Stdio => kind.stdio,
            McpTransport::Http => kind.http,
            McpTransport::Sse => kind.sse,
        };
        Some((kind.key, Node::String(word?.to_string())))
    });
    let mut members = Vec::from_iter(word);
    if config.transport == McpTransport::Stdio {
        let command = config.command.iter().map(text);
        let args = config.args.iter().map(text);
        if shape.joined {
            members.push(("command", Node::Array(command.chain(args).collect())));
        } else {
            members.extend(command.map(|command| ("command", command)));
            members.push(("args", Node::Array(args.collect())));
        }
        members.push((shape.env, table(&config.env)));
    } else {
        members.extend(config.url.iter().map(|url| (shape.url, text(url))));
        members.extend(shape.headers.ok().map(|key| (key, table(&config.headers))));
    }
    members
}

fn is_empty(node: &Node) -> bool {
    match node {
        Node::Array(items) => items.is_empty(),
        Node::Object(items) => items.is_empty(),
        _ => false,
    }
}

fn new_entry(shape: &JsonShape, members: Vec<(&'static str, Node)>) -> Node {
    let members = members
        .into_iter()
        .filter(|(key, node)| !is_empty(node) || shape.always.contains(key));
    let extra = shape
        .on_create
        .iter()
        .map(|(key, value)| (*key, Node::Bool(*value)));
    Node::Object(
        members
            .chain(extra)
            .map(|(key, node)| (key.to_string(), node))
            .collect(),
    )
}

fn upsert_json(
    dialect: &'static Dialect,
    text: &str,
    name: &str,
    config: &McpServerConfig,
) -> Result<String, String> {
    let root = json_edit::parse(text)?;
    let slot = find(dialect, &root, name)?;
    let (out, path) = match &slot {
        Some(slot) => (update(dialect, text, slot, config)?, slot.path()),
        None => {
            let Body::Json(shape) = &mcp_dialect::effective(dialect, text).body else {
                return Err("不是 JSON 配置".to_string());
            };
            let path = [shape.section, &[name]].concat();
            let entry = new_entry(shape, members(dialect, shape, config));
            (json_edit::set(text, &path, &entry)?, path)
        }
    };
    let written = read(dialect, &out, name)?.ok_or("编辑后找不到 MCP 条目")?;
    if normalized(dialect, &written.config) != normalized(dialect, config) {
        return Err("编辑后的 MCP 条目校验不一致".to_string());
    }
    unchanged_elsewhere(text, &out, &path)?;
    Ok(out)
}

fn update(
    dialect: &'static Dialect,
    text: &str,
    slot: &Slot,
    config: &McpServerConfig,
) -> Result<String, String> {
    let shape = slot.shape;
    let object = slot.object()?;
    let has = |key: &str| object.contains_key(key);
    let old = slot.entry(dialect)?.config;
    let transport = |config| normalized(dialect, config).transport;
    let switched = transport(&old) != transport(config);
    let remote = config.transport != McpTransport::Stdio;
    let mut wanted = members(dialect, shape, config);
    let mut gone: Vec<&str> = Vec::new();
    if switched && remote != (old.transport != McpTransport::Stdio) {
        gone.extend(if remote {
            ["command", "args", shape.env, "cwd", "envFile"]
        } else {
            let headers = shape.headers.unwrap_or("headers");
            [
                shape.url,
                shape.url_alias.unwrap_or(shape.url),
                headers,
                "oauth",
                "headersHelper",
            ]
        });
    }
    if let Some(kind) = shape.kind.as_ref().filter(|kind| has(kind.key)) {
        if !switched {
            // 传输方式没变时，用户的等价写法（例如 streamable-http）不改。
            wanted.retain(|(key, _)| *key != kind.key);
        } else if wanted.iter().all(|(key, _)| *key != kind.key) {
            gone.push(kind.key);
        }
    }
    if let Some(alias) = shape.url_alias.filter(|alias| remote && has(alias)) {
        match wanted.iter_mut().find(|(key, _)| *key == shape.url) {
            Some((key, _)) if !has(shape.url) => *key = alias,
            _ => gone.push(alias),
        }
    }
    let empty = wanted.iter().filter(|(_, node)| is_empty(node));
    gone.extend(empty.map(|(key, _)| *key));
    let at = |key| [slot.path().as_slice(), &[key]].concat();
    let mut out = text.to_string();
    for key in gone {
        out = json_edit::remove(&out, &at(key))?;
    }
    for (key, node) in wanted.iter().filter(|(_, node)| !is_empty(node)) {
        out = json_edit::set(&out, &at(key), node)?;
    }
    Ok(out)
}

/// 除了这个条目，前后两份的内容必须一样。
fn unchanged_elsewhere(before: &str, after: &str, path: &[&str]) -> Result<(), String> {
    let rest = |text: &str| -> Result<Value, String> {
        let mut root = json_edit::parse(text)?;
        prune(&mut root, path);
        Ok(root)
    };
    if rest(before)? == rest(after)? {
        return Ok(());
    }
    Err("编辑影响了条目以外的内容".to_string())
}

/// 去掉路径上的成员，连同因此变空的上级。
fn prune(value: &mut Value, path: &[&str]) {
    let (Some(object), Some((key, below))) = (value.as_object_mut(), path.split_first()) else {
        return;
    };
    let Some(child) = object.get_mut(*key) else {
        return;
    };
    prune(child, below);
    if below.is_empty() || child.as_object().is_some_and(Map::is_empty) {
        object.remove(*key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_dialect::{CLAUDE, CODEX, GENERIC, OPENCODE, TRAE};

    fn config_stdio() -> McpServerConfig {
        McpServerConfig {
            name: "s".to_string(),
            transport: McpTransport::Stdio,
            command: Some("npx".to_string()),
            args: vec!["-y".to_string(), "s-mcp@2".to_string()],
            env: [("KEY".to_string(), "value".to_string())]
                .into_iter()
                .collect(),
            url: None,
            headers: Default::default(),
            disabled: false,
        }
    }

    fn config_http() -> McpServerConfig {
        McpServerConfig {
            name: "s".to_string(),
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            env: Default::default(),
            url: Some("https://a.example/mcp".to_string()),
            headers: [("X-Key".to_string(), "v".to_string())]
                .into_iter()
                .collect(),
            disabled: false,
        }
    }

    /// 更新保留用户字段与条目内注释：before → after 整体文本。
    /// 每个方言一张表（注释场景共用 claude，因为注释处理在 json_edit 层与方言无关）。
    #[test]
    fn updates_keep_user_fields_exact_texts() {
        let cases: [(&crate::mcp_dialect::Dialect, &str, &str); 4] = [
            (
                &CLAUDE,
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@1\"],\n      \"env\": {},\n      \"timeout\": 600000,\n      \"alwaysLoad\": true\n    }\n  }\n}",
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@2\"],\n      \"env\": {\n        \"KEY\": \"value\"\n      },\n      \"timeout\": 600000,\n      \"alwaysLoad\": true\n    }\n  }\n}",
            ),
            (
                &OPENCODE,
                "{\n  \"mcp\": {\n    \"s\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"s-mcp@1\"],\n      \"enabled\": false, // 用户停用\n      \"timeout\": 90000\n    }\n  }\n}",
                "{\n  \"mcp\": {\n    \"s\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"s-mcp@2\"],\n      \"enabled\": false, // 用户停用\n      \"timeout\": 90000,\n      \"environment\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}",
            ),
            (
                &OPENCODE,
                "{\n  \"mcp\": {\n    \"servers\": {\n      \"s\": {\n        \"type\": \"local\",\n        \"command\": [\"npx\", \"-y\", \"s-mcp@1\"],\n        \"disabled\": true\n      }\n    }\n  }\n}",
                "{\n  \"mcp\": {\n    \"servers\": {\n      \"s\": {\n        \"type\": \"local\",\n        \"command\": [\"npx\", \"-y\", \"s-mcp@2\"],\n        \"disabled\": true,\n        \"environment\": {\n          \"KEY\": \"value\"\n        }\n      }\n    }\n  }\n}",
            ),
            (
                &TRAE,
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@1\"],\n      \"disabled\": true\n    }\n  }\n}",
                "{\n  \"mcpServers\": {\n    \"s\": {\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"s-mcp@2\"],\n      \"disabled\": true,\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}",
            ),
        ];
        for (dialect, before, after) in cases {
            assert_eq!(
                upsert(dialect, before, "s", &config_stdio()).as_deref(),
                Ok(after),
                "{} 更新",
                dialect.name
            );
            // 幂等
            assert_eq!(
                upsert(dialect, after, "s", &config_stdio()).as_deref(),
                Ok(after),
                "{} 幂等",
                dialect.name
            );
        }
    }

    /// 条目内的注释：键上方、键行尾、数组元素之间，更新后一字不动。
    #[test]
    fn update_keeps_comments_inside_entry_exact_text() {
        let before = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      // 启动命令\n      \"command\": \"npx\", // 用 npx 跑\n      \"args\": [\n        \"-y\",\n        // 版本\n        \"s-mcp@1\"\n      ],\n      \"env\": {}\n    }\n  }\n}";
        let after = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      // 启动命令\n      \"command\": \"npx\", // 用 npx 跑\n      \"args\": [\n        \"-y\",\n        // 版本\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}";
        assert_eq!(
            upsert(&CLAUDE, before, "s", &config_stdio()).as_deref(),
            Ok(after)
        );
    }

    /// 传输方式往返切换：另一侧的键清掉，用户字段留着。
    #[test]
    fn transport_switch_both_directions_exact_texts() {
        let stdio_before = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [],\n      \"env\": {},\n      \"timeout\": 5\n    }\n  }\n}";
        let http_after = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"http\",\n      \"timeout\": 5,\n      \"url\": \"https://a.example/mcp\",\n      \"headers\": {\n        \"X-Key\": \"v\"\n      }\n    }\n  }\n}";
        let back = "{\n  \"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"timeout\": 5,\n      \"command\": \"npx\",\n      \"args\": [\n        \"-y\",\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}";
        let to_http = upsert(&CLAUDE, stdio_before, "s", &config_http()).unwrap();
        assert_eq!(to_http, http_after, "stdio → http");
        assert_eq!(
            upsert(&CLAUDE, &to_http, "s", &config_stdio()).as_deref(),
            Ok(back),
            "http → stdio"
        );
    }

    /// 新条目进已有 section：整体文本。
    #[test]
    fn new_entry_in_existing_section_exact_text() {
        let before =
            "{\n  \"mcpServers\": {\n    \"a\": {\"type\": \"stdio\", \"command\": \"x\"}\n  }\n}";
        let after = "{\n  \"mcpServers\": {\n    \"a\": {\"type\": \"stdio\", \"command\": \"x\"},\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\n        \"-y\",\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }\n}";
        assert_eq!(
            upsert(&CLAUDE, before, "s", &config_stdio()).as_deref(),
            Ok(after)
        );
    }

    /// 资源库里的各种引用写法：写成工具的写法，读回都是 ${TOKEN}。
    #[test]
    fn reference_notations_from_the_library() {
        for notation in [
            "$TOKEN",
            "%TOKEN%",
            "Bearer $TOKEN",
            "{env:TOKEN}",
            "${env:TOKEN}",
        ] {
            let mut config = config_http();
            config.headers = [("X-Key".to_string(), notation.to_string())]
                .into_iter()
                .collect();
            let claude_value = if notation.starts_with("Bearer ") {
                "Bearer ${TOKEN}"
            } else {
                "${TOKEN}"
            };
            let opencode_value = if notation.starts_with("Bearer ") {
                "Bearer {env:TOKEN}"
            } else {
                "{env:TOKEN}"
            };
            let claude = upsert(&CLAUDE, "", "s", &config).unwrap();
            let expected_claude = format!(
                "{{\n  \"mcpServers\": {{\n    \"s\": {{\n      \"type\": \"http\",\n      \"url\": \"https://a.example/mcp\",\n      \"headers\": {{\n        \"X-Key\": \"{claude_value}\"\n      }}\n    }}\n  }}\n}}\n"
            );
            assert_eq!(claude, expected_claude, "claude {notation}");
            let opencode = upsert(&OPENCODE, "", "s", &config).unwrap();
            let expected_opencode = format!(
                "{{\n  \"mcp\": {{\n    \"s\": {{\n      \"type\": \"remote\",\n      \"url\": \"https://a.example/mcp\",\n      \"headers\": {{\n        \"X-Key\": \"{opencode_value}\"\n      }},\n      \"enabled\": true\n    }}\n  }}\n}}\n"
            );
            assert_eq!(opencode, expected_opencode, "opencode {notation}");
            for (dialect, text) in [(&CLAUDE, claude), (&OPENCODE, opencode)] {
                let entry = read(dialect, &text, "s").unwrap().expect("读回");
                let expected = if notation.starts_with("Bearer ") {
                    "Bearer ${TOKEN}"
                } else {
                    "${TOKEN}"
                };
                assert_eq!(
                    entry.config.headers.get("X-Key").map(String::as_str),
                    Some(expected),
                    "{} 读回 {notation}",
                    dialect.name
                );
            }
        }
    }

    /// 名字里有引号、反斜杠、CJK；文件里用 \u 转义写的名字也能读、改、删。
    #[test]
    fn names_with_escapes_and_cjk() {
        for name in ["a\"b\\c", "文件服务", "ab"] {
            let text = match name {
                "ab" => "{\n  \"mcpServers\": {\n    \"a\\u0062\": {\"type\": \"stdio\", \"command\": \"x\"}\n  }\n}",
                _ => &*format!(
                    "{{\n  \"mcpServers\": {{\n    {}: {{\"type\": \"stdio\", \"command\": \"x\"}}\n  }}\n}}",
                    serde_json::to_string(name).unwrap()
                ),
            };
            let entry = read(&CLAUDE, text, name)
                .unwrap_or_else(|error| panic!("{name} 读取失败：{error}"))
                .unwrap_or_else(|| panic!("{name} 应能读到"));
            assert_eq!(entry.config.name, name);
            let updated = upsert(&CLAUDE, text, name, &config_stdio())
                .unwrap_or_else(|error| panic!("{name} 更新失败：{error}"));
            let entry = read(&CLAUDE, &updated, name)
                .unwrap()
                .unwrap_or_else(|| panic!("{name} 更新后应能读到"));
            assert_eq!(entry.config.args, vec!["-y", "s-mcp@2"]);
            let removed = remove(&CLAUDE, &updated, name).unwrap();
            assert!(
                read(&CLAUDE, &removed, name).unwrap().is_none(),
                "{name} 删除后应读不到"
            );
        }
    }

    #[test]
    fn opencode_v2_read_write() {
        let text = "{\"mcp\":{\"timeout\":{\"startup\":1},\"servers\":{\"docs\":{\"type\":\"remote\",\"url\":\"https://a.example/mcp\",\"disabled\":true}}}}";
        let all = read_all(&OPENCODE, text).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].config.name, "docs");
        assert!(all[0].config.disabled);
        // 新条目写到 servers 下，不带 enabled
        let after = upsert(&OPENCODE, text, "n", &config_http()).unwrap();
        let parsed = json_edit::parse(&after).unwrap();
        let entry = &parsed["mcp"]["servers"]["n"];
        assert!(entry.is_object(), "{after}");
        assert!(entry.get("enabled").is_none(), "{after}");
    }

    #[test]
    fn opencode_v2_refuses_sse_v1_accepts() {
        let v2 = "{\"mcp\":{\"servers\":{}}}";
        let sse = McpServerConfig {
            transport: McpTransport::Sse,
            ..config_http()
        };
        let reason = refusal(&OPENCODE, v2, &sse).expect("V2 应拒绝 SSE");
        assert!(reason.contains("SSE"), "{reason}");
        let v1 = "{\"mcp\":{}}";
        assert!(refusal(&OPENCODE, v1, &sse).is_none());
    }

    #[test]
    fn mixed_file_edits_v1_in_place() {
        let text = "{\n  \"mcp\": {\n    \"old\": {\n      \"type\": \"local\",\n      \"command\": [\"npx\", \"-y\", \"s-mcp@1\"],\n      \"enabled\": true\n    },\n    \"servers\": {}\n  }\n}";
        let after = upsert(&OPENCODE, text, "old", &config_stdio()).unwrap();
        let parsed = json_edit::parse(&after).unwrap();
        assert!(parsed["mcp"]["old"].is_object(), "{after}");
        assert_eq!(parsed["mcp"]["old"]["command"][2], "s-mcp@2");
        // 不会挪进 servers
        assert!(parsed["mcp"]["servers"].get("old").is_none());
    }

    #[test]
    fn bearer_per_dialect() {
        let mut config = config_http();
        config.headers = [("Authorization".to_string(), "Bearer ${T}".to_string())]
            .into_iter()
            .collect();
        let claude = upsert(&CLAUDE, "", "s", &config).unwrap();
        assert!(claude.contains("Bearer ${T}"), "{claude}");
        let opencode = upsert(&OPENCODE, "", "s", &config).unwrap();
        assert!(opencode.contains("Bearer {env:T}"), "{opencode}");
        let codex = upsert(&CODEX, "", "s", &config).unwrap();
        assert!(codex.contains("bearer_token_env_var = \"T\""), "{codex}");
        let trae = upsert(&TRAE, "", "s", &config);
        assert!(trae.is_err(), "trae 应写不出引用");
        for (dialect, text) in [(&CLAUDE, claude), (&OPENCODE, opencode), (&CODEX, codex)] {
            let entry = read(dialect, &text, "s").unwrap().expect("读回");
            assert_eq!(
                entry
                    .config
                    .headers
                    .get("Authorization")
                    .map(String::as_str),
                Some("Bearer ${T}"),
                "{} 读回",
                dialect.name
            );
        }
    }

    /// 从适配器迁移过来的读取行为：streamable-http 是 http；opencode V1 的 enabled=false 是停用；
    /// 没有 type 时按有无 url 推断。
    #[test]
    fn reading_covers_legacy_adapter_cases() {
        let streamable = read(
            &CLAUDE,
            "{\"mcpServers\":{\"a\":{\"type\":\"streamable-http\",\"url\":\"https://x.example/mcp\"}}}",
            "a",
        )
        .unwrap()
        .expect("条目");
        assert_eq!(streamable.config.transport, McpTransport::Http);

        let v1 = read(
            &OPENCODE,
            "{\"mcp\":{\"a\":{\"type\":\"local\",\"command\":[\"x\"],\"enabled\":false}}}",
            "a",
        )
        .unwrap()
        .expect("条目");
        assert!(v1.config.disabled, "V1 enabled=false 是停用");

        let inferred = read(
            &CLAUDE,
            "{\"mcpServers\":{\"a\":{\"command\":\"x\"},\"b\":{\"url\":\"https://x.example/mcp\"}}}",
            "a",
        )
        .unwrap()
        .expect("条目");
        assert_eq!(inferred.config.transport, McpTransport::Stdio);
        let inferred_remote = read(
            &CLAUDE,
            "{\"mcpServers\":{\"a\":{\"command\":\"x\"},\"b\":{\"url\":\"https://x.example/mcp\"}}}",
            "b",
        )
        .unwrap()
        .expect("条目");
        assert_eq!(inferred_remote.config.transport, McpTransport::Http);
    }

    #[test]
    fn bom_and_blank() {
        let bom_json = "\u{feff}{\"mcpServers\":{}}";
        let after = upsert(&CLAUDE, bom_json, "s", &config_stdio()).unwrap();
        assert!(after.starts_with('\u{feff}'), "BOM 保留");
        let blank = upsert(&CLAUDE, "", "s", &config_stdio()).unwrap();
        assert!(read(&CLAUDE, &blank, "s").unwrap().is_some());
        let zero = read_all(&CLAUDE, "").unwrap();
        assert!(zero.is_empty());
        let toml_bom = format!(
            "\u{feff}{}",
            upsert(&CODEX, "", "s", &config_stdio()).unwrap()
        );
        assert!(read(&CODEX, &toml_bom, "s").unwrap().is_some());
    }

    #[test]
    fn ws_unsupported_and_dropped() {
        let text = "{\"mcpServers\":{\"w\":{\"type\":\"ws\",\"url\":\"wss://x\"},\"c\":{\"command\":\"npx\",\"cwd\":\"/tmp\",\"args\":[\"a\",1]}}}";
        let all = read_all(&CLAUDE, text).unwrap();
        let w = all
            .iter()
            .find(|entry| entry.config.name == "w")
            .expect("w");
        assert_eq!(w.unsupported.as_deref(), Some("ws"));
        let c = all
            .iter()
            .find(|entry| entry.config.name == "c")
            .expect("c");
        assert!(c.dropped.contains(&"cwd".to_string()), "{:?}", c.dropped);
        assert!(c.dropped.contains(&"args".to_string()), "{:?}", c.dropped);
    }

    #[test]
    fn remove_then_add_roundtrip_jsonc() {
        let before = "{\n  \"mcpServers\": {\n    // \"old\": {},\n    \"a\": {\"type\": \"stdio\", \"command\": \"x\"} // 行尾\n  }\n}";
        let added = upsert(&CLAUDE, before, "n", &config_stdio()).unwrap();
        let removed = remove(&CLAUDE, &added, "n").unwrap();
        assert_eq!(removed, before);
    }

    /// 约 200 KB 的 `.claude.json`：长小数、大整数、转义都不能重写，只多出这一个条目。
    #[test]
    fn a_large_file_only_changes_in_one_place() {
        let mut text = String::from("{\n  \"numStartups\": 3,\n  \"projects\": {\n");
        for index in 0..400 {
            text += &format!(
                "    \"/p{index}\": {{\"history\": [\"{}\"], \"cost\": 0.1000000000000000055, \"id\": 9007199254740993, \"title\": \"\\u4e2d\"}},\n",
                "x".repeat(400)
            );
        }
        text += "    \"/last\": {}\n  },\n  \"mcpServers\": {},\n  \"tail\": 1.50\n}\n";
        assert!(text.len() > 190_000);
        let after = upsert(&CLAUDE, &text, "s", &config_stdio()).unwrap();
        let expected = text.replace(
            "\"mcpServers\": {}",
            "\"mcpServers\": {\n    \"s\": {\n      \"type\": \"stdio\",\n      \"command\": \"npx\",\n      \"args\": [\n        \"-y\",\n        \"s-mcp@2\"\n      ],\n      \"env\": {\n        \"KEY\": \"value\"\n      }\n    }\n  }",
        );
        assert!(after == expected);
        assert!(remove(&CLAUDE, &after, "s").unwrap() == text);
    }

    /// 地址写在 `serverUrl`（也认 `url`）、传输方式只在 SSE 时写明的写法。
    static ALIASED: Dialect = Dialect {
        name: "aliased",
        body: Body::Json(JsonShape {
            section: &["mcpServers"],
            kind: Some(mcp_dialect::Kind {
                key: "transport",
                stdio: None,
                http: None,
                sse: Some("sse"),
            }),
            joined: false,
            env: "env",
            url: "serverUrl",
            url_alias: Some("url"),
            headers: Ok("headers"),
            always: &[],
            on_create: &[],
            disabled: Some(("disabled", true)),
        }),
        refs: mcp_dialect::RefSupport {
            headers: RefStyle::Dollar,
            env: RefStyle::None,
            launch: RefStyle::None,
        },
        sse: Sse::Marked,
        extensions: &["json"],
    };

    #[test]
    fn an_update_writes_the_address_where_the_user_has_it() {
        let sse = McpServerConfig {
            transport: McpTransport::Sse,
            ..config_http()
        };
        let cases = [
            (
                config_http(),
                r#"{"mcpServers": {"s": {"url": "https://old.example", "cwd": "/x", "disabled": true}}}"#,
                r#"{"mcpServers": {"s": {"url": "https://a.example/mcp", "cwd": "/x", "disabled": true, "headers": {"X-Key": "v"}}}}"#,
            ),
            (
                config_http(),
                r#"{"mcpServers": {"s": {"serverUrl": "https://old.example", "url": "https://older.example"}}}"#,
                r#"{"mcpServers": {"s": {"serverUrl": "https://a.example/mcp", "headers": {"X-Key": "v"}}}}"#,
            ),
            (
                config_http(),
                r#"{"mcpServers": {"s": {"transport": "sse", "serverUrl": "https://old.example", "headers": {"A": "1"}}}}"#,
                r#"{"mcpServers": {"s": {"serverUrl": "https://a.example/mcp", "headers": {"X-Key": "v"}}}}"#,
            ),
            (
                config_http(),
                r#"{"mcpServers": {"s": {"transport": "streamable-http", "serverUrl": "https://old.example"}}}"#,
                r#"{"mcpServers": {"s": {"transport": "streamable-http", "serverUrl": "https://a.example/mcp", "headers": {"X-Key": "v"}}}}"#,
            ),
            (
                sse,
                r#"{"mcpServers": {"s": {"command": "npx", "env": {"A": "1"}, "cwd": "/x", "note": "我的"}}}"#,
                r#"{"mcpServers": {"s": {"note": "我的", "transport": "sse", "serverUrl": "https://a.example/mcp", "headers": {"X-Key": "v"}}}}"#,
            ),
            (
                config_stdio(),
                r#"{"mcpServers": {"s": {"url": "https://old.example", "oauth": {}, "note": "我的"}}}"#,
                r#"{"mcpServers": {"s": {"note": "我的", "command": "npx", "args": ["-y", "s-mcp@2"], "env": {"KEY": "value"}}}}"#,
            ),
        ];
        for (config, before, after) in cases {
            assert_eq!(upsert(&ALIASED, before, "s", &config).as_deref(), Ok(after));
            assert_eq!(upsert(&ALIASED, after, "s", &config).as_deref(), Ok(after));
        }
    }

    #[test]
    fn entries_are_read_in_every_accepted_spelling() {
        let text = r#"{"mcpServers": {
            "joined": {"command": ["npx", "-y"], "args": ["a", 1], "env": {"A": "1", "N": 2}},
            "split": {"type": "stdio", "command": "npx", "args": ["-y"], "cwd": "/x", "disabled": true},
            "web": {"url": "https://a.example", "args": ["多余"], "headers": {"A": "${env:X}"}},
            "both": {"serverUrl": "https://a.example", "url": "https://b.example"},
            "events": {"transport": "SSE", "url": "https://a.example"},
            "socket": {"type": "WebSocket", "url": "wss://a.example"},
            "broken": 1
        }}"#;
        let entries = read_all(&ALIASED, text).unwrap();
        let shown: Vec<String> = entries
            .iter()
            .map(
                |Entry {
                     config,
                     dropped,
                     unsupported,
                 }| {
                    let headers: BTreeMap<_, _> = config.headers.iter().collect();
                    format!(
                        "{} {} {:?} {:?} {:?} {:?} {headers:?} {} {dropped:?} {unsupported:?}",
                        config.name,
                        normalized(&ALIASED, config).transport,
                        config.command.as_deref().unwrap_or("-"),
                        config.args,
                        config.env,
                        config.url.as_deref().unwrap_or("-"),
                        config.disabled,
                    )
                },
            )
            .collect();
        let expected = [
            r#"both http "-" [] {} "https://a.example" {} false [] None"#,
            r#"events sse "-" [] {} "https://a.example" {} false [] None"#,
            r#"joined stdio "npx" ["-y", "a"] {"A": "1"} "-" {} false ["args", "env.N"] None"#,
            r#"socket http "-" [] {} "wss://a.example" {} false [] Some("WebSocket")"#,
            r#"split stdio "npx" ["-y"] {} "-" {} true ["cwd"] None"#,
            r#"web http "-" ["多余"] {} "https://a.example" {"A": "${X}"} false [] None"#,
        ];
        let mut shown = shown;
        shown.sort();
        assert_eq!(shown, expected);
    }

    #[test]
    fn a_partial_opencode_entry_is_not_listed_but_never_overwritten_silently() {
        let text = r#"{"mcp": {"s": {"enabled": false}, "timeout": {"startup": 1}}}"#;
        assert!(read_all(&OPENCODE, text).unwrap().is_empty());
        assert!(read(&OPENCODE, text, "s").unwrap().is_some());
        assert!(read(&OPENCODE, text, "timeout").unwrap().is_none());
        let error = read(&CLAUDE, r#"{"mcpServers": []}"#, "s").map(drop);
        assert_eq!(error.unwrap_err(), "配置里的 mcpServers 不是 JSON 对象");
        let error = read(&CLAUDE, r#"{"mcpServers": {"s": 1}}"#, "s").map(drop);
        assert_eq!(error.unwrap_err(), "MCP 条目 s 不是 JSON 对象");
    }

    /// 每种工具：库里的字段值、写进文件前的值；`明文` 表示换成真实值，`缺` 表示要拦住。
    #[test]
    fn references_a_tool_cannot_expand_become_real_values() {
        let lookup = |name: &str| (name == "SET").then(|| "真实值".to_string());
        let cases: [(&'static Dialect, &str, &str, &str, &str); 13] = [
            (&CLAUDE, "args[0]", "${SET}", "${SET}", ""),
            (&OPENCODE, "env.K", "Bearer $SET", "Bearer ${SET}", ""),
            (&OPENCODE, "env.K", "${SET:-x}", "真实值", "明文"),
            (&OPENCODE, "env.K", "${NONE:-默认}", "默认", "明文"),
            (&CODEX, "env.SET", "${SET}", "${SET}", ""),
            (&CODEX, "env.K", "${SET}", "真实值", "明文"),
            (&CODEX, "args[0]", "--k=${SET}", "--k=真实值", "明文"),
            (
                &CODEX,
                "headers.Authorization",
                "Bearer ${SET}",
                "Bearer ${SET}",
                "",
            ),
            (
                &CODEX,
                "headers.X",
                "Bearer ${SET}",
                "Bearer 真实值",
                "明文",
            ),
            (&CODEX, "headers.X", "${NONE}", "${NONE}", ""),
            (&TRAE, "env.K", "%SET%", "真实值", "明文"),
            (&TRAE, "env.K", "${SET}${NONE}", "${SET}${NONE}", "缺"),
            (
                &TRAE,
                "args[0]",
                "${workspaceFolder}/$SET",
                "${workspaceFolder}/$SET",
                "",
            ),
        ];
        for (dialect, field, value, expected, note) in cases {
            let mut config = config_stdio();
            config.env.clear();
            let (group, name) = field.split_once('.').unwrap_or((field, ""));
            match group {
                "env" => drop(config.env.insert(name.to_string(), value.to_string())),
                "headers" => {
                    config = config_http();
                    config.headers = [(name.to_string(), value.to_string())].into();
                }
                _ => config.args = vec![value.to_string()],
            }
            let fitted = fit(dialect, &config, &lookup);
            let written = match group {
                "env" => &fitted.config.env[name],
                "headers" => &fitted.config.headers[name],
                _ => &fitted.config.args[0],
            };
            let label = format!("{} {field} {value}", dialect.name);
            assert_eq!(written, expected, "{label}");
            let plaintext: &[&str] = if note == "明文" { &[field] } else { &[] };
            assert_eq!(fitted.plaintext, plaintext, "{label}");
            let unset = if note == "缺" {
                vec![(field.into(), "NONE".into())]
            } else {
                Vec::new()
            };
            assert_eq!(fitted.unset, unset, "{label}");
            let refused = upsert(dialect, "", "s", &config).err();
            let expected = (!note.is_empty())
                .then(|| format!("{field} 里的环境变量引用不能写成这个工具的写法"));
            assert_eq!(refused, expected, "{label}");
            let variable = if value.contains("NONE") {
                "NONE"
            } else {
                "SET"
            };
            assert!(render(dialect, "s", &config).contains(variable), "{label}");
        }
    }

    #[test]
    fn idempotence_all_dialects() {
        for dialect in [&CLAUDE, &OPENCODE, &TRAE, &CODEX, &GENERIC] {
            for config in [config_stdio(), config_http()] {
                if let Ok(once) = upsert(dialect, "", "s", &config) {
                    let twice = upsert(dialect, &once, "s", &config)
                        .unwrap_or_else(|e| panic!("{} 第二次写入失败：{e}", dialect.name));
                    assert_eq!(once, twice, "{} 不是幂等的", dialect.name);
                }
            }
        }
    }
}
