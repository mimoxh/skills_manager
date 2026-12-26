//! 保留注释与格式的 JSON / JSONC 改写。全是纯文本函数：只动目标成员所在的几个字节，其余原样。

use serde_json::Value;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    String(String),
    Bool(bool),
    Array(Vec<Node>),
    Object(Vec<(String, Node)>),
}

/// 解析 JSON，或带注释、尾逗号的 JSON；空白文本当成空对象。
pub fn parse(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&plain(text)))
        .map_err(|error| error.to_string())
}

/// 标准 JSON（没有注释和多余逗号）。空白文本和开头的 BOM 也算。
pub fn is_plain(text: &str) -> bool {
    let text = text.trim_start_matches('\u{feff}');
    text.trim().is_empty() || serde_json::from_str::<Value>(text).is_ok()
}

/// 按路径设置成员。内容相同时一个字节都不动；已有的对象逐个成员改；没有就加在所在对象最后，
/// 缺的上级对象一并补上。
pub fn set(text: &str, path: &[&str], node: &Node) -> Result<String, String> {
    let nested = |keys: &[&str]| {
        keys.iter().rev().fold(node.clone(), |node, key| {
            Node::Object(vec![(key.to_string(), node)])
        })
    };
    if text.trim().is_empty() {
        return Ok(to_text(&nested(path)) + "\n");
    }
    let (parent, missing) = descend(text, path)?;
    let style = Style::of(text);
    let key = missing[0];
    let out = match parent.find(key) {
        Some(member) if missing.len() == 1 => replace(text, member.value.clone(), node, &style),
        Some(_) => return Err(format!("配置里的 {key} 不是 JSON 对象")),
        None => insert(text, &parent, key, &nested(&missing[1..]), &style),
    };
    parse(&out)?;
    Ok(out)
}

/// 按路径删除成员：只删它自己和同一行的行尾注释，别处的注释不动。没有时原样返回。
pub fn remove(text: &str, path: &[&str]) -> Result<String, String> {
    if text.trim().is_empty() {
        return Ok(text.to_string());
    }
    let (parent, missing) = descend(text, path)?;
    let at = parent
        .members
        .iter()
        .position(|member| member.name == missing[0]);
    let (Some(index), 1) = (at, missing.len()) else {
        return Ok(text.to_string());
    };
    let out = cut(text, &parent, index);
    parse(&out)?;
    Ok(out)
}

/// 单独写出一个值：两个空格缩进，`\n` 换行。
pub fn to_text(node: &Node) -> String {
    render(node, &Style::default(), Some(""))
}

// ── 定位 ──────────────────────────────────────────────────────────────

struct Member {
    name: String,
    start: usize,
    value: Range<usize>,
    /// 值后面的逗号，包括尾逗号。
    comma: Option<usize>,
}

impl Member {
    /// 值和它的逗号结束的位置。
    fn end(&self) -> usize {
        self.comma.map_or(self.value.end, |comma| comma + 1)
    }
}

struct Object {
    open: usize,
    close: usize,
    members: Vec<Member>,
}

impl Object {
    fn find(&self, key: &str) -> Option<&Member> {
        self.members.iter().find(|member| member.name == key)
    }
}

fn is(text: &str, pos: usize, byte: u8) -> bool {
    text.as_bytes().get(pos) == Some(&byte)
}

/// 跳过空白和注释。
fn skip(text: &str, mut pos: usize) -> usize {
    loop {
        let rest = text[pos..].trim_start();
        pos = text.len() - rest.len();
        let comment = if rest.starts_with("//") {
            rest.find('\n')
        } else if let Some(body) = rest.strip_prefix("/*") {
            body.find("*/").map(|end| end + 4)
        } else {
            return pos;
        };
        pos += comment.unwrap_or(rest.len());
    }
}

fn string_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut pos = start + 1;
    while pos < bytes.len() && bytes[pos] != b'"' {
        pos += if bytes[pos] == b'\\' { 2 } else { 1 };
    }
    (pos + 1).min(bytes.len())
}

/// 以下几个函数只用在已经确认合法的文本上。
fn value_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0;
    let mut pos = start;
    while pos < bytes.len() {
        match bytes[pos] {
            b'"' => pos = string_end(text, pos),
            b'/' if depth > 0 => pos = skip(text, pos),
            b'{' | b'[' => {
                depth += 1;
                pos += 1;
            }
            b'}' | b']' if depth > 0 => {
                depth -= 1;
                pos += 1;
            }
            b'}' | b']' | b',' | b'/' if depth == 0 => return pos,
            byte if depth == 0 && byte.is_ascii_whitespace() => return pos,
            _ => {
                pos += 1;
                continue;
            }
        }
        if depth == 0 {
            return pos;
        }
    }
    pos
}

fn object(text: &str, open: usize) -> Object {
    let mut members = Vec::new();
    let mut pos = skip(text, open + 1);
    while is(text, pos, b'"') {
        let key = pos..string_end(text, pos);
        let colon = skip(text, key.end);
        let start = skip(text, colon + 1);
        let value = start..value_end(text, start);
        let next = skip(text, value.end);
        let comma = is(text, next, b',').then_some(next);
        members.push(Member {
            name: serde_json::from_str(&text[key.clone()]).unwrap_or_default(),
            start: key.start,
            value,
            comma,
        });
        pos = comma.map_or(next, |comma| skip(text, comma + 1));
    }
    Object {
        open,
        close: pos,
        members,
    }
}

fn elements(text: &str, open: usize) -> Vec<Range<usize>> {
    let mut elements = Vec::new();
    let mut pos = skip(text, open + 1);
    while !is(text, pos, b']') {
        let end = value_end(text, pos);
        elements.push(pos..end);
        pos = skip(text, end);
        if is(text, pos, b',') {
            pos = skip(text, pos + 1);
        }
    }
    elements
}

/// 沿路径往里走，返回走到的最里层对象，和还没走完的键（至少剩最后一个）。
fn descend<'p, 'k>(text: &str, mut path: &'p [&'k str]) -> Result<(Object, &'p [&'k str]), String> {
    if !parse(text)?.is_object() {
        return Err("配置的最外层不是 JSON 对象".to_string());
    }
    let mut current = object(text, skip(text, 0));
    loop {
        let mut names: Vec<&str> = current.members.iter().map(|m| m.name.as_str()).collect();
        names.sort_unstable();
        if let Some(pair) = names.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(format!("配置里有重复的键：{}", pair[0]));
        }
        match current.find(path[0]).map(|member| member.value.start) {
            Some(open) if path.len() > 1 && is(text, open, b'{') => {
                current = object(text, open);
                path = &path[1..];
            }
            _ => return Ok((current, path)),
        }
    }
}

// ── 排版 ──────────────────────────────────────────────────────────────

struct Style {
    newline: &'static str,
    unit: String,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            newline: "\n",
            unit: "  ".to_string(),
        }
    }
}

impl Style {
    fn of(text: &str) -> Self {
        let root = object(text, skip(text, 0));
        let base = indent_of(text, root.open);
        let first = root.members.iter().find(|m| starts_line(text, m.start));
        let unit = first.and_then(|member| indent_of(text, member.start).strip_prefix(base));
        let default = Self::default();
        Self {
            newline: if text.contains("\r\n") { "\r\n" } else { "\n" },
            unit: unit
                .filter(|unit| !unit.is_empty())
                .map_or(default.unit, str::to_string),
        }
    }
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |at| at + 1)
}

fn indent_of(text: &str, pos: usize) -> &str {
    let line = &text[line_start(text, pos)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// 这个位置前面，同一行里只有缩进。
fn starts_line(text: &str, pos: usize) -> bool {
    pos == line_start(text, pos) + indent_of(text, pos).len() && text[..pos].contains('\n')
}

/// `pos` 之后直到行尾只有空白或一个注释时，返回注释结束的位置（没有注释就是 `pos`）。
fn line_tail(text: &str, pos: usize) -> Option<usize> {
    let line = text[pos..].split(['\r', '\n']).next().unwrap_or_default();
    let rest = line.trim();
    let whole = match rest.strip_prefix("/*") {
        Some(body) => body.len() > 1 && body.find("*/") == Some(body.len() - 2),
        None => rest.is_empty() || rest.starts_with("//"),
    };
    let comment = if rest.starts_with("//") {
        line.len()
    } else {
        line.trim_end().len()
    };
    whole.then_some(if rest.is_empty() { pos } else { pos + comment })
}

fn quote(text: &str) -> String {
    Value::from(text).to_string()
}

/// `indent` 为空时写成一行，否则是这个值所在行的缩进。
fn render(node: &Node, style: &Style, indent: Option<&str>) -> String {
    let (brackets, items): (_, Vec<(String, &Node)>) = match node {
        Node::String(text) => return quote(text),
        Node::Bool(value) => return value.to_string(),
        Node::Array(items) => (
            ("[", "]"),
            items.iter().map(|item| (String::new(), item)).collect(),
        ),
        Node::Object(items) => (
            ("{", "}"),
            items
                .iter()
                .map(|(key, item)| (quote(key) + ": ", item))
                .collect(),
        ),
    };
    let inner = indent.map(|indent| indent.to_string() + &style.unit);
    let items: Vec<String> = items
        .iter()
        .map(|(key, item)| format!("{key}{}", render(item, style, inner.as_deref())))
        .collect();
    let (open, close) = brackets;
    match (indent, inner) {
        (Some(indent), Some(inner)) if !items.is_empty() => {
            let line = format!("{}{inner}", style.newline);
            let items = items.join(&format!(",{line}"));
            format!("{open}{line}{items}{}{indent}{close}", style.newline)
        }
        _ => format!("{open}{}{close}", items.join(", ")),
    }
}

// ── 改写 ──────────────────────────────────────────────────────────────

fn splice(text: &str, range: Range<usize>, new: &str) -> String {
    [&text[..range.start], new, &text[range.end..]].concat()
}

fn insert(text: &str, parent: &Object, key: &str, node: &Node, style: &Style) -> String {
    let inside = parent.open + 1..parent.close;
    let newline = style.newline;
    let outer = indent_of(text, parent.open);
    let first = parent.members.iter().find(|m| starts_line(text, m.start));
    let indent = match first {
        Some(member) => indent_of(text, member.start).to_string(),
        None => outer.to_string() + &style.unit,
    };
    let member = |indent| format!("{}: {}", quote(key), render(node, style, indent));
    let Some(last) = parent.members.last() else {
        let member = member(Some(&indent));
        return if text[inside.clone()].trim().is_empty() {
            splice(
                text,
                inside,
                &format!("{newline}{indent}{member}{newline}{outer}"),
            )
        } else if starts_line(text, parent.close) {
            let at = line_start(text, parent.close);
            splice(text, at..at, &format!("{indent}{member}{newline}"))
        } else {
            splice(text, parent.close..parent.close, &format!("{member} "))
        };
    };
    if !text[inside].contains('\n') {
        let member = member(None);
        return match last.comma {
            Some(comma) => splice(text, comma + 1..comma + 1, &format!(" {member},")),
            None => splice(text, last.value.end..last.value.end, &format!(", {member}")),
        };
    }
    let line = format!("{newline}{indent}{}", member(Some(&indent)));
    let end = last.end();
    let tail = line_tail(text, end).unwrap_or(end);
    match last.comma {
        Some(_) => splice(text, tail..tail, &(line + ",")),
        None => {
            let text = splice(text, tail..tail, &line);
            splice(&text, end..end, ",")
        }
    }
}

fn cut(text: &str, parent: &Object, index: usize) -> String {
    let member = &parent.members[index];
    let end = member.end();
    let before = index.checked_sub(1).map(|index| &parent.members[index]);
    let own_line = starts_line(text, member.start).then(|| line_tail(text, end));
    let out = if let Some(tail) = own_line.flatten() {
        let next = text[tail..]
            .find('\n')
            .map_or(text.len(), |at| tail + at + 1);
        let out = splice(text, line_start(text, member.start)..next, "");
        match before.and_then(|before| before.comma) {
            Some(comma) if member.comma.is_none() => splice(&out, comma..comma + 1, ""),
            _ => out,
        }
    } else if let (None, Some(before)) = (member.comma, before) {
        splice(text, before.value.end..end, "")
    } else {
        let spaces = text[end..].len() - text[end..].trim_start_matches([' ', '\t']).len();
        splice(text, member.start..end + spaces, "")
    };
    let rest = object(&out, parent.open);
    let inside = rest.open + 1..rest.close;
    if rest.members.is_empty() && out[inside.clone()].trim().is_empty() {
        return splice(&out, inside, "");
    }
    out
}

fn replace(text: &str, range: Range<usize>, node: &Node, style: &Style) -> String {
    let old = &text[range.clone()];
    if parse(old).ok() == serde_json::from_str(&to_text(node)).ok() {
        return text.to_string();
    }
    match node {
        Node::Object(items) if old.starts_with('{') => {
            let mut out = text.to_string();
            for (key, item) in items {
                let current = object(&out, range.start);
                out = match current.find(key) {
                    Some(member) => replace(&out, member.value.clone(), item, style),
                    None => insert(&out, &current, key, item, style),
                };
            }
            let extra = |member: &Member| !items.iter().any(|(key, _)| *key == member.name);
            loop {
                let current = object(&out, range.start);
                match current.members.iter().position(extra) {
                    Some(index) => out = cut(&out, &current, index),
                    None => return out,
                }
            }
        }
        Node::Array(items) if old.starts_with('[') => {
            let elements = elements(text, range.start);
            if elements.len() == items.len() {
                let pairs = elements.into_iter().zip(items).rev();
                return pairs.fold(text.to_string(), |text, (range, item)| {
                    replace(&text, range, item, style)
                });
            }
            let indent = old.contains('\n').then(|| indent_of(text, range.start));
            splice(text, range, &render(node, style, indent))
        }
        _ => {
            let indent = old.contains('\n').then(|| indent_of(text, range.start));
            splice(text, range, &render(node, style, indent))
        }
    }
}

/// 把注释和尾逗号换成空格，行列位置不变；没写完的块注释留着，让解析报错。
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(char) = text[pos..].chars().next() {
        let rest = &text[pos + char.len_utf8()..];
        let closing = |pos| is(text, pos, b'}') || is(text, pos, b']');
        let (end, blank) = match char {
            '"' => (string_end(text, pos), false),
            '/' if rest.starts_with('/') => (skip(text, pos), true),
            '/' if rest.starts_with('*') && rest[1..].contains("*/") => (skip(text, pos), true),
            _ => {
                let end = pos + char.len_utf8();
                (end, char == ',' && closing(skip(text, end)))
            }
        };
        let part = text[pos..end].chars();
        out.extend(part.map(|c| if blank && c != '\n' { ' ' } else { c }));
        pos = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(entries: &[(&str, Node)]) -> Node {
        Node::Object(
            entries
                .iter()
                .map(|(key, node)| (key.to_string(), node.clone()))
                .collect(),
        )
    }

    fn s(value: &str) -> Node {
        Node::String(value.to_string())
    }

    /// 参考输出：末成员同行注释。
    #[test]
    fn set_reference_same_line_comment() {
        let before = "{\n  \"mcp\": {\n    \"a\": { \"type\": \"local\" } // 说明 a\n  }\n}";
        let after = set(before, &["mcp", "n"], &obj(&[("type", s("local"))])).unwrap();
        assert_eq!(
            after,
            "{\n  \"mcp\": {\n    \"a\": { \"type\": \"local\" }, // 说明 a\n    \"n\": {\n      \"type\": \"local\"\n    }\n  }\n}"
        );
    }

    /// 参考输出：删除中间成员保留上下注释。
    #[test]
    fn remove_reference_keeps_comments() {
        let before = "{\n  \"mcp\": {\n    \"a\": { \"type\": \"local\" }, // 说明 a\n    // 说明 s\n    \"s\": { \"type\": \"local\" }, // 行尾\n    // 说明 c\n    \"c\": { \"type\": \"local\" }\n  }\n}";
        let after = remove(before, &["mcp", "s"]).unwrap();
        assert_eq!(
            after,
            "{\n  \"mcp\": {\n    \"a\": { \"type\": \"local\" }, // 说明 a\n    // 说明 s\n    // 说明 c\n    \"c\": { \"type\": \"local\" }\n  }\n}"
        );
    }

    #[test]
    fn set_then_remove_roundtrip() {
        let cases = [
            // 尾逗号无注释
            "{\n  \"mcp\": {\n    \"a\": 1,\n  }\n}",
            // 尾逗号有同行注释
            "{\n  \"mcp\": {\n    \"a\": 1, // 逗号后\n  }\n}",
            // 紧凑文件
            "{\"mcp\": {\"a\": 1}}",
            // 无结尾换行
            "{\n  \"mcp\": {\n    \"a\": 1\n  }\n}",
        ];
        for before in cases {
            let node = obj(&[("type", s("local"))]);
            let edited = set(before, &["mcp", "n"], &node).unwrap();
            parse(&edited).unwrap();
            let back = remove(&edited, &["mcp", "n"]).unwrap();
            assert_eq!(back, before, "roundtrip failed for:\n{before}");
        }
    }

    #[test]
    fn set_compact_and_commented_out_member() {
        // 被注释掉的 server 在末成员后面
        let before = "{\n  \"mcp\": {\n    \"a\": 1\n    // \"old\": {}\n  }\n}";
        let edited = set(before, &["mcp", "n"], &s("x")).unwrap();
        parse(&edited).unwrap();
        assert!(edited.contains("// \"old\": {}"));
        let back = remove(&edited, &["mcp", "n"]).unwrap();
        assert_eq!(back, before);
    }

    #[test]
    fn crlf_and_tabs() {
        let before = "{\r\n\t\"mcp\": {\r\n\t\t\"a\": 1\r\n\t}\r\n}";
        let edited = set(before, &["mcp", "n"], &s("x")).unwrap();
        parse(&edited).unwrap();
        assert!(edited.contains("\r\n"));
        let back = remove(&edited, &["mcp", "n"]).unwrap();
        assert_eq!(back, before);
    }

    #[test]
    fn nested_missing_levels() {
        for missing in 0..=2 {
            let before = match missing {
                0 => "{\n  \"mcp\": {\n    \"a\": 1\n  }\n}",
                1 => "{\n  \"mcp\": {}\n}",
                _ => "{}",
            };
            let edited = set(before, &["mcp", "servers", "n"], &s("x")).unwrap();
            let parsed = parse(&edited).unwrap();
            assert_eq!(parsed["mcp"]["servers"]["n"], "x");
            let back = remove(&edited, &["mcp", "servers", "n"]).unwrap();
            let parsed_back = parse(&back).unwrap();
            // 删除后创建出来的上级留成 {}
            assert_eq!(parsed_back["mcp"]["servers"], serde_json::json!({}));
        }
    }

    #[test]
    fn remove_only_member_keeps_comments() {
        let before = "{\n  \"mcp\": {\n    // 说明\n    \"s\": 1\n  }\n}";
        let after = remove(before, &["mcp", "s"]).unwrap();
        assert!(after.contains("// 说明"));
        parse(&after).unwrap();
    }

    #[test]
    fn remove_first_keeps_comment_above_second() {
        let before =
            "{\n  \"mcp\": {\n    \"a\": 1, // 说明 a\n    // 说明 b\n    \"b\": 2\n  }\n}";
        let after = remove(before, &["mcp", "a"]).unwrap();
        assert!(!after.contains("说明 a"));
        assert!(after.contains("// 说明 b"));
        parse(&after).unwrap();
    }

    #[test]
    fn replace_keeps_same_line_comment() {
        let before = "{\n  \"mcp\": {\n    \"a\": 1 // 说明\n  }\n}";
        let after = set(before, &["mcp", "a"], &s("x")).unwrap();
        assert!(after.contains("// 说明"), "{after}");
        assert!(after.contains("\"a\": \"x\""), "{after}");
    }

    #[test]
    fn equal_value_no_change() {
        let before = "{\n  \"mcp\": {\n    \"a\":   \"x\"\n  }\n}";
        let after = set(before, &["mcp", "a"], &s("x")).unwrap();
        assert_eq!(after, before);
    }

    #[test]
    fn object_merge_removes_extras() {
        let before = "{\n  \"mcp\": {\n    \"a\": {\n      \"keep\": \"1\",\n      \"drop\": \"2\"\n    }\n  }\n}";
        let after = set(
            before,
            &["mcp", "a"],
            &obj(&[("keep", s("1")), ("add", s("3"))]),
        )
        .unwrap();
        let parsed = parse(&after).unwrap();
        assert_eq!(parsed["mcp"]["a"]["keep"], "1");
        assert_eq!(parsed["mcp"]["a"]["add"], "3");
        assert!(parsed["mcp"]["a"].get("drop").is_none());
    }

    #[test]
    fn duplicate_key_error() {
        let before = "{\"mcp\": {\"a\": 1, \"a\": 2}}";
        let error = set(before, &["mcp", "b"], &s("x")).unwrap_err();
        assert!(error.contains("重复的键"), "{error}");
        assert!(error.contains('a'), "{error}");
    }

    #[test]
    fn strings_with_tricky_content() {
        let before = "{\n  \"mcp\": {}\n}";
        let node = obj(&[
            ("u", s("http://x//y")),
            ("c", s("/* not comment */")),
            ("b", s("}")),
            ("q", s("\\\"")),
            ("z", s("中文")),
        ]);
        let after = set(before, &["mcp", "n"], &node).unwrap();
        let parsed = parse(&after).unwrap();
        assert_eq!(parsed["mcp"]["n"]["u"], "http://x//y");
        assert_eq!(parsed["mcp"]["n"]["c"], "/* not comment */");
        assert_eq!(parsed["mcp"]["n"]["b"], "}");
        assert_eq!(parsed["mcp"]["n"]["q"], "\\\"");
        assert_eq!(parsed["mcp"]["n"]["z"], "中文");
    }

    #[test]
    fn block_comments() {
        let before = "{\n  /* 块注释 */\n  \"mcp\": {\n    \"a\": 1 /* 尾 */\n  }\n}";
        let edited = set(before, &["mcp", "n"], &s("x")).unwrap();
        parse(&edited).unwrap();
        assert!(edited.contains("/* 块注释 */"));
        let back = remove(&edited, &["mcp", "n"]).unwrap();
        assert_eq!(back, before);
    }

    #[test]
    fn comma_first_stays_valid() {
        let before = "{\n  \"mcp\": {\n    \"a\": 1\n    , \"b\": 2\n  }\n}";
        let after = remove(before, &["mcp", "a"]).unwrap();
        parse(&after).unwrap();
    }

    #[test]
    fn blank_text_behaviour() {
        let out = set("", &["mcp", "n"], &s("x")).unwrap();
        assert_eq!(out, "{\n  \"mcp\": {\n    \"n\": \"x\"\n  }\n}\n");
        assert_eq!(remove("", &["mcp", "n"]).unwrap(), "");
        assert_eq!(parse("   \n ").unwrap(), serde_json::json!({}));
        assert!(is_plain(""));
        assert!(is_plain("{\"a\":1}"));
        assert!(!is_plain("{\"a\":1,}"));
        assert!(!is_plain("{// c\n}"));
    }

    #[test]
    fn replace_multiline_stays_multiline() {
        let before = "{\n  \"mcp\": {\n    \"a\": {\n      \"x\": \"1\"\n    }\n  }\n}";
        let after = set(before, &["mcp", "a"], &obj(&[("y", s("2"))])).unwrap();
        // 对象合并：x 不在节点里被移除，y 加入
        let parsed = parse(&after).unwrap();
        assert_eq!(parsed["mcp"]["a"], serde_json::json!({"y": "2"}));
        assert!(after.contains('\n'));
    }

    #[test]
    fn single_line_object_stays_single_line() {
        let before = "{ \"mcp\": { \"a\": { \"x\": \"1\" } } }";
        let after = set(before, &["mcp", "a"], &s("plain")).unwrap();
        assert!(after.contains("{ \"a\": \"plain\" }"), "{after}");
        assert!(!after.contains('\n'));
    }
    /// 版式矩阵：换行 × 缩进 × 尾逗号 × 行尾注释 × 注释掉的邻居 × 多行邻居 × 文件尾 × 同级成员。
    /// 检查：换行不混、原来的每一行都还在、幂等、删除恢复原字节。
    #[test]
    fn every_layout_round_trips() {
        fn node() -> Node {
            Node::Object(vec![
                ("command".into(), Node::String("npx".into())),
                ("args".into(), Node::Array(vec![Node::String("-y".into())])),
            ])
        }
        let mut bad = Vec::new();
        let mut count = 0;
        for nl in ["\n", "\r\n"] {
            for unit in ["  ", "    ", "\t"] {
                for trailing in [false, true] {
                    for same in ["", " // 行尾 a", " /* 块 */"] {
                        for after in ["", "// \"off\": { \"x\": 1 },", "/* 停用的 */"] {
                            for neighbour_multi in [false, true] {
                                for tail in ["", "NL", "NLNL"] {
                                    for sibling in [false, true] {
                                        count += 1;
                                        let mut lines: Vec<String> = vec!["{".into()];
                                        lines.push(format!("{unit}// 顶部"));
                                        lines.push(format!("{unit}\"mcpServers\": {{"));
                                        if neighbour_multi {
                                            lines.push(format!("{unit}{unit}\"a\": {{"));
                                            lines.push(format!(
                                                "{unit}{unit}{unit}\"command\": \"x\" // c"
                                            ));
                                            lines.push(format!(
                                                "{unit}{unit}}}{}{same}",
                                                if trailing { "," } else { "" }
                                            ));
                                        } else {
                                            lines.push(format!(
                                                "{unit}{unit}\"a\": {{ \"command\": \"x\" }}{}{same}",
                                                if trailing { "," } else { "" }
                                            ));
                                        }
                                        if !after.is_empty() {
                                            lines.push(format!("{unit}{unit}{after}"));
                                        }
                                        lines.push(format!(
                                            "{unit}}}{}",
                                            if sibling { "," } else { "" }
                                        ));
                                        if sibling {
                                            lines.push(format!("{unit}\"z\": 1.50"));
                                        }
                                        lines.push("}".into());
                                        let text = lines.join(nl) + &tail.replace("NL", nl);
                                        let label = format!(
                                            "nl={nl:?} unit={unit:?} trailing={trailing} same={same:?} after={after:?} multi={neighbour_multi} tail={tail} sibling={sibling}"
                                        );
                                        let out = match set(&text, &["mcpServers", "new"], &node())
                                        {
                                            Ok(out) => out,
                                            Err(error) => {
                                                bad.push(format!("set ERR {label}: {error}"));
                                                continue;
                                            }
                                        };
                                        if out.contains("\r\r")
                                            || (nl == "\r\n"
                                                && out.replace("\r\n", "").contains('\n'))
                                        {
                                            bad.push(format!("换行坏了 {label}\n{out:?}"));
                                        }
                                        // 原来的每一行都还在（只允许多一个逗号）
                                        let got: Vec<&str> = out.lines().collect();
                                        let mut at = 0;
                                        for line in text.lines() {
                                            let with = {
                                                let mut options = vec![line.to_string()];
                                                for (index, _) in line.match_indices('}') {
                                                    let mut candidate = line.to_string();
                                                    candidate.insert(index + 1, ',');
                                                    options.push(candidate);
                                                }
                                                options
                                            };
                                            match got[at..]
                                                .iter()
                                                .position(|g| with.iter().any(|w| w == g))
                                            {
                                                Some(p) => at += p + 1,
                                                None => {
                                                    bad.push(format!(
                                                        "丢行 {line:?} {label}\n{out}"
                                                    ));
                                                    break;
                                                }
                                            }
                                        }
                                        match set(&out, &["mcpServers", "new"], &node()) {
                                            Ok(again) if again == out => {}
                                            other => bad.push(format!("不幂等 {label}: {other:?}")),
                                        }
                                        match remove(&out, &["mcpServers", "new"]) {
                                            Ok(back) if back == text => {}
                                            other => bad.push(format!(
                                                "删不回去 {label}\n原 {text:?}\n增 {out:?}\n删 {other:?}"
                                            )),
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{count} 种版式坏 {}:\n{}",
            bad.len(),
            bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
        );
    }

    /// 每一项：原文、加上 `mcp.n` 之后；删掉必须回到原文。
    #[test]
    fn unusual_layouts_round_trip() {
        let cases = [
            (
                "{\n  \"mcp\": {\n    // 只有注释\n  }\n}\n",
                "{\n  \"mcp\": {\n    // 只有注释\n    \"n\": true\n  }\n}\n",
            ),
            (
                "{ \"mcp\": { /* 只有注释 */ } }",
                "{ \"mcp\": { /* 只有注释 */ \"n\": true } }",
            ),
            (
                "{\n  \"mcp\": {\n    \"a\": 1 /*x\n    y */\n  }\n}\n",
                "{\n  \"mcp\": {\n    \"a\": 1,\n    \"n\": true /*x\n    y */\n  }\n}\n",
            ),
        ];
        for (before, after) in cases {
            for newline in ["\n", "\r\n"] {
                let (before, after) = (before.replace('\n', newline), after.replace('\n', newline));
                assert_eq!(
                    set(&before, &["mcp", "n"], &Node::Bool(true)).unwrap(),
                    after
                );
                assert_eq!(remove(&after, &["mcp", "n"]).unwrap(), before);
            }
        }
    }

    #[test]
    fn a_member_can_share_its_line_with_the_closing_brace() {
        let before = "{\n  \"mcp\": {\n    \"a\": 1, }\n}\n";
        let after = set(before, &["mcp", "n"], &Node::Bool(true)).unwrap();
        assert_eq!(
            after,
            "{\n  \"mcp\": {\n    \"a\": 1,\n    \"n\": true, }\n}\n"
        );
        assert_eq!(
            remove(&after, &["mcp", "n"]).unwrap(),
            "{\n  \"mcp\": {\n    \"a\": 1,\n    }\n}\n"
        );
    }

    #[test]
    fn broken_documents_are_errors_with_the_right_position() {
        for (text, place) in [
            ("{\"a\": 1 / }", "line 1 column 9"),
            ("{\"a\": 1} /* 没写完", "line 1 column 10"),
            (
                "{\n  // 注释\n  \"a\": \"sk-不能露出来\" \"b\": 1\n}",
                "line 3 column",
            ),
            ("[1]", "最外层不是 JSON 对象"),
        ] {
            let error = set(text, &["n"], &Node::Bool(true)).unwrap_err();
            assert!(error.contains(place), "{text}: {error}");
            assert!(!error.contains("sk-"), "{error}");
        }
    }
}
