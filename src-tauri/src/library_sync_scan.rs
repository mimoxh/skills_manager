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

/// 扫描修订 content 下的普通文件。文件名规则不受二进制探测影响；
/// 内容规则只扫描不超过 1 MiB 且前 8 KiB 无 NUL 的文件。
pub(crate) fn scan_revision_content(content: &Path) -> AppResult<RevisionScan> {
    let mut files = Vec::new();
    for entry in WalkDir::new(content).follow_links(false) {
        let entry = entry.map_err(|error| AppError::Message(error.to_string()))?;
        if entry.file_type().is_file() {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();

    let mut scan = RevisionScan::default();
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
    }
    Ok(scan)
}

#[cfg(test)]
mod tests {
    use super::scan_revision_content;

    fn write_scan(files: &[(&str, &str)]) -> super::RevisionScan {
        let temp = tempfile::tempdir().unwrap();
        for (relative, content) in files {
            let path = temp.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        scan_revision_content(temp.path()).unwrap()
    }

    use std::fs;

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
}
