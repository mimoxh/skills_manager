//! 环境变量引用的读写：资源库形式是 `${NAME}`（或 `${NAME:-默认值}`），各工具的写法不同。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefStyle {
    /// 不展开，或没有证据说明会展开
    None,
    /// ${NAME}（读的时候也认 ${env:NAME}）
    Dollar,
    /// 另外认 ${NAME:-默认值}
    DollarDefault,
    /// ${env:NAME}
    DollarEnv,
    /// {env:NAME}
    Brace,
    /// 不展开文字，用专门的键写变量名（Codex）
    Named,
}

/// 编辑器占位符，永远不当成环境变量。
const EDITOR_PLACEHOLDERS: [&str; 4] = [
    "workspaceFolder",
    "workspaceFolderBasename",
    "userHome",
    "pathSeparator",
];

#[derive(Debug, Clone, PartialEq)]
struct Ref {
    start: usize,
    end: usize,
    name: String,
    default: Option<String>,
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn valid_bare_name(name: &str) -> bool {
    valid_name(name)
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}

fn is_editor_placeholder(name: &str) -> bool {
    EDITOR_PLACEHOLDERS.contains(&name)
}

/// 扫描值里的 `${...}` 与 `{env:...}` 引用；bare 为真时再认整值写法。
fn scan(value: &str, bare: bool) -> Vec<Ref> {
    let bytes = value.as_bytes();
    let mut refs = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        if bytes[pos] == b'$' && pos + 1 < bytes.len() && bytes[pos + 1] == b'{' {
            let Some(close) = value[pos + 2..].find('}').map(|index| pos + 2 + index) else {
                pos += 2;
                continue;
            };
            let inner = &value[pos + 2..close];
            let end = close + 1;
            if let Some(name) = inner.strip_prefix("env:") {
                if valid_name(name) && !is_editor_placeholder(name) {
                    refs.push(Ref {
                        start: pos,
                        end,
                        name: name.to_string(),
                        default: None,
                    });
                }
            } else {
                let (name, default) = match inner.split_once(":-") {
                    Some((name, default)) => (name, Some(default.to_string())),
                    None => (inner, None),
                };
                if valid_name(name) && !is_editor_placeholder(name) {
                    refs.push(Ref {
                        start: pos,
                        end,
                        name: name.to_string(),
                        default,
                    });
                }
            }
            pos = end;
            continue;
        }
        if bytes[pos] == b'{' && value[pos..].starts_with("{env:") {
            let Some(close) = value[pos + 5..].find('}').map(|index| pos + 5 + index) else {
                pos += 1;
                continue;
            };
            let name = &value[pos + 5..close];
            if valid_name(name) && !is_editor_placeholder(name) {
                refs.push(Ref {
                    start: pos,
                    end: close + 1,
                    name: name.to_string(),
                    default: None,
                });
            }
            pos = close + 1;
            continue;
        }
        pos += 1;
    }
    if bare {
        refs.extend(scan_bare(value));
    }
    refs.sort_by_key(|reference| reference.start);
    refs
}

/// 整值写法：`$NAME`、`%NAME%`、`<scheme> $NAME`，NAME 仅大写。
fn scan_bare(value: &str) -> Vec<Ref> {
    let bare = |name: &str, start: usize, end: usize| {
        valid_bare_name(name).then_some(Ref {
            start,
            end,
            name: name.to_string(),
            default: None,
        })
    };
    if let Some(rest) = value.strip_prefix('$') {
        if let Some(reference) = bare(rest, 0, value.len()) {
            return vec![reference];
        }
    }
    if let Some(rest) = value.strip_prefix('%') {
        if let Some(name) = rest.strip_suffix('%') {
            if let Some(reference) = bare(name, 0, value.len()) {
                return vec![reference];
            }
        }
    }
    if let Some((scheme, dollar)) = value.split_once(' ') {
        if !scheme.is_empty() && !scheme.contains(char::is_whitespace) {
            if let Some(name) = dollar.strip_prefix('$') {
                if let Some(reference) = bare(name, scheme.len() + 1, value.len()) {
                    return vec![reference];
                }
            }
        }
    }
    Vec::new()
}

fn replace_all(value: &str, refs: &[Ref], replacement: &dyn Fn(&Ref) -> String) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pos = 0;
    for reference in refs {
        out.push_str(&value[pos..reference.start]);
        out.push_str(&replacement(reference));
        pos = reference.end;
    }
    out.push_str(&value[pos..]);
    out
}

/// 读：把这种写法的引用换成资源库的 `${NAME}`；工具不会展开的写法原样保留。
pub fn canonical(value: &str, style: RefStyle) -> String {
    let refs = scan(value, false);
    if refs.is_empty() {
        return value.to_string();
    }
    let converts: Vec<Ref> = refs
        .iter()
        .filter(|reference| {
            let text = &value[reference.start..reference.end];
            match style {
                RefStyle::Dollar | RefStyle::DollarDefault | RefStyle::DollarEnv => {
                    text.starts_with("${env:")
                }
                RefStyle::Brace => text.starts_with("{env:"),
                RefStyle::None | RefStyle::Named => false,
            }
        })
        .cloned()
        .collect();
    replace_all(value, &converts, &|reference| {
        format!("${{{}}}", reference.name)
    })
}

/// 写：把值里的引用（不论哪种写法）换成目标的写法；目标表达不了时返回 None。没有引用时原样返回。
pub fn express(value: &str, style: RefStyle, bare: bool) -> Option<String> {
    let refs = scan(value, bare);
    if refs.is_empty() {
        return Some(value.to_string());
    }
    if matches!(style, RefStyle::None | RefStyle::Named) {
        return None;
    }
    if style != RefStyle::DollarDefault && refs.iter().any(|reference| reference.default.is_some())
    {
        return None;
    }
    let render = |reference: &Ref| {
        let body = match (style, &reference.default) {
            (RefStyle::DollarDefault, Some(default)) => format!("{}:-{}", reference.name, default),
            _ => reference.name.clone(),
        };
        match style {
            RefStyle::Dollar | RefStyle::DollarDefault => format!("${{{body}}}"),
            RefStyle::DollarEnv => format!("${{env:{body}}}"),
            RefStyle::Brace => format!("{{env:{body}}}"),
            RefStyle::None | RefStyle::Named => unreachable!(),
        }
    };
    Some(replace_all(value, &refs, &render))
}

/// 资源库形式：值里所有写法的引用统一成 `${NAME}` / `${NAME:-默认值}`。
pub fn library_form(value: &str, bare: bool) -> String {
    let refs = scan(value, bare);
    if refs.is_empty() {
        return value.to_string();
    }
    replace_all(value, &refs, &|reference| match &reference.default {
        Some(default) => format!("${{{}:-{}}}", reference.name, default),
        None => format!("${{{}}}", reference.name),
    })
}

/// 值里引用的变量名，按出现顺序去重。
pub fn names(value: &str, bare: bool) -> Vec<String> {
    let mut seen = Vec::new();
    for reference in scan(value, bare) {
        if !seen.contains(&reference.name) {
            seen.push(reference.name);
        }
    }
    seen
}

/// 换成真实值；缺变量（且没有默认值）时返回缺的变量名。
pub fn resolve(
    value: &str,
    bare: bool,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<String, Vec<String>> {
    let refs = scan(value, bare);
    if refs.is_empty() {
        return Ok(value.to_string());
    }
    let missing = std::cell::RefCell::new(Vec::new());
    let out = replace_all(value, &refs, &|reference| match lookup(&reference.name) {
        Some(real) => real,
        None => match &reference.default {
            Some(default) => default.clone(),
            None => {
                let mut missing = missing.borrow_mut();
                if !missing.contains(&reference.name) {
                    missing.push(reference.name.clone());
                }
                value[reference.start..reference.end].to_string()
            }
        },
    });
    let missing = missing.into_inner();
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_per_style() {
        for (style, input, expected) in [
            (RefStyle::Dollar, "${A}", "${A}"),
            (RefStyle::Dollar, "${env:A}", "${A}"),
            (RefStyle::Dollar, "{env:A}", "{env:A}"),
            (RefStyle::DollarDefault, "${env:A}", "${A}"),
            (RefStyle::DollarDefault, "${A:-x}", "${A:-x}"),
            (RefStyle::DollarEnv, "${env:A}", "${A}"),
            (RefStyle::DollarEnv, "${A}", "${A}"),
            (RefStyle::DollarEnv, "{env:A}", "{env:A}"),
            (RefStyle::Brace, "{env:A}", "${A}"),
            (RefStyle::Brace, "${env:A}", "${env:A}"),
            (RefStyle::None, "${env:A}", "${env:A}"),
            (RefStyle::Named, "{env:A}", "{env:A}"),
        ] {
            assert_eq!(canonical(input, style), expected, "{style:?} {input}");
        }
    }

    #[test]
    fn express_per_style() {
        for (style, input, expected) in [
            (RefStyle::Dollar, "${A}", Some("${A}")),
            (RefStyle::Dollar, "{env:A}", Some("${A}")),
            (RefStyle::DollarEnv, "${A}", Some("${env:A}")),
            (RefStyle::Brace, "${A}", Some("{env:A}")),
            (RefStyle::Brace, "x{env:A}y", Some("x{env:A}y")),
            (RefStyle::DollarDefault, "${A:-d}", Some("${A:-d}")),
            (RefStyle::Dollar, "${A:-d}", None),
            (RefStyle::Brace, "${A:-d}", None),
            (RefStyle::None, "${A}", None),
            (RefStyle::Named, "${A}", None),
            (RefStyle::Named, "plain", Some("plain")),
            (RefStyle::Dollar, "plain", Some("plain")),
        ] {
            assert_eq!(
                express(input, style, false).as_deref(),
                expected,
                "{style:?} {input}"
            );
        }
    }

    #[test]
    fn express_two_references_and_scheme() {
        assert_eq!(
            express("Bearer ${A}", RefStyle::Brace, true).as_deref(),
            Some("Bearer {env:A}")
        );
        assert_eq!(
            express("${A}-${B}", RefStyle::DollarEnv, false).as_deref(),
            Some("${env:A}-${env:B}")
        );
    }

    #[test]
    fn bare_forms_only_with_bare() {
        assert_eq!(names("$TOKEN", true), vec!["TOKEN"]);
        assert_eq!(names("$TOKEN", false), Vec::<String>::new());
        assert_eq!(names("%TOKEN%", true), vec!["TOKEN"]);
        assert_eq!(names("Bearer $TOKEN", true), vec!["TOKEN"]);
        assert_eq!(names("$uper", true), Vec::<String>::new());
        assert_eq!(names("100%", true), Vec::<String>::new());
        assert_eq!(names("%a%b", true), Vec::<String>::new());
        assert_eq!(names("$5", true), Vec::<String>::new());
        assert_eq!(names("${}", false), Vec::<String>::new());
        assert_eq!(names("${a b}", false), Vec::<String>::new());
        assert_eq!(
            express("$TOKEN", RefStyle::Dollar, true).as_deref(),
            Some("${TOKEN}")
        );
        assert_eq!(
            express("Bearer $TOKEN", RefStyle::Brace, true).as_deref(),
            Some("Bearer {env:TOKEN}")
        );
    }

    #[test]
    fn editor_placeholders_untouched() {
        for placeholder in [
            "${workspaceFolder}",
            "${workspaceFolderBasename}",
            "${userHome}",
            "${pathSeparator}",
        ] {
            assert_eq!(names(placeholder, true), Vec::<String>::new());
            assert_eq!(
                express(placeholder, RefStyle::Brace, true).as_deref(),
                Some(placeholder)
            );
            assert_eq!(canonical(placeholder, RefStyle::Dollar), placeholder);
        }
    }

    #[test]
    fn names_in_order_deduped() {
        assert_eq!(names("${B}${A}${B}", false), vec!["B", "A"]);
        assert_eq!(names("no refs", false), Vec::<String>::new());
    }

    #[test]
    fn resolve_set_unset_default() {
        let lookup = |name: &str| match name {
            "SET" => Some("real".to_string()),
            "EMPTY" => Some(String::new()),
            _ => None,
        };
        assert_eq!(resolve("${SET}", false, &lookup).as_deref(), Ok("real"));
        assert_eq!(resolve("${EMPTY}", false, &lookup).as_deref(), Ok(""));
        assert_eq!(
            resolve("${MISSING}", false, &lookup),
            Err(vec!["MISSING".to_string()])
        );
        assert_eq!(
            resolve("${MISSING:-back}", false, &lookup).as_deref(),
            Ok("back")
        );
        assert_eq!(
            resolve("a${MISSING}b${SET}", false, &lookup),
            Err(vec!["MISSING".to_string()])
        );
        assert_eq!(resolve("plain", false, &lookup).as_deref(), Ok("plain"));
    }
}
