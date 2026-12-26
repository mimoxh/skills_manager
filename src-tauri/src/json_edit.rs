//! 保留注释与格式的 JSON/JSONC 区间编辑。所有函数都是纯文本函数。

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    String(String),
    Bool(bool),
    Array(Vec<Node>),
    Object(Vec<(String, Node)>),
}

#[derive(Debug, Clone)]
struct MemberSpan {
    name: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
    /// 值后面的逗号位置（含尾逗号），没有为 None。
    comma: Option<usize>,
}

#[derive(Debug, Clone)]
struct ObjectSpan {
    open: usize,
    close: usize,
    members: Vec<MemberSpan>,
}

fn skip_trivia(text: &str, mut pos: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    loop {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'/' {
            pos += 2;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
            pos += 2;
            while pos + 1 < bytes.len() && !(bytes[pos] == b'*' && bytes[pos + 1] == b'/') {
                pos += 1;
            }
            if pos + 1 >= bytes.len() {
                return Err("JSONC 块注释没有结束".to_string());
            }
            pos += 2;
            continue;
        }
        return Ok(pos);
    }
}

fn scan_string(text: &str, start: usize) -> Result<usize, String> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return Err("预期 JSON 字符串".to_string());
    }
    let mut pos = start + 1;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => pos += 2,
            b'"' => return Ok(pos + 1),
            _ => pos += 1,
        }
    }
    Err("JSON 字符串没有结束".to_string())
}

fn scan_value_end(text: &str, start: usize) -> Result<usize, String> {
    let start = skip_trivia(text, start)?;
    let bytes = text.as_bytes();
    if start >= bytes.len() {
        return Err("预期 JSON 值".to_string());
    }
    match bytes[start] {
        b'"' => scan_string(text, start),
        b'{' | b'[' => {
            let mut pos = start;
            let mut depth = 0usize;
            while pos < bytes.len() {
                match bytes[pos] {
                    b'"' => {
                        pos = scan_string(text, pos)?;
                        continue;
                    }
                    b'/' if pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'/' | b'*') => {
                        pos = skip_trivia(text, pos)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth
                            .checked_sub(1)
                            .ok_or_else(|| "JSON 括号不匹配".to_string())?;
                        if depth == 0 {
                            return Ok(pos + 1);
                        }
                    }
                    _ => {}
                }
                pos += 1;
            }
            Err("JSON 对象或数组没有结束".to_string())
        }
        _ => {
            let mut end = start;
            while end < bytes.len() {
                if bytes[end].is_ascii_whitespace() || matches!(bytes[end], b',' | b'}' | b']') {
                    break;
                }
                if bytes[end] == b'/'
                    && end + 1 < bytes.len()
                    && matches!(bytes[end + 1], b'/' | b'*')
                {
                    break;
                }
                end += 1;
            }
            if end == start {
                return Err("预期 JSON 值".to_string());
            }
            Ok(end)
        }
    }
}

fn scan_object(text: &str, open: usize) -> Result<ObjectSpan, String> {
    let bytes = text.as_bytes();
    if bytes.get(open) != Some(&b'{') {
        return Err("预期 JSON 对象".to_string());
    }
    let mut members = Vec::new();
    let mut pos = skip_trivia(text, open + 1)?;
    if bytes.get(pos) == Some(&b'}') {
        return Ok(ObjectSpan {
            open,
            close: pos,
            members,
        });
    }
    loop {
        let key_start = pos;
        let key_end = scan_string(text, pos)?;
        // 键按 JSON 字符串解码：{"a\u0062": …} 就是 "ab"
        let name = serde_json::from_str::<String>(&text[pos..key_end])
            .map_err(|_| "JSON 对象成员的键不是合法字符串".to_string())?;
        pos = skip_trivia(text, key_end)?;
        if bytes.get(pos) != Some(&b':') {
            return Err("JSON 对象成员预期冒号".to_string());
        }
        pos = skip_trivia(text, pos + 1)?;
        let value_start = pos;
        let value_end = scan_value_end(text, pos)?;
        pos = skip_trivia(text, value_end)?;
        let mut comma = None;
        if bytes.get(pos) == Some(&b',') {
            comma = Some(pos);
            pos = skip_trivia(text, pos + 1)?;
        }
        members.push(MemberSpan {
            name,
            key_start,
            value_start,
            value_end,
            comma,
        });
        if bytes.get(pos) == Some(&b'}') {
            return Ok(ObjectSpan {
                open,
                close: pos,
                members,
            });
        }
        if comma.is_none() {
            return Err("JSON 对象成员后预期逗号或右括号".to_string());
        }
    }
}

/// 扫描数组元素（值的起点与终点，注释不算在内）；open 不是 `[` 时返回 None。
fn scan_array_elements(text: &str, open: usize) -> Result<Option<Vec<(usize, usize)>>, String> {
    let bytes = text.as_bytes();
    if bytes.get(open) != Some(&b'[') {
        return Ok(None);
    }
    let mut elements = Vec::new();
    let mut pos = skip_trivia(text, open + 1)?;
    if bytes.get(pos) == Some(&b']') {
        return Ok(Some(elements));
    }
    loop {
        let start = pos;
        let end = scan_value_end(text, pos)?;
        elements.push((start, end));
        pos = skip_trivia(text, end)?;
        match bytes.get(pos) {
            Some(b',') => {
                pos = skip_trivia(text, pos + 1)?;
                if bytes.get(pos) == Some(&b']') {
                    return Ok(Some(elements));
                }
            }
            Some(b']') => return Ok(Some(elements)),
            _ => return Err("JSON 数组元素后预期逗号或右括号".to_string()),
        }
    }
}

fn scan_root(text: &str) -> Result<ObjectSpan, String> {
    let start = skip_trivia(text, 0)?;
    let root = scan_object(text, start)?;
    let end = skip_trivia(text, root.close + 1)?;
    if end != text.len() {
        return Err("JSON 根对象后存在额外内容".to_string());
    }
    Ok(root)
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map(|index| index + 1).unwrap_or(0)
}

fn line_indent(text: &str, pos: usize) -> String {
    let start = line_start(text, pos);
    let mut end = start;
    let bytes = text.as_bytes();
    while end < bytes.len() && matches!(bytes[end], b' ' | b'\t') {
        end += 1;
    }
    text[start..end].to_string()
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn object_is_compact(text: &str, object: &ObjectSpan) -> bool {
    !text[object.open..=object.close].contains(['\n', '\r'])
}

fn infer_indent_unit(text: &str, root: &ObjectSpan) -> String {
    let base = line_indent(text, root.open);
    for member in &root.members {
        if line_start(text, member.key_start) <= root.open {
            continue;
        }
        let indent = line_indent(text, member.key_start);
        if indent.len() > base.len() && indent.starts_with(&base) {
            return indent[base.len()..].to_string();
        }
    }
    "  ".to_string()
}

fn object_member_indent(text: &str, object: &ObjectSpan, unit: &str) -> String {
    for member in &object.members {
        if line_start(text, member.key_start) > object.open {
            return line_indent(text, member.key_start);
        }
    }
    format!("{}{}", line_indent(text, object.open), unit)
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

fn render_node(value: &Node, unit: &str, indent: &str, newline: &str, compact: bool) -> String {
    match value {
        Node::String(value) => json_string(value),
        Node::Bool(value) => value.to_string(),
        Node::Array(values) => {
            if values.is_empty() {
                return "[]".to_string();
            }
            if compact {
                let inner = values
                    .iter()
                    .map(|value| render_node(value, unit, indent, newline, compact))
                    .collect::<Vec<_>>()
                    .join(", ");
                return format!("[{inner}]");
            }
            let child_indent = format!("{indent}{unit}");
            let inner = values
                .iter()
                .map(|value| {
                    format!(
                        "{child_indent}{}",
                        render_node(value, unit, &child_indent, newline, compact)
                    )
                })
                .collect::<Vec<_>>()
                .join(&format!(",{newline}"));
            format!("[{newline}{inner}{newline}{indent}]")
        }
        Node::Object(entries) => {
            if entries.is_empty() {
                return "{}".to_string();
            }
            if compact {
                let inner = entries
                    .iter()
                    .map(|(key, value)| {
                        format!(
                            "{}: {}",
                            json_string(key),
                            render_node(value, unit, indent, newline, compact)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                return format!("{{{inner}}}");
            }
            let child_indent = format!("{indent}{unit}");
            let inner = entries
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{child_indent}{}: {}",
                        json_string(key),
                        render_node(value, unit, &child_indent, newline, compact)
                    )
                })
                .collect::<Vec<_>>()
                .join(&format!(",{newline}"));
            format!("{{{newline}{inner}{newline}{indent}}}")
        }
    }
}

fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    let mut in_string = false;
    while index < bytes.len() {
        if in_string {
            let ch = input[index..].chars().next().unwrap();
            out.push(ch);
            if ch == '\\' && index + 1 < bytes.len() {
                index += ch.len_utf8();
                let next = input[index..].chars().next().unwrap();
                out.push(next);
                index += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            index += ch.len_utf8();
        } else if bytes[index] == b'"' {
            in_string = true;
            out.push('"');
            index += 1;
        } else if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
        } else if bytes[index] == b'/' && index + 1 < bytes.len() && bytes[index + 1] == b'*' {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            if index + 1 < bytes.len() {
                index += 2;
            }
        } else {
            let ch = input[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
        }
    }

    let stage = out;
    let stage_bytes = stage.as_bytes();
    let mut final_out = String::with_capacity(stage.len());
    let mut index = 0;
    let mut in_string = false;
    while index < stage_bytes.len() {
        if in_string {
            let ch = stage[index..].chars().next().unwrap();
            final_out.push(ch);
            if ch == '\\' && index + 1 < stage_bytes.len() {
                index += ch.len_utf8();
                let next = stage[index..].chars().next().unwrap();
                final_out.push(next);
                index += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            index += ch.len_utf8();
        } else if stage_bytes[index] == b'"' {
            in_string = true;
            final_out.push('"');
            index += 1;
        } else if stage_bytes[index] == b',' {
            let mut next = index + 1;
            while next < stage_bytes.len() && stage_bytes[next].is_ascii_whitespace() {
                next += 1;
            }
            if next < stage_bytes.len() && matches!(stage_bytes[next], b'}' | b']') {
                index += 1;
            } else {
                final_out.push(',');
                index += 1;
            }
        } else {
            let ch = stage[index..].chars().next().unwrap();
            final_out.push(ch);
            index += ch.len_utf8();
        }
    }
    final_out
}

/// 解析 JSON 或带注释、尾逗号的 JSON；空白文本当成空对象。
pub fn parse(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    match serde_json::from_str(text) {
        Ok(value) => Ok(value),
        Err(first) => serde_json::from_str(&strip_jsonc(text)).map_err(|_| first.to_string()),
    }
}

/// 标准 JSON（没有注释和多余逗号）。空白文本也算。
pub fn is_plain(text: &str) -> bool {
    if text.trim().is_empty() {
        return true;
    }
    serde_json::from_str::<Value>(text).is_ok()
}

/// 同行注释：值或逗号后只有空白，然后 // 到行尾，或 /* */ 后只有空白到行尾。
/// 返回注释结束的绝对位置（换行前）。
fn same_line_comment_end(text: &str, mut pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'/' {
        let mut end = pos + 2;
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        // CR 属于换行，不属于注释
        if end > pos + 2 && bytes[end - 1] == b'\r' {
            end -= 1;
        }
        return Some(end);
    }
    if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
        let mut end = pos + 2;
        while end + 1 < bytes.len() && !(bytes[end] == b'*' && bytes[end + 1] == b'/') {
            end += 1;
        }
        if end + 1 >= bytes.len() {
            return None;
        }
        end += 2;
        let mut after = end;
        while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
            after += 1;
        }
        if after >= bytes.len() || bytes[after] == b'\n' || bytes[after] == b'\r' {
            return Some(end);
        }
    }
    None
}

fn node_to_json(node: &Node) -> Value {
    match node {
        Node::String(value) => Value::String(value.clone()),
        Node::Bool(value) => Value::Bool(*value),
        Node::Array(values) => Value::Array(values.iter().map(node_to_json).collect()),
        Node::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), node_to_json(value)))
                .collect(),
        ),
    }
}

fn duplicate_key(object: &ObjectSpan) -> Option<String> {
    for (index, member) in object.members.iter().enumerate() {
        if object.members[..index]
            .iter()
            .any(|other| other.name == member.name)
        {
            return Some(member.name.clone());
        }
    }
    None
}

/// 在对象末尾插入一个成员。parent 是对象在文本里的扫描结果。
fn insert_member(
    text: &str,
    object: &ObjectSpan,
    key: &str,
    node: &Node,
    unit: &str,
) -> Result<String, String> {
    let newline = newline_of(text);
    if object.members.is_empty() {
        let member_indent = object_member_indent(text, object, unit);
        let member = format!(
            "{}: {}",
            json_string(key),
            render_node(node, unit, &member_indent, newline, false)
        );
        let closing_indent = line_indent(text, object.open);
        let mut out = text.to_string();
        let interior = &text[object.open + 1..object.close];
        if interior.chars().all(char::is_whitespace) {
            out.replace_range(
                object.open + 1..object.close,
                &format!("{newline}{member_indent}{member}{newline}{closing_indent}"),
            );
        } else {
            let leading = if text[..object.close].ends_with('\n') {
                ""
            } else {
                newline
            };
            out.insert_str(
                object.close,
                &format!("{leading}{member_indent}{member}{newline}{closing_indent}"),
            );
        }
        return Ok(out);
    }

    if object_is_compact(text, object) {
        let member = format!(
            "{}: {}",
            json_string(key),
            render_node(node, unit, "", newline, true)
        );
        let last = object.members.last().expect("非空");
        let mut out = text.to_string();
        if let Some(comma) = last.comma {
            out.insert_str(comma + 1, &format!(" {member},"));
        } else {
            out.insert_str(last.value_end, &format!(", {member}"));
        }
        return Ok(out);
    }

    let member_indent = object_member_indent(text, object, unit);
    let member = format!(
        "{}: {}",
        json_string(key),
        render_node(node, unit, &member_indent, newline, false)
    );
    let last = object.members.last().expect("非空");
    let mut out = text.to_string();
    if last.comma.is_some() {
        // 尾逗号：在该行行尾（同行注释之后）另起一行，新成员同样带逗号。
        let after_comma = last.comma.expect("已检查") + 1;
        let line_end = match same_line_comment_end(text, after_comma) {
            Some(end) => end,
            None => {
                let mut end = after_comma;
                let bytes = text.as_bytes();
                while end < bytes.len() && bytes[end] != b'\n' {
                    end += 1;
                }
                if end > after_comma && bytes[end - 1] == b'\r' {
                    end -= 1;
                }
                end
            }
        };
        out.insert_str(line_end, &format!("{newline}{member_indent}{member},"));
    } else if let Some(comment_end) = same_line_comment_end(text, last.value_end) {
        out.insert_str(comment_end, &format!("{newline}{member_indent}{member}"));
        out.insert_str(last.value_end, ",");
    } else {
        out.insert_str(
            last.value_end,
            &format!(",{newline}{member_indent}{member}"),
        );
    }
    Ok(out)
}

/// 成员是否独占自己的行：键前面只有空白，值（和逗号）后面只有空白与同行注释。
fn member_stands_alone(text: &str, member: &MemberSpan) -> Option<usize> {
    let start = line_start(text, member.key_start);
    if !text[start..member.key_start]
        .chars()
        .all(|ch| ch == ' ' || ch == '\t')
    {
        return None;
    }
    let after = match member.comma {
        Some(comma) => comma + 1,
        None => member.value_end,
    };
    let rest_end = match same_line_comment_end(text, after) {
        Some(end) => end,
        None => {
            let mut pos = after;
            let bytes = text.as_bytes();
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] != b'\n' && bytes[pos] != b'\r' {
                return None;
            }
            pos
        }
    };
    // rest_end 位于换行前（或文本末尾）
    let bytes = text.as_bytes();
    let mut end = rest_end;
    if end < bytes.len() && bytes[end] == b'\r' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'\n' {
        end += 1;
    }
    Some(end)
}

fn remove_member(text: &str, object: &ObjectSpan, index: usize) -> String {
    let member = &object.members[index];
    let mut out = text.to_string();
    if let Some(delete_end) = member_stands_alone(text, member) {
        let delete_start = line_start(text, member.key_start);
        let remove_comma_before = member.comma.is_none() && index > 0;
        out.replace_range(delete_start..delete_end, "");
        if remove_comma_before {
            if let Some(comma) = object.members[index - 1].comma {
                out.replace_range(comma..comma + 1, "");
            }
        }
    } else if object.members.len() == 1 {
        let end = match member.comma {
            Some(comma) => comma + 1,
            None => member.value_end,
        };
        out.replace_range(member.key_start..end, "");
    } else if let Some(comma) = member.comma {
        let mut end = comma + 1;
        let bytes = text.as_bytes();
        while end < bytes.len() && matches!(bytes[end], b' ' | b'\t') {
            end += 1;
        }
        out.replace_range(member.key_start..end, "");
    } else if index > 0 {
        out.replace_range(object.members[index - 1].value_end..member.value_end, "");
    } else {
        out.replace_range(member.key_start..member.value_end, "");
    }
    out
}

/// 对象没有成员且内部只有空白时折叠成 {}。
fn collapse_if_empty(text: &str, open: usize) -> Result<String, String> {
    let object = scan_object(text, open)?;
    if object.members.is_empty()
        && text[object.open + 1..object.close]
            .chars()
            .all(char::is_whitespace)
    {
        let mut out = text.to_string();
        out.replace_range(object.open + 1..object.close, "");
        Ok(out)
    } else {
        Ok(text.to_string())
    }
}

fn check_duplicate(object: &ObjectSpan) -> Result<(), String> {
    if let Some(key) = duplicate_key(object) {
        return Err(format!("配置里有重复的键：{key}"));
    }
    Ok(())
}

/// 定位 path 的父对象，返回 (父对象扫描结果, 父对象 open 位置)。缺的层级返回 None。
fn locate_parent(text: &str, path: &[&str]) -> Result<Option<(usize, ObjectSpan)>, String> {
    let mut current_open = skip_trivia(text, 0)?;
    let mut current = scan_object(text, current_open)?;
    check_duplicate(&current)?;
    for key in &path[..path.len() - 1] {
        match current.members.iter().find(|member| member.name == *key) {
            None => return Ok(None),
            Some(member) => {
                if text.as_bytes().get(member.value_start) != Some(&b'{') {
                    return Ok(None);
                }
                current_open = member.value_start;
                current = scan_object(text, current_open)?;
                check_duplicate(&current)?;
            }
        }
    }
    Ok(Some((current_open, current)))
}

fn reparsed(text: &str) -> Result<String, String> {
    parse(text)?;
    Ok(text.to_string())
}

/// 按路径设置成员。内容相同时一个字节都不动；已有的对象逐个成员改；没有就加在所在对象最后，缺的上级对象一并补上。
pub fn set(text: &str, path: &[&str], node: &Node) -> Result<String, String> {
    if path.is_empty() {
        return Err("路径不能为空".to_string());
    }
    if text.trim().is_empty() {
        // 新文档：{⏎  …⏎}⏎，两空格，LF
        let newline = "\n";
        let unit = "  ";
        let mut inner = node.clone();
        for key in path[1..].iter().rev() {
            inner = Node::Object(vec![(key.to_string(), inner)]);
        }
        let member_indent = unit.to_string();
        let member = format!(
            "{}: {}",
            json_string(path[0]),
            render_node(&inner, unit, &member_indent, newline, false)
        );
        return Ok(format!(
            "{{{newline}{member_indent}{member}{newline}}}{newline}"
        ));
    }
    let out = set_in_existing(text, path, node)?;
    reparsed(&out)
}

fn set_in_existing(text: &str, path: &[&str], node: &Node) -> Result<String, String> {
    let root = scan_root(text)?;
    check_duplicate(&root)?;
    let unit = infer_indent_unit(text, &root);

    // 逐级找已有的对象，记录最深一层
    let mut depth = 0usize;
    let mut current = root.clone();
    while depth < path.len() - 1 {
        match current.members.iter().find(|m| m.name == path[depth]) {
            Some(member) if text.as_bytes().get(member.value_start) == Some(&b'{') => {
                let child = scan_object(text, member.value_start)?;
                check_duplicate(&child)?;
                current = child;
                depth += 1;
            }
            Some(_) => {
                return Err(format!("配置路径 {} 不是 JSON 对象", path[depth]));
            }
            None => break,
        }
    }

    if depth == path.len() - 1 {
        // 父对象存在：合并或替换或插入最后一级
        let key = path[path.len() - 1];
        if let Some(member) = current.members.iter().find(|m| m.name == key) {
            return set_existing_member(text, member, node, &unit);
        }
        let out = insert_member(text, &current, key, node, &unit)?;
        return Ok(out);
    }

    // 缺的上级对象一并补上：包成嵌套对象插入到最深一层
    let mut inner = node.clone();
    for key in path[depth + 1..].iter().rev() {
        inner = Node::Object(vec![(key.to_string(), inner)]);
    }
    insert_member(text, &current, path[depth], &inner, &unit)
}

fn set_existing_member(
    text: &str,
    member: &MemberSpan,
    node: &Node,
    unit: &str,
) -> Result<String, String> {
    let existing_text = &text[member.value_start..member.value_end];
    let existing_parsed = parse(existing_text).ok();
    let target = node_to_json(node);

    // 对象合并：已有值是对象且节点是对象
    if let (Node::Object(entries), Some(Value::Object(_))) = (node, &existing_parsed) {
        if text.as_bytes().get(member.value_start) == Some(&b'{') {
            let object = scan_object(text, member.value_start)?;
            check_duplicate(&object)?;
            let mut out = text.to_string();
            // 删掉节点里没有的成员（从后往前，位置不失效）
            let extra: Vec<usize> = object
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| !entries.iter().any(|(key, _)| key == &m.name))
                .map(|(index, _)| index)
                .collect();
            // 从后往前删，每次重新扫描（删除点都在对象内部，open 位置不变）
            for index in extra.iter().rev() {
                let obj = scan_object(&out, member.value_start)?;
                out = remove_member(&out, &obj, *index);
            }
            // 逐个设置节点里的成员
            for (key, value) in entries {
                out = set_nested_in_object(&out, member.value_start, key, value, unit)?;
            }
            return Ok(out);
        }
    }

    // 内容相同：一个字节都不动
    if existing_parsed.as_ref() == Some(&target) {
        return Ok(text.to_string());
    }

    let newline = newline_of(text);

    // 数组：元素个数相同时只替换有变化的元素，元素之间的注释与排版不动
    if let Node::Array(values) = node {
        if let Some(elements) = scan_array_elements(text, member.value_start)? {
            if elements.len() == values.len() {
                let mut out = text.to_string();
                for (index, (start, end)) in elements.iter().enumerate().rev() {
                    let existing = parse(&text[*start..*end]).ok();
                    let target = node_to_json(&values[index]);
                    if existing.as_ref() == Some(&target) {
                        continue;
                    }
                    let compact = !text[*start..*end].contains(['\n', '\r']);
                    let indent = line_indent(text, *start);
                    let rendered = render_node(&values[index], unit, &indent, newline, compact);
                    out.replace_range(*start..*end, &rendered);
                }
                return Ok(out);
            }
        }
    }

    // 替换：单行保持单行，多行保持多行
    let compact = !existing_text.contains(['\n', '\r']);
    let indent = line_indent(text, member.key_start);
    let rendered = render_node(node, unit, &indent, newline, compact);
    let mut out = text.to_string();
    out.replace_range(member.value_start..member.value_end, &rendered);
    Ok(out)
}

/// 在 open 位置的对象里设置一个成员（对象合并的递归步）。
fn set_nested_in_object(
    text: &str,
    open: usize,
    key: &str,
    node: &Node,
    unit: &str,
) -> Result<String, String> {
    let object = scan_object(text, open)?;
    check_duplicate(&object)?;
    if let Some(member) = object.members.iter().find(|m| m.name == key) {
        return set_existing_member(text, member, node, unit);
    }
    insert_member(text, &object, key, node, unit)
}

/// 按路径删除成员：只删它自己和同一行的行尾注释，别处的注释不动。没有时原样返回。
pub fn remove(text: &str, path: &[&str]) -> Result<String, String> {
    if path.is_empty() {
        return Err("路径不能为空".to_string());
    }
    if text.trim().is_empty() {
        return Ok(text.to_string());
    }
    let Some((_, parent)) = locate_parent(text, path)? else {
        return Ok(text.to_string());
    };
    let key = path[path.len() - 1];
    let Some(index) = parent.members.iter().position(|m| m.name == key) else {
        return Ok(text.to_string());
    };
    let out = remove_member(text, &parent, index);
    // 折叠空对象
    let reparsed_root = scan_root(&out).map_err(|error| error.to_string());
    match reparsed_root {
        Ok(_) => {
            let collapsed = collapse_empty_at(&out, path)?;
            reparsed(&collapsed)
        }
        Err(error) => Err(error),
    }
}

/// 折叠 path 父对象（删除后可能变空）。对象内部还有注释时保留。
fn collapse_empty_at(text: &str, path: &[&str]) -> Result<String, String> {
    // 重新扫描定位（位置在删除后已变化）
    let mut current_open = skip_trivia(text, 0)?;
    if text.as_bytes().get(current_open) != Some(&b'{') {
        return Ok(text.to_string());
    }
    let mut current = scan_object(text, current_open)?;
    for key in &path[..path.len() - 1] {
        match current.members.iter().find(|m| m.name == *key) {
            Some(member) if text.as_bytes().get(member.value_start) == Some(&b'{') => {
                current_open = member.value_start;
                current = scan_object(text, current_open)?;
            }
            _ => return Ok(text.to_string()),
        }
    }
    collapse_if_empty(text, current_open)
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
}
