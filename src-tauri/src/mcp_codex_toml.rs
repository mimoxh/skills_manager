//! Codex `config.toml` 里的 MCP 条目。
//!
//! 新增和删除按原文的行切；修改时只把这个条目自己的几行交给 toml_edit。文件其余部分一个字节都不动，
//! 包括换行方式、注释和空行。传进来的文本不带 BOM，配置里的引用已统一成 `${NAME}`。

use crate::{
    mcp_config_edit::{normalized, Entry},
    mcp_dialect::CODEX,
    mcp_refs,
    models::{McpServerConfig, McpTransport},
};
use std::{collections::BTreeMap, ops::Range};
use toml_edit::{Array, Document, Item, Table, TableLike, Value};

const SECTION: &str = "mcp_servers";
const STDIO_KEYS: [&str; 5] = ["command", "args", "env", "env_vars", "cwd"];
const REMOTE_KEYS: [&str; 5] = [
    "url",
    "bearer_token_env_var",
    "http_headers",
    "env_http_headers",
    "http_headers_helper",
];

pub(crate) fn read_all(text: &str) -> Result<Vec<Entry>, String> {
    let doc = parse(text)?;
    let section = doc.get(SECTION).and_then(Item::as_table_like);
    Ok(section
        .into_iter()
        .flat_map(|section| section.iter())
        .filter_map(|(name, item)| Some(entry(name, item.as_table_like()?)))
        .collect())
}

pub(crate) fn read(text: &str, name: &str) -> Result<Option<Entry>, String> {
    let doc = parse(text)?;
    let Some(item) = find(&doc, name) else {
        return Ok(None);
    };
    let table = item.as_table_like().ok_or_else(|| not_a_table(name))?;
    Ok(Some(entry(name, table)))
}

/// 新增或修改一个条目。修改只动本程序负责的键，停用、超时等用户字段和注释都留着。
pub(crate) fn upsert(text: &str, name: &str, config: &McpServerConfig) -> Result<String, String> {
    let doc = parse(text)?;
    if doc.get(SECTION).is_some_and(|section| !section.is_table()) {
        return Err("mcp_servers 必须是 TOML 表，不能是行内表或其他值".to_string());
    }
    let out = match find(&doc, name) {
        None => insert(text, &new_entry(name, config, true)?)?,
        Some(item) if item.is_table_like() => update(text, name, config)?,
        Some(_) => return Err(not_a_table(name)),
    };
    let written = read(&out, name)?.ok_or("编辑后找不到 MCP 条目")?;
    if normalized(&CODEX, &written.config) != normalized(&CODEX, config) {
        return Err("编辑后的 MCP 条目校验不一致".to_string());
    }
    unchanged_elsewhere(text, &out, name)?;
    Ok(out)
}

/// 删除一个条目；上方的注释留着，因为分不清它说的是这个条目还是下面的内容。
pub(crate) fn remove(text: &str, name: &str) -> Result<String, String> {
    let mut doc = parse(text)?;
    if find(&doc, name).is_none() {
        return Ok(text.to_string());
    }
    let regions = regions(text, name)?;
    let out = if regions.is_empty() {
        // 写成行内表或点分键，没有自己的表头。
        if let Some(section) = doc.get_mut(SECTION).and_then(Item::as_table_like_mut) {
            section.remove(name);
        }
        like(&doc.to_string(), text)
    } else {
        regions
            .iter()
            .rev()
            .fold(text.to_string(), |text, region| cut(&text, region))
    };
    if find(&parse(&out)?, name).is_some() {
        return Err("编辑后 MCP 条目仍然存在".to_string());
    }
    unchanged_elsewhere(text, &out, name)?;
    Ok(out)
}

/// 预览里显示的条目；Codex 写不出来的引用按 `${NAME}` 显示。
pub(crate) fn render(name: &str, config: &McpServerConfig) -> String {
    new_entry(name, config, false).unwrap_or_default()
}

// ── 读 ────────────────────────────────────────────────────────────────

/// 解析失败时只说在哪里，不带出原文。
fn parse(text: &str) -> Result<Document, String> {
    text.parse::<Document>().map_err(|error| {
        let at = error.span().map_or(0, |span| span.start.min(text.len()));
        let before = String::from_utf8_lossy(&text.as_bytes()[..at]);
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |line| line.chars().count())
            + 1;
        format!("TOML parse error at line {line}, column {column}")
    })
}

fn find<'a>(doc: &'a Document, name: &str) -> Option<&'a Item> {
    doc.get(SECTION)?.as_table_like()?.get(name)
}

fn not_a_table(name: &str) -> String {
    format!("MCP 条目 {name} 不是 TOML 表")
}

fn reference(variable: &str) -> String {
    format!("${{{variable}}}")
}

fn entry(name: &str, table: &dyn TableLike) -> Entry {
    let mut config = McpServerConfig {
        name: name.to_string(),
        transport: McpTransport::Stdio,
        command: None,
        args: Vec::new(),
        env: Default::default(),
        url: None,
        headers: Default::default(),
        disabled: false,
        timeout_sec: None,
    };
    let mut dropped = Vec::new();
    let (mut env_names, mut header_names, mut bearer) = (Vec::new(), Vec::new(), None);
    for (key, item) in table.iter() {
        let text = item.as_str().map(str::to_string);
        match key {
            "command" => config.command = text,
            "url" => config.url = text,
            "bearer_token_env_var" => bearer = text,
            "enabled" => config.disabled = item.as_bool() == Some(false),
            "args" => {
                let values = item.as_array().map(|array| array.iter());
                for value in values.into_iter().flatten() {
                    match value.as_str() {
                        Some(text) => config.args.push(text.to_string()),
                        None => dropped.push(key.to_string()),
                    }
                }
            }
            "env" | "http_headers" | "env_http_headers" => {
                let fields = item.as_table_like().map(|table| table.iter());
                for (name, value) in fields.into_iter().flatten() {
                    let Some(value) = value.as_str() else {
                        dropped.push(format!("{key}.{name}"));
                        continue;
                    };
                    let (name, value) = (name.to_string(), value.to_string());
                    match key {
                        "env" => drop(config.env.insert(name, value)),
                        "http_headers" => drop(config.headers.insert(name, value)),
                        _ => header_names.push((name, value)),
                    }
                }
            }
            "env_vars" => {
                let values = item.as_array().map(|array| array.iter());
                for value in values.into_iter().flatten() {
                    match forwarded(value) {
                        Some(variable) => env_names.push(variable.to_string()),
                        None => dropped.push(key.to_string()),
                    }
                }
            }
            _ => dropped.push(key.to_string()),
        }
    }
    dropped.dedup();
    // 同名时以写明的值为准。
    for variable in env_names {
        let value = reference(&variable);
        config.env.entry(variable).or_insert(value);
    }
    for (name, variable) in header_names {
        config.headers.entry(name).or_insert(reference(&variable));
    }
    let authorized = |name: &String| name.eq_ignore_ascii_case("authorization");
    if let (Some(variable), false) = (bearer, config.headers.keys().any(authorized)) {
        config.headers.insert(
            "Authorization".to_string(),
            format!("Bearer {}", reference(&variable)),
        );
    }
    if config.url.is_some() {
        config.transport = McpTransport::Http;
    }
    Entry {
        config,
        dropped,
        unsupported: None,
    }
}

/// `env_vars` 的一项：从本机环境转发的变量名。
fn forwarded(value: &Value) -> Option<&str> {
    let Some(table) = value.as_inline_table() else {
        return value.as_str();
    };
    match table.get("source").map(Value::as_str) {
        None | Some(Some("local")) => table.get("name")?.as_str(),
        _ => None,
    }
}

// ── 改 ────────────────────────────────────────────────────────────────

fn new_entry(name: &str, config: &McpServerConfig, strict: bool) -> Result<String, String> {
    let mut table = Table::new();
    edit(&mut table, config, strict)?;
    let mut section = Table::new();
    section.set_implicit(true);
    section.insert(name, Item::Table(table));
    let mut doc = Document::new();
    doc.insert(SECTION, Item::Table(section));
    Ok(doc.to_string())
}

/// 把条目改成 `config`。`strict` 时，Codex 写不出来的引用报错；否则原样写出。
fn edit(entry: &mut dyn TableLike, config: &McpServerConfig, strict: bool) -> Result<(), String> {
    let check = |field: &str, value: &str| {
        if strict && !mcp_refs::names(value, false).is_empty() {
            return Err(format!("{field} 里的环境变量引用不能写成这个工具的写法"));
        }
        Ok(())
    };
    if config.transport == McpTransport::Stdio {
        REMOTE_KEYS.iter().for_each(|key| drop(entry.remove(key)));
        let command = config.command.as_deref().unwrap_or_default();
        check("command", command)?;
        for (index, arg) in config.args.iter().enumerate() {
            check(&format!("args[{index}]"), arg)?;
        }
        let (mut values, mut names) = (BTreeMap::new(), Vec::new());
        for (name, value) in &config.env {
            if whole_reference(value) == Some(name) {
                names.push(name.clone());
            } else {
                check(&format!("env.{name}"), value)?;
                values.insert(name.as_str(), value.as_str());
            }
        }
        names.sort();
        set(entry, "command", command);
        set_list(entry, "args", &config.args);
        if entry.get("env_vars").map(forwarded_names) != Some(names.clone()) {
            set_list(entry, "env_vars", &names);
        }
        set_map(entry, "env", &values);
    } else {
        STDIO_KEYS.iter().for_each(|key| drop(entry.remove(key)));
        let url = config.url.as_deref().unwrap_or_default();
        check("url", url)?;
        let (mut values, mut names, mut bearer) = (BTreeMap::new(), BTreeMap::new(), None);
        for (name, value) in &config.headers {
            let token = value.strip_prefix("Bearer ").and_then(whole_reference);
            if let (Some(variable), true) = (token, name.eq_ignore_ascii_case("authorization")) {
                bearer = Some(variable);
            } else if let Some(variable) = whole_reference(value) {
                names.insert(name.as_str(), variable);
            } else {
                check(&format!("headers.{name}"), value)?;
                values.insert(name.as_str(), value.as_str());
            }
        }
        set(entry, "url", url);
        match bearer {
            Some(variable) => set(entry, "bearer_token_env_var", variable),
            None => drop(entry.remove("bearer_token_env_var")),
        }
        set_map(entry, "http_headers", &values);
        set_map(entry, "env_http_headers", &names);
    }
    Ok(())
}

/// 整个值就是一个 `${NAME}`。
fn whole_reference(value: &str) -> Option<&str> {
    let name = value.strip_prefix("${")?.strip_suffix('}')?;
    (mcp_refs::names(value, false) == [name]).then_some(name)
}

fn forwarded_names(item: &Item) -> Vec<String> {
    let values = item.as_array().map(|array| array.iter());
    let names = values.into_iter().flatten().filter_map(forwarded);
    let mut names: Vec<String> = names.map(str::to_string).collect();
    names.sort();
    names
}

/// 换掉值，留住它前后的空白和行尾注释；没变就不动。
fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(value) if value.as_str() == Some(text) => {}
        Some(value) => {
            let decor = value.decor().clone();
            *value = Value::from(text);
            *value.decor_mut() = decor;
        }
        None => drop(table.insert(key, toml_edit::value(text))),
    }
}

/// 个数不变时逐个换，留住数组里的注释；变了就按原来的单行或多行重写。
fn set_list(table: &mut dyn TableLike, key: &str, items: &[String]) {
    if items.is_empty() {
        table.remove(key);
        return;
    }
    let mut list: Array = items.iter().collect();
    if let Some(old) = table.get_mut(key).and_then(Item::as_array_mut) {
        if old.len() == items.len() {
            for (index, item) in items.iter().enumerate() {
                if old.get(index).and_then(Value::as_str) != Some(item) {
                    old.replace(index, item);
                }
            }
            return;
        }
        let prefix = old
            .get(0)
            .and_then(|first| first.decor().prefix()?.as_str());
        if let Some((_, indent)) = prefix.and_then(|prefix| prefix.rsplit_once('\n')) {
            let prefix = format!("\n{indent}");
            list.iter_mut()
                .for_each(|item| item.decor_mut().set_prefix(prefix.clone()));
            list.set_trailing("\n");
            list.set_trailing_comma(true);
        }
        *list.decor_mut() = old.decor().clone();
        *old = list;
        return;
    }
    table.insert(key, toml_edit::value(list));
}

fn set_map(table: &mut dyn TableLike, key: &str, values: &BTreeMap<&str, &str>) {
    if values.is_empty() {
        table.remove(key);
        return;
    }
    if !table.get(key).is_some_and(Item::is_table_like) {
        table.insert(key, Item::Table(Table::new()));
    }
    let Some(map) = table.get_mut(key).and_then(Item::as_table_like_mut) else {
        return;
    };
    let gone: Vec<String> = map
        .iter()
        .filter(|(name, value)| value.is_str() && !values.contains_key(name))
        .map(|(name, _)| name.to_string())
        .collect();
    gone.iter().for_each(|name| drop(map.remove(name)));
    for (name, value) in values {
        set(map, name, value);
    }
}

fn update(text: &str, name: &str, config: &McpServerConfig) -> Result<String, String> {
    // 条目分散在几处、或写成行内表时，只能整份交给 toml_edit。
    let range = match regions(text, name)?.as_slice() {
        [only] => only.clone(),
        _ => 0..text.len(),
    };
    let part = &text[range.clone()];
    let mut doc = parse(part)?;
    let entry = doc
        .get_mut(SECTION)
        .and_then(|section| section.get_mut(name))
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| not_a_table(name))?;
    edit(entry, config, true)?;
    let mut out = text.to_string();
    out.replace_range(range, &like(&doc.to_string(), part));
    Ok(out)
}

fn insert(text: &str, entry: &str) -> Result<String, String> {
    let blocks = blocks(text)?;
    let last = blocks.iter().rev().find(|block| block.path[0] == SECTION);
    let (before, after) = text.split_at(last.map_or(text.len(), |block| block.tail));
    let newline = newline_of(text);
    let mut entry = entry.replace('\n', newline);
    let mut out = before.to_string();
    if !before.is_empty() && !before.ends_with('\n') {
        // 原文最后没有换行，写完也不留。
        out.push_str(newline);
        entry.truncate(entry.trim_end().len());
    }
    if !before.trim().is_empty() {
        out.push_str(newline);
    }
    Ok(out + &entry + after)
}

/// 切掉一段，连同把它和前文隔开的那个空行。
fn cut(text: &str, region: &Range<usize>) -> String {
    let (mut before, mut after) = (&text[..region.start], &text[region.end..]);
    if let Some(line) = without_newline(before).filter(|line| line.ends_with('\n')) {
        before = line;
    } else if before.is_empty() {
        after = after
            .strip_prefix("\r\n")
            .or_else(|| after.strip_prefix('\n'))
            .unwrap_or(after);
    }
    if !text[region.clone()].ends_with('\n') {
        before = without_newline(before).unwrap_or(before);
    }
    format!("{before}{after}")
}

fn without_newline(text: &str) -> Option<&str> {
    let text = text.strip_suffix('\n')?;
    Some(text.strip_suffix('\r').unwrap_or(text))
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// toml_edit 总是写出 `\n` 并以换行结尾；换回原文的样子。
fn like(new: &str, original: &str) -> String {
    let new = if original.ends_with('\n') {
        new
    } else {
        new.trim_end_matches('\n')
    };
    new.replace('\n', newline_of(original))
}

/// 除了这个条目，前后两份的内容必须一样。
fn unchanged_elsewhere(before: &str, after: &str, name: &str) -> Result<(), String> {
    let rest = |text: &str| {
        let mut root: toml::Table = toml::from_str(text).ok()?;
        let section = root.get_mut(SECTION).and_then(toml::Value::as_table_mut);
        let empty = section.is_some_and(|section| {
            section.remove(name);
            section.is_empty()
        });
        if empty {
            root.remove(SECTION);
        }
        Some(root)
    };
    match (rest(before), rest(after)) {
        (Some(before), Some(after)) if before == after => Ok(()),
        _ => Err("编辑影响了条目以外的内容".to_string()),
    }
}

// ── 按行定位 ──────────────────────────────────────────────────────────

/// 一个表头和它下面的键值。
struct Block {
    path: Vec<String>,
    start: usize,
    /// 最后一个键值之后。
    end: usize,
    /// 再加上紧跟着的注释；注释下面直接就是另一个表头时，算那个表头的。
    tail: usize,
}

fn blocks(text: &str) -> Result<Vec<Block>, String> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let end = line_end(text, start);
        let line = text[start..end].trim_start();
        match line.bytes().next() {
            None => {}
            Some(b'#') => {
                if let Some(block) = blocks.last_mut().filter(|block| block.tail == start) {
                    block.tail = end;
                }
            }
            Some(b'[') => {
                if let Some(block) = blocks.last_mut().filter(|block| block.tail == start) {
                    block.tail = block.end;
                }
                blocks.push(Block {
                    path: header_path(line)?,
                    start,
                    end,
                    tail: end,
                });
            }
            Some(_) => {
                if let Some(block) = blocks.last_mut() {
                    (block.end, block.tail) = (end, end);
                }
            }
        }
        start = end;
    }
    Ok(blocks)
}

/// 条目自己的几段，挨着的合成一段；不是用表头写的时候为空。
fn regions(text: &str, name: &str) -> Result<Vec<Range<usize>>, String> {
    let mut regions: Vec<Range<usize>> = Vec::new();
    let mut joined = false;
    for block in blocks(text)? {
        let ours = block.path[0] == SECTION && block.path.get(1).is_some_and(|key| key == name);
        match regions.last_mut().filter(|_| ours && joined) {
            Some(region) => region.end = block.end,
            None if ours => regions.push(block.start..block.end),
            None => {}
        }
        joined = ours;
    }
    Ok(regions)
}

fn header_path(line: &str) -> Result<Vec<String>, String> {
    let doc = parse(line)?;
    let mut path = Vec::new();
    let mut item = doc.as_item();
    while let Some((key, next)) = item.as_table_like().and_then(|table| table.iter().next()) {
        path.push(key.to_string());
        item = next;
    }
    Ok(path)
}

/// 从 `pos` 开始的一行到哪里结束，含换行；跨行的字符串和数组算一行。
fn line_end(text: &str, mut pos: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\n' if depth == 0 => return pos + 1,
            b'#' => {
                pos = text[pos..].find('\n').map_or(bytes.len(), |at| pos + at);
                continue;
            }
            quote @ (b'"' | b'\'') => {
                pos = string_end(bytes, pos, quote);
                continue;
            }
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        pos += 1;
    }
    bytes.len()
}

fn string_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let long = bytes[start..].starts_with(&[quote; 3]);
    let mut pos = start + if long { 3 } else { 1 };
    while pos < bytes.len() {
        if bytes[pos] == b'\\' && quote == b'"' {
            pos += 2;
        } else if bytes[pos] != quote || long && !bytes[pos..].starts_with(&[quote; 3]) {
            pos += 1;
        } else if long {
            // 三个引号前面还可以紧挨着一两个引号，都算进字符串。
            let more = bytes[pos + 3..].iter().take_while(|byte| **byte == quote);
            return pos + 3 + more.count();
        } else {
            return pos + 1;
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stdio(args: &[&str], env: &[(&str, &str)]) -> McpServerConfig {
        let mut config = remote("", &[]);
        config.transport = McpTransport::Stdio;
        config.command = Some("npx".to_string());
        config.args = args.iter().map(|arg| arg.to_string()).collect();
        config.env = std::mem::take(&mut remote("", env).headers);
        config.url = None;
        config
    }

    fn remote(url: &str, headers: &[(&str, &str)]) -> McpServerConfig {
        McpServerConfig {
            name: "s".to_string(),
            transport: McpTransport::Http,
            command: None,
            args: Vec::new(),
            env: Default::default(),
            url: Some(url.to_string()),
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            disabled: false,
            timeout_sec: None,
        }
    }

    fn files() -> McpServerConfig {
        stdio(&["-y", "files-mcp@1"], &[("LOG_LEVEL", "info")])
    }

    fn search() -> McpServerConfig {
        remote(
            "https://search.example.invalid/mcp",
            &[
                ("Authorization", "Bearer ${TOKEN}"),
                ("X-Key", "${KEY}"),
                ("X-Team", "docs"),
            ],
        )
    }

    const FILES: &str = "[mcp_servers.s]\ncommand = \"npx\"\nargs = [\"-y\", \"files-mcp@1\"]\n\n[mcp_servers.s.env]\nLOG_LEVEL = \"info\"\n";
    const SEARCH: &str = "[mcp_servers.s]\nurl = \"https://search.example.invalid/mcp\"\nbearer_token_env_var = \"TOKEN\"\n\n[mcp_servers.s.http_headers]\nX-Team = \"docs\"\n\n[mcp_servers.s.env_http_headers]\nX-Key = \"KEY\"\n";

    /// `（新）` 是新条目该在的位置；去掉它就是原文，删除之后也必须回到原文。
    #[test]
    fn a_new_entry_is_inserted_as_text_and_removing_it_restores_the_bytes() {
        let documents = [
            "（新）",
            "\n（新）",
            "# 只有注释\n（\n新）",
            "# 只有注释（\n\n新、）",
            "model = \"o3\"\n（\n新）",
            "model = \"o3\"（\n\n新、）",
            "model = \"o3\"\n\n（\n新）",
            "[mcp_servers]\n（\n新）",
            "[mcp_servers]\na = { command = \"m\" }\n（\n新）\n[z]\nk = 1\n",
            "mcp_servers.a.command = \"m\"\n（\n新）",
            "# 顶部注释\nmodel = \"o3\"\n\n[mcp_servers.a]\n# 用户服务内的注释\ncommand = \"m\"\n（\n新）\n[profiles.late]\nmodel = \"o4-mini\" # 行尾注释\n",
            "[mcp_servers.a]\ncommand = \"m\"\n# timeout = 30\n（\n新）\n[profiles.x]\nm = 1\n",
            "[mcp_servers.a]\ncommand = \"m\"\n（\n新）# 说明 x\n[profiles.x]\nm = 1\n",
            "[mcp_servers.a]\ncommand = \"m\"\n（\n新）\n# 文件尾\n",
            "[mcp_servers.a.env]\nA = \"1\" # c\n（\n新）[z]\nk = 1.50\nd = 1979-05-27T07:32:00Z\n",
            "[a]\nnote = \"\"\"\n[mcp_servers.fake]\n# 不是注释 \\\"\"\"\"\"\nlist = [\n  \"]\", # ]\n  '[x]',\n]\n（\n新）",
            "[[arr]]\nx = 1\n\n[[arr]]\nx = 2\n（\n新）",
        ];
        for document in documents {
            for (config, entry) in [(files(), FILES), (search(), SEARCH)] {
                let before = document
                    .replace("（\n\n新、）", "")
                    .replace("（\n新）", "")
                    .replace("（新）", "");
                let after = document
                    .replace("（\n\n新、）", &format!("\n\n{}", entry.trim_end()))
                    .replace("（\n新）", &format!("\n{entry}"))
                    .replace("（新）", entry);
                assert_round_trip(&before, &after, &config);
                if before.contains('\n') {
                    let crlf = |text: &str| text.replace('\n', "\r\n");
                    assert_round_trip(&crlf(&before), &crlf(&after), &config);
                }
            }
        }
    }

    fn assert_round_trip(before: &str, after: &str, config: &McpServerConfig) {
        assert_eq!(upsert(before, "s", config).unwrap(), after);
        assert_eq!(upsert(after, "s", config).unwrap(), after);
        assert_eq!(remove(after, "s").unwrap(), before);
    }

    /// 每一项：改之前、改成什么、改之后。
    #[test]
    fn an_update_only_touches_the_values_this_program_owns() {
        let v2 = stdio(
            &["-y", "files-mcp@2"],
            &[("LOG_LEVEL", "debug"), ("T", "${T}")],
        );
        let cases = [
            (
                "a = 1\n\n[mcp_servers.s] # 我的\n# 用 npx\ncommand = 'npx' # 本机的\nargs = [\n  \"-y\", # 自动确认\n  \"files-mcp@1\", # 固定版本\n]\nenabled = false # 用户停用\nstartup_timeout_sec = 90\n\n# 环境\n[mcp_servers.s.env]\n# 级别\nLOG_LEVEL = \"info\" # 行尾\n\n[mcp_servers.s.tools.search]\napproval_mode = \"approve\"\n\n# 说明 z\n[z]\nk = 1.50\n",
                v2.clone(),
                "a = 1\n\n[mcp_servers.s] # 我的\n# 用 npx\ncommand = 'npx' # 本机的\nargs = [\n  \"-y\", # 自动确认\n  \"files-mcp@2\", # 固定版本\n]\nenabled = false # 用户停用\nstartup_timeout_sec = 90\nenv_vars = [\"T\"]\n\n# 环境\n[mcp_servers.s.env]\n# 级别\nLOG_LEVEL = \"debug\" # 行尾\n\n[mcp_servers.s.tools.search]\napproval_mode = \"approve\"\n\n# 说明 z\n[z]\nk = 1.50\n",
            ),
            // 参数个数变了：多行的还是多行。
            (
                "[mcp_servers.s]\ncommand = \"npx\"\nargs = [\n    \"files-mcp@1\"\n]\n",
                stdio(&["-y", "files-mcp@2"], &[]),
                "[mcp_servers.s]\ncommand = \"npx\"\nargs = [\n    \"-y\",\n    \"files-mcp@2\",\n]\n",
            ),
            // 行内表还是行内表。
            (
                "[mcp_servers]\ns = { command = \"npx\", args = [\"files-mcp@1\"], enabled = false } # 我的\nother = { command = \"x\" }\n",
                stdio(&["files-mcp@2"], &[("LOG_LEVEL", "info")]),
                "[mcp_servers]\ns = { command = \"npx\", args = [\"files-mcp@2\"], enabled = false , env = { LOG_LEVEL = \"info\" } } # 我的\nother = { command = \"x\" }\n",
            ),
            // stdio 换成远程，再换回来：另一侧的键去掉，用户字段留下。
            (
                "[mcp_servers.s]\ncommand = \"npx\"\nargs = [\"-y\"]\ncwd = \"/x\"\ntool_timeout_sec = 5\n\n[mcp_servers.s.env]\nA = \"1\"\n\n[z]\nk = 1\n",
                remote("https://a.example/mcp", &[("X-Team", "docs")]),
                "[mcp_servers.s]\ntool_timeout_sec = 5\nurl = \"https://a.example/mcp\"\n\n[mcp_servers.s.http_headers]\nX-Team = \"docs\"\n\n[z]\nk = 1\n",
            ),
            (
                "[mcp_servers.s]\ntool_timeout_sec = 5\nurl = \"https://a.example/mcp\"\nbearer_token_env_var = \"T\"\n\n[mcp_servers.s.env_http_headers]\nX-Key = \"K\"\n",
                stdio(&[], &[]),
                "[mcp_servers.s]\ntool_timeout_sec = 5\ncommand = \"npx\"\n",
            ),
            // 最后一行没有换行。
            (
                "[mcp_servers.s]\ncommand = \"npx\"\nargs = [\"files-mcp@1\"]",
                stdio(&["files-mcp@2"], &[]),
                "[mcp_servers.s]\ncommand = \"npx\"\nargs = [\"files-mcp@2\"]",
            ),
            // 一个条目分在两处。
            (
                "[mcp_servers.s]\ncommand = \"npx\"\n\n[z]\nk = 1\n\n[mcp_servers.s.env]\nA = \"1\"\n",
                stdio(&[], &[("A", "2")]),
                "[mcp_servers.s]\ncommand = \"npx\"\n\n[z]\nk = 1\n\n[mcp_servers.s.env]\nA = \"2\"\n",
            ),
        ];
        for (before, config, after) in cases {
            for newline in ["\n", "\r\n"] {
                let (before, after) = (before.replace('\n', newline), after.replace('\n', newline));
                let updated = upsert(&before, "s", &config).unwrap();
                assert_eq!(updated, after);
                assert_eq!(upsert(&updated, "s", &config).unwrap(), after);
            }
        }
    }

    #[test]
    fn removing_an_entry_keeps_the_comments_around_it() {
        let cases = [
            (
                "# 顶\nmodel = \"o3\"\n\n# 说明 s\n[mcp_servers.s]\ncommand = \"m\"\n\n# 说明 b\n[mcp_servers.b]\ncommand = \"b\"\n",
                "# 顶\nmodel = \"o3\"\n\n# 说明 s\n\n# 说明 b\n[mcp_servers.b]\ncommand = \"b\"\n",
            ),
            (
                "# 说明 s\n[mcp_servers.s]\ncommand = \"m\"\n# 里面的\n\n[mcp_servers.s.env]\nA = \"1\"\n\n# 说明 x\n[profiles.x]\nm = 1\n",
                "# 说明 s\n\n# 说明 x\n[profiles.x]\nm = 1\n",
            ),
            (
                "[mcp_servers.b]\ncommand = \"b\"\n\n[mcp_servers.s]\ncommand = \"m\"\n\n# 文件尾\n",
                "[mcp_servers.b]\ncommand = \"b\"\n\n# 文件尾\n",
            ),
            (
                "[mcp_servers.s]\ncommand = \"m\"\n\n[z]\nk = 1\n\n[mcp_servers.s.env]\nA = \"1\"\n\n[y]\nk = 1\n",
                "[z]\nk = 1\n\n[y]\nk = 1\n",
            ),
            (
                "[mcp_servers]\ns = { command = \"m\" } # 我的\nb = { command = \"b\" } # 别的\n",
                "[mcp_servers]\nb = { command = \"b\" } # 别的\n",
            ),
            (
                "[mcp_servers.\"s\"]\ncommand = \"m\"\n\n[\"mcp_servers\".b]\ncommand = \"b\"\n",
                "[\"mcp_servers\".b]\ncommand = \"b\"\n",
            ),
        ];
        for (before, after) in cases {
            for newline in ["\n", "\r\n"] {
                let (before, after) = (before.replace('\n', newline), after.replace('\n', newline));
                assert_eq!(remove(&before, "s").unwrap(), after);
                assert_eq!(remove(&after, "s").unwrap(), after);
            }
        }
    }

    #[test]
    fn entries_are_read_with_references_and_unsupported_fields_named() {
        let text = "mcp_servers.dotted.command = \"d\"\n\n[mcp_servers.local]\ncommand = \"npx\"\nargs = [\"-y\", 1]\nenv_vars = [\"A\", { name = \"B\", source = \"local\" }, { name = \"C\", source = \"remote\" }]\ncwd = \"/x\"\nenabled = false\ndisabled = true\n\n[mcp_servers.local.env]\nA = \"写明的\"\nN = 1\n\n[mcp_servers.web]\nurl = \"https://a.example/mcp\"\nbearer_token_env_var = \"T\"\nhttp_headers = { X-Team = \"docs\", X-Key = \"写明的\" }\nenv_http_headers = { X-Key = \"K\", X-Other = \"O\" }\ntransport = \"sse\"\n";
        let entries = read_all(text).unwrap();
        let find = |name: &str| {
            entries
                .iter()
                .find(|entry| entry.config.name == name)
                .unwrap()
        };
        assert_eq!(entries.len(), 3);
        assert_eq!(find("dotted").config.command.as_deref(), Some("d"));

        let local = find("local");
        assert!(local.config.disabled);
        assert_eq!(local.config.args, ["-y"]);
        assert_eq!(
            local.config.env,
            [("A", "写明的"), ("B", "${B}")]
                .map(own)
                .into_iter()
                .collect()
        );
        assert_eq!(
            local.dropped,
            ["args", "env_vars", "cwd", "disabled", "env.N"]
        );

        let web = find("web");
        assert_eq!(web.config.transport, McpTransport::Http);
        assert!(!web.config.disabled);
        assert_eq!(
            web.config.headers,
            [
                ("Authorization", "Bearer ${T}"),
                ("X-Key", "写明的"),
                ("X-Other", "${O}"),
                ("X-Team", "docs"),
            ]
            .map(own)
            .into_iter()
            .collect()
        );
        assert_eq!(web.dropped, ["transport"]);

        let inline = "mcp_servers = { s = { command = \"m\" } }\n";
        assert_eq!(
            read(inline, "s")
                .unwrap()
                .unwrap()
                .config
                .command
                .as_deref(),
            Some("m")
        );
        assert_eq!(remove(inline, "s").unwrap(), "mcp_servers = {}\n");
        assert!(upsert(inline, "n", &files()).is_err());
    }

    fn own((name, value): (&str, &str)) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    #[test]
    fn references_codex_cannot_expand_are_refused_but_shown() {
        for (config, field) in [
            (stdio(&["${A}"], &[]), "args[0]"),
            (stdio(&[], &[("B", "${A}")]), "env.B"),
            (stdio(&[], &[("A", "${A:-x}")]), "env.A"),
            (remote("https://${HOST}/mcp", &[]), "url"),
            (remote("https://a.example", &[("X", "v ${A}")]), "headers.X"),
        ] {
            let error = upsert("", "s", &config).unwrap_err();
            assert_eq!(
                error,
                format!("{field} 里的环境变量引用不能写成这个工具的写法")
            );
            assert!(render("s", &config).contains("${"));
        }
    }

    #[test]
    fn a_broken_file_is_reported_by_line_without_its_content() {
        let text = "model = \"o3\"\ntoken = sk-不能露出来\n";
        for error in [
            read_all(text).map(drop).unwrap_err(),
            upsert(text, "s", &files()).unwrap_err(),
            remove(text, "s").unwrap_err(),
        ] {
            assert_eq!(error, "TOML parse error at line 2, column 9");
        }
        let error = upsert("mcp_servers = 1\n", "s", &files()).unwrap_err();
        assert_eq!(error, "mcp_servers 必须是 TOML 表，不能是行内表或其他值");
        let error = read("[mcp_servers]\ns = 1\n", "s").map(drop).unwrap_err();
        assert_eq!(error, "MCP 条目 s 不是 TOML 表");
    }
}
