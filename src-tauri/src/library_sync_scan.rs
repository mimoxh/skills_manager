//! 新版同步的敏感内容扫描：硬排除规则与软拦截规则。

use crate::error::{AppError, AppResult};
use std::{fs, path::Path};
use walkdir::WalkDir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScanFinding {
    pub(crate) rule: String,
    pub(crate) path: String,
    pub(crate) line: Option<u64>,
    pub(crate) reason: String,
    pub(crate) excerpt: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RevisionScan {
    pub(crate) hard: Vec<ScanFinding>,
    pub(crate) soft: Vec<ScanFinding>,
}

fn finding(rule: &str, path: &str, reason: &str) -> ScanFinding {
    ScanFinding {
        rule: rule.to_string(),
        path: path.to_string(),
        line: None,
        reason: reason.to_string(),
        excerpt: String::new(),
    }
}

fn is_env_file(name: &str) -> bool {
    if matches!(
        name,
        ".env.example" | ".env.sample" | ".env.template" | ".env.dist"
    ) {
        return false;
    }
    name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
}

fn is_private_key_name(name: &str) -> bool {
    if matches!(name, "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".p12") || lower.ends_with(".pfx")
}

fn contains_private_key(bytes: &[u8]) -> bool {
    let pattern =
        regex::bytes::Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----").expect("私钥正则应编译");
    pattern.is_match(bytes)
}

fn scannable_text_bytes(bytes: &[u8]) -> Option<&[u8]> {
    const MAX_SIZE: usize = 1024 * 1024;
    const PREFIX_SIZE: usize = 8 * 1024;
    if bytes.len() > MAX_SIZE {
        return None;
    }
    let prefix_len = bytes.len().min(PREFIX_SIZE);
    if bytes[..prefix_len].contains(&0) {
        return None;
    }
    Some(bytes)
}

struct SoftRules {
    aws_access_key: regex::Regex,
    github_token: regex::Regex,
    api_key_token: regex::Regex,
    bearer_token: regex::Regex,
    secret_assignment: regex::Regex,
    credential_url: regex::Regex,
    local_user_path: regex::Regex,
}

impl SoftRules {
    fn new() -> Self {
        Self {
            aws_access_key: regex::Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")
                .expect("AWS 正则应编译"),
            github_token: regex::Regex::new(
                r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b|\bgithub_pat_[A-Za-z0-9_]{50,}\b",
            )
            .expect("GitHub 正则应编译"),
            api_key_token: regex::Regex::new(
                r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|\bxox[abprs]-[A-Za-z0-9-]{10,}|\bAIza[0-9A-Za-z_-]{35}\b",
            )
            .expect("API key 正则应编译"),
            bearer_token: regex::Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{20,}")
                .expect("Bearer 正则应编译"),
            secret_assignment: regex::Regex::new(
                r#"(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret)\b["']?\s*[:=]\s*["']?([^\s"'<>{}$]{8,})"#,
            )
            .expect("机密赋值正则应编译"),
            credential_url: regex::Regex::new(r"\b[a-z][a-z0-9+.-]*://[^/\s:@]+:[^/\s@]+@")
                .expect("凭据 URL 正则应编译"),
            local_user_path: regex::Regex::new(
                r"(?i)(?:/Users/|/home/|[A-Za-z]:\\Users\\)([^/\\\s]+)",
            )
            .expect("本机路径正则应编译"),
        }
    }
}

/// 展示前把像密钥的片段换成占位；拿不准的长串也遮住。只用于显示，不参与任何判定。
pub(crate) fn mask_secrets(text: &str, mark: &str) -> String {
    static RULES: std::sync::OnceLock<(SoftRules, regex::Regex, regex::Regex)> =
        std::sync::OnceLock::new();
    let (rules, basic, long) = RULES.get_or_init(|| {
        (
            SoftRules::new(),
            regex::Regex::new(r"(?i)\bbasic\s+[A-Za-z0-9+/=]{12,}").expect("Basic 正则应编译"),
            regex::Regex::new(r"[A-Za-z0-9_-]{32,}").expect("长串正则应编译"),
        )
    });
    let mut text = text.to_string();
    for rule in [
        &rules.aws_access_key,
        &rules.github_token,
        &rules.bearer_token,
        &rules.api_key_token,
        basic,
    ] {
        text = rule.replace_all(&text, regex::NoExpand(mark)).into_owned();
    }
    text = rules
        .credential_url
        .replace_all(&text, |found: &regex::Captures| {
            let scheme = found[0].split("://").next().unwrap_or_default().to_string();
            format!("{scheme}://{mark}@")
        })
        .into_owned();
    text = rules
        .secret_assignment
        .replace_all(&text, |found: &regex::Captures| {
            let whole = &found[0];
            format!("{}{mark}", &whole[..whole.len() - found[2].len()])
        })
        .into_owned();
    long.replace_all(&text, |found: &regex::Captures| {
        let token = &found[0];
        let mixed = token.bytes().any(|byte| byte.is_ascii_digit())
            && token.bytes().any(|byte| byte.is_ascii_alphabetic());
        if mixed { mark } else { token }.to_string()
    })
    .into_owned()
}

fn mask_excerpt(value: &str) -> String {
    let count = value.chars().count();
    let prefix = value.chars().take(4).collect::<String>();
    format!("{prefix}…(共 {count} 字符)")
}

fn soft_finding(
    rule: &str,
    path: &str,
    line: Option<u64>,
    reason: &str,
    matched: &str,
) -> ScanFinding {
    ScanFinding {
        rule: rule.to_string(),
        path: path.to_string(),
        line,
        reason: reason.to_string(),
        excerpt: mask_excerpt(matched),
    }
}

fn is_placeholder_value(value: &str) -> bool {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    (trimmed.starts_with('<') && trimmed.ends_with('>'))
        || trimmed.starts_with('$')
        || (trimmed.starts_with('%') && trimmed.ends_with('%') && trimmed.len() > 2)
        || ["xxx", "your", "example", "changeme", "placeholder", "***"]
            .iter()
            .any(|marker| lower.contains(marker))
}

fn is_placeholder_user(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (name.starts_with('<') && name.ends_with('>'))
        || name.starts_with('$')
        || (name.starts_with('%') && name.ends_with('%'))
        || matches!(
            lower.as_str(),
            "shared" | "public" | "user" | "username" | "you" | "me" | "name" | "xxx"
        )
}

fn scan_soft_line(rules: &SoftRules, line_text: &str, path: &str, line: u64) -> Vec<ScanFinding> {
    let mut findings = Vec::new();
    for (rule, reason, matches) in [
        (
            "awsAccessKey",
            "疑似 AWS 访问密钥",
            rules
                .aws_access_key
                .find_iter(line_text)
                .map(|item| item.as_str().to_string())
                .collect::<Vec<_>>(),
        ),
        (
            "githubToken",
            "疑似 GitHub 访问令牌",
            rules
                .github_token
                .find_iter(line_text)
                .map(|item| item.as_str().to_string())
                .collect::<Vec<_>>(),
        ),
        (
            "apiKeyToken",
            "疑似 API 密钥或令牌",
            rules
                .api_key_token
                .find_iter(line_text)
                .map(|item| item.as_str().to_string())
                .collect::<Vec<_>>(),
        ),
        (
            "bearerToken",
            "疑似 Bearer 令牌",
            rules
                .bearer_token
                .find_iter(line_text)
                .map(|item| item.as_str().to_string())
                .collect::<Vec<_>>(),
        ),
        (
            "credentialUrl",
            "疑似带凭据的 URL",
            rules
                .credential_url
                .find_iter(line_text)
                .map(|item| item.as_str().to_string())
                .collect::<Vec<_>>(),
        ),
    ] {
        for matched in matches {
            findings.push(soft_finding(rule, path, Some(line), reason, &matched));
        }
    }
    for captures in rules.secret_assignment.captures_iter(line_text) {
        if let Some(value) = captures.get(2) {
            if !is_placeholder_value(value.as_str()) {
                findings.push(soft_finding(
                    "secretAssignment",
                    path,
                    Some(line),
                    "疑似机密赋值",
                    value.as_str(),
                ));
            }
        }
    }
    for captures in rules.local_user_path.captures_iter(line_text) {
        let Some(name) = captures.get(1) else {
            continue;
        };
        if !is_placeholder_user(name.as_str()) {
            let matched = captures.get(0).expect("正则整体匹配").as_str();
            findings.push(soft_finding(
                "localUserPath",
                path,
                Some(line),
                "疑似本机用户路径",
                matched,
            ));
        }
    }
    findings
}

fn scan_soft_text(text: &str, path: &str, rules: &SoftRules) -> Vec<ScanFinding> {
    let mut findings = Vec::new();
    for (index, line) in text.lines().enumerate() {
        findings.extend(scan_soft_line(rules, line, path, index as u64 + 1));
    }
    findings
}

/// 扫描修订 content 下的普通文件。文件名规则不受二进制探测影响；
/// 内容规则只扫描不超过 1 MiB 且前 8 KiB 无 NUL 的文件。
pub(crate) fn scan_revision_content(content: &Path) -> AppResult<RevisionScan> {
    #[cfg(test)]
    crate::work_log::note(crate::work_log::Work::Scan, content);
    let mut files = Vec::new();
    for entry in WalkDir::new(content).follow_links(false) {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();

    let mut scan = RevisionScan::default();
    let rules = SoftRules::new();
    for path in files {
        let relative = path
            .strip_prefix(content)
            .map_err(|error| AppError::Message(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/");
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if is_env_file(&name) {
            scan.hard
                .push(finding("envFile", &relative, "环境变量文件，可能含有机密"));
        }
        if is_private_key_name(&name) {
            scan.hard.push(finding(
                "privateKey",
                &relative,
                "文件名疑似私钥或证书私钥容器",
            ));
        }

        let bytes = fs::read(&path)?;
        let Some(text_bytes) = scannable_text_bytes(&bytes) else {
            continue;
        };
        if contains_private_key(text_bytes)
            && !scan
                .hard
                .iter()
                .any(|hit| hit.rule == "privateKey" && hit.path == relative)
        {
            scan.hard
                .push(finding("privateKey", &relative, "文件内容包含私钥块"));
        }
        let text = String::from_utf8_lossy(text_bytes);
        scan.soft.extend(scan_soft_text(&text, &relative, &rules));
    }
    Ok(scan)
}

#[allow(dead_code)]
fn secret_option_name(option: &str) -> bool {
    let name = option
        .trim_start_matches('-')
        .split('=')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    ["token", "secret", "password", "key", "auth"]
        .iter()
        .any(|marker| name.contains(marker))
}

#[allow(dead_code)]
fn mcp_secret_finding(path: &str, value: &str) -> ScanFinding {
    soft_finding(
        "mcpArgSecret",
        path,
        None,
        "MCP 参数疑似包含明文机密",
        value,
    )
}

#[allow(dead_code)]
fn scan_mcp_url(url: &str) -> bool {
    let Some(scheme_end) = url.find("://") else {
        return false;
    };
    let rest = &url[scheme_end + 3..];
    let authority_end = rest
        .find(|ch| matches!(ch, '/' | '?' | '#'))
        .unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority
        .rsplit_once('@')
        .is_some_and(|(userinfo, _)| userinfo.contains(':'))
    {
        return true;
    }
    let Some(query_start) = url.find('?') else {
        return false;
    };
    let query_end = url[query_start + 1..]
        .find('#')
        .map(|index| query_start + 1 + index)
        .unwrap_or(url.len());
    url[query_start + 1..query_end].split('&').any(|part| {
        let key = part
            .split('=')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        ["token", "key", "secret", "sig", "signature", "password"]
            .iter()
            .any(|marker| key.contains(marker))
    })
}

/// 扫描单个 MCP 服务配置。本工单只提供纯函数与单测，接入分发扫描属于 #27。
#[allow(dead_code)]
pub(crate) fn scan_mcp_server(server: &serde_json::Value) -> Vec<ScanFinding> {
    let rules = SoftRules::new();
    let mut findings = Vec::new();
    if let Some(args) = server.get("args").and_then(|value| value.as_array()) {
        let args = args
            .iter()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>();
        for (index, arg) in args.iter().enumerate() {
            let path = format!("args[{index}]");
            findings.extend(scan_soft_line(&rules, arg, &path, 1));
            if !secret_option_name(arg) {
                continue;
            }
            if let Some((_, value)) = arg.split_once('=') {
                if !value.is_empty() && !is_placeholder_value(value) {
                    findings.push(mcp_secret_finding(&path, value));
                }
            } else if let Some(value) = args.get(index + 1) {
                if !is_placeholder_value(value) {
                    findings.push(mcp_secret_finding(&format!("args[{}]", index + 1), value));
                }
            }
        }
    }
    for field in ["env", "headers"] {
        if let Some(values) = server.get(field).and_then(|value| value.as_object()) {
            for (name, value) in values {
                let Some(value) = value.as_str() else {
                    continue;
                };
                if is_placeholder_value(value) {
                    continue;
                }
                findings.extend(scan_soft_line(&rules, value, &format!("{field}.{name}"), 1));
            }
        }
    }
    if let Some(url) = server.get("url").and_then(|value| value.as_str()) {
        if scan_mcp_url(url) {
            findings.push(soft_finding(
                "mcpUrlSecret",
                "url",
                None,
                "MCP URL 疑似包含凭据或机密查询参数",
                url,
            ));
        }
    }
    findings
}

/// MCP 扫描拆分：硬规则（私钥 PEM 块，任何确认都不能放行）与软规则。
/// scan_mcp_server 只覆盖软规则；硬规则单独检测 args/env/headers/url 字符串里的私钥块。
pub(crate) fn scan_mcp_server_split(
    server: &serde_json::Value,
) -> (Vec<ScanFinding>, Vec<ScanFinding>) {
    let soft = scan_mcp_server(server);
    let mut hard = Vec::new();
    let mut check = |text: &str, path: String| {
        if contains_private_key(text.as_bytes()) {
            hard.push(ScanFinding {
                rule: "privateKey".to_string(),
                path,
                line: None,
                reason: "配置含私钥块，任何情况下都不得上传".to_string(),
                excerpt: mask_excerpt(text),
            });
        }
    };
    if let Some(args) = server.get("args").and_then(|value| value.as_array()) {
        for (index, arg) in args.iter().enumerate() {
            if let Some(arg) = arg.as_str() {
                check(arg, format!("args[{index}]"));
            }
        }
    }
    for field in ["env", "headers"] {
        if let Some(values) = server.get(field).and_then(|value| value.as_object()) {
            for (name, value) in values {
                if let Some(value) = value.as_str() {
                    check(value, format!("{field}.{name}"));
                }
            }
        }
    }
    if let Some(url) = server.get("url").and_then(|value| value.as_str()) {
        check(url, "url".to_string());
    }
    (hard, soft)
}

#[cfg(test)]
mod tests {
    use super::scan_revision_content;
    use std::fs;

    fn write_scan(files: &[(&str, &str)]) -> super::RevisionScan {
        let temp = tempfile::tempdir().unwrap();
        for (relative, content) in files {
            let path = temp.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        scan_revision_content(temp.path()).unwrap()
    }

    #[test]
    fn env_file_hard_rule_matches_real_env_files() {
        for name in [".env", ".env.production", "prod.env"] {
            let scan = write_scan(&[(name, "TOKEN=secret")]);
            assert!(
                scan.hard.iter().any(|hit| hit.rule == "envFile"),
                "{name} 应命中 envFile：{scan:?}"
            );
        }
    }

    #[test]
    fn env_file_hard_rule_allows_examples() {
        for name in [".env.example", ".env.sample", ".env.template", ".env.dist"] {
            let scan = write_scan(&[(name, "TOKEN=secret")]);
            assert!(
                !scan.hard.iter().any(|hit| hit.rule == "envFile"),
                "{name} 不应命中 envFile：{scan:?}"
            );
        }
    }

    #[test]
    fn private_key_hard_rule_matches_content_and_file_names() {
        let scan = write_scan(&[(
            "notes.txt",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nfake\n-----END OPENSSH PRIVATE KEY-----",
        )]);
        assert!(scan.hard.iter().any(|hit| hit.rule == "privateKey"));
        for name in [
            "id_rsa",
            "id_dsa",
            "id_ecdsa",
            "id_ed25519",
            "cert.p12",
            "cert.pfx",
        ] {
            let scan = write_scan(&[(name, "binary or text")]);
            assert!(
                scan.hard.iter().any(|hit| hit.rule == "privateKey"),
                "{name} 应命中 privateKey：{scan:?}"
            );
        }
    }

    #[test]
    fn binary_files_skip_content_rules_but_not_name_rules() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join("blob.bin"),
            b"abc\0-----BEGIN RSA PRIVATE KEY-----",
        )
        .unwrap();
        fs::write(temp.path().join("id_rsa"), b"abc\0binary").unwrap();
        let scan = scan_revision_content(temp.path()).unwrap();
        assert_eq!(
            scan.hard
                .iter()
                .filter(|hit| hit.rule == "privateKey")
                .count(),
            1,
            "只有 id_rsa 文件名应命中：{scan:?}"
        );
    }

    #[test]
    fn soft_rules_match_each_positive_pattern() {
        let aws = format!("AKIA{}", "A".repeat(16));
        let github = format!("ghp_{}", "a".repeat(36));
        let github_pat = format!("github_pat_{}", "a".repeat(50));
        let cases = [
            (aws.as_str(), "awsAccessKey"),
            (github.as_str(), "githubToken"),
            (github_pat.as_str(), "githubToken"),
            ("sk-ant-abcdefghijklmnopqrst", "apiKeyToken"),
            ("xoxb-abcdef123456", "apiKeyToken"),
            ("AIzaabcdefghijklmnopqrstuvwxyz123456789", "apiKeyToken"),
            (
                "Authorization: Bearer abcdef1234567890abcdef",
                "bearerToken",
            ),
            ("password: abcdef123456", "secretAssignment"),
            ("https://user:pass@example.invalid/x", "credentialUrl"),
            ("/Users/sm23fakeuser/projects/demo", "localUserPath"),
        ];
        for (content, rule) in cases {
            let scan = write_scan(&[("notes.md", content)]);
            assert!(
                scan.soft.iter().any(|hit| hit.rule == rule),
                "{content:?} 应命中 {rule}：{scan:?}"
            );
        }
    }

    #[test]
    fn soft_rule_placeholders_do_not_match() {
        for content in [
            "password: <your-password>",
            "token=${TOKEN}",
            "api_key: xxx",
            "/Users/<name>/",
            "/Users/Shared/",
        ] {
            let scan = write_scan(&[("notes.md", content)]);
            assert!(scan.soft.is_empty(), "{content:?} 不应命中软规则：{scan:?}");
        }
    }

    #[test]
    fn excerpt_masks_all_but_first_four_characters() {
        let token = format!("ghp_{}", "a".repeat(36));
        let scan = write_scan(&[("notes.md", &format!("token: {token}"))]);
        let hit = scan
            .soft
            .iter()
            .find(|hit| hit.rule == "githubToken")
            .expect("githubToken finding");
        assert!(!hit.excerpt.contains(&token));
        assert!(hit.excerpt.starts_with("ghp_…(共 "));
    }

    #[test]
    fn mcp_args_flag_literal_secret_values_but_not_placeholders() {
        let flagged = serde_json::json!({"args":["--api-key","abcdef123456"]});
        assert!(super::scan_mcp_server(&flagged)
            .iter()
            .any(|hit| hit.rule == "mcpArgSecret"));
        let placeholder = serde_json::json!({"args":["--api-key","<secret:args[1]>"]});
        assert!(!super::scan_mcp_server(&placeholder)
            .iter()
            .any(|hit| hit.rule == "mcpArgSecret"));
        let equals = serde_json::json!({"args":["--token=abcdef123456"]});
        assert!(super::scan_mcp_server(&equals)
            .iter()
            .any(|hit| hit.rule == "mcpArgSecret"));
    }

    #[test]
    fn mcp_env_headers_and_url_rules() {
        let server = serde_json::json!({
            "env": {
                "SAFE": "<secret:env>",
                "GH": format!("ghp_{}", "a".repeat(36)),
            },
            "headers": {"AUTH": "Bearer abcdef1234567890abcdef"},
        });
        let findings = super::scan_mcp_server(&server);
        assert!(findings
            .iter()
            .any(|hit| hit.path == "env.GH" && hit.rule == "githubToken"));
        assert!(findings
            .iter()
            .any(|hit| hit.path == "headers.AUTH" && hit.rule == "bearerToken"));
        assert!(!findings.iter().any(|hit| hit.path == "env.SAFE"));

        let query = serde_json::json!({"url":"https://example.invalid/mcp?token=abc"});
        assert!(super::scan_mcp_server(&query)
            .iter()
            .any(|hit| hit.rule == "mcpUrlSecret"));
        let userinfo = serde_json::json!({"url":"https://user:pass@example.invalid/mcp"});
        assert!(super::scan_mcp_server(&userinfo)
            .iter()
            .any(|hit| hit.rule == "mcpUrlSecret"));
    }
}
