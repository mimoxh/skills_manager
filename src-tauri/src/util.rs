use crate::{
    error::{AppError, AppResult},
    models::{CatalogFilters, CatalogSearchResult, CatalogSkill},
};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    collections::HashSet,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    process::Command,
    time::SystemTime,
};

/// 展开路径前缀中的 `~` 为用户主目录；其余情况仅去除首尾空格。
pub(crate) fn expand_user_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Some(home) = crate::isolation::home_dir() {
            let rest = trimmed[1..].trim_start_matches(['/', '\\']);
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    trimmed.to_string()
}

/// 程序所在目录中的统一 Skills 仓库。
pub fn program_skills_path() -> AppResult<PathBuf> {
    Ok(crate::isolation::hub_dir()?)
}

pub fn is_legacy_universal_skills_path(path: &str) -> bool {
    let normalized = path.trim().replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    trimmed.ends_with("/.agents/skills") || trimmed == ".agents/skills"
}

/// 判断路径是否指向程序目录中的 Skills 中枢。
pub fn is_universal_skills_path(path: &str) -> bool {
    let Ok(hub) = program_skills_path() else { return false; };
    let candidate = Path::new(path.trim());
    match (std::fs::canonicalize(candidate), std::fs::canonicalize(&hub)) {
        (Ok(candidate), Ok(hub)) => candidate == hub,
        _ => candidate == hub,
    }
}

/// 仅程序中枢本身直接读取中枢目录；旧版保存的兼容标记不再影响覆盖判定。
pub fn effective_supports_universal(agent_type_is_universal: bool, skills_path: &str, _flagged: bool) -> bool {
    agent_type_is_universal || is_universal_skills_path(skills_path)
}

/// 是否是 Windows 写法的绝对路径：盘符加分隔符，或双反斜杠开头。
/// `Path` 只认当前系统的写法，macOS/Linux 会把它们当成普通文件名，所以按文本判断。
/// `a:b.txt`、`\x` 这类 macOS/Linux 上的合法文件名不算。
fn is_windows_absolute(raw: &str) -> bool {
    raw.starts_with("\\\\")
        || matches!(raw.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

/// 路径段是否带盘符：Windows 上 `push` 这样的段会丢掉前面的路径。macOS/Linux 上恒为否。
fn has_drive_prefix(name: &OsStr) -> bool {
    matches!(
        Path::new(name).components().next(),
        Some(Component::Prefix(_))
    )
}

/// 校验相对路径不含目录穿越与绝对路径，防止文件操作逃逸出预期目录。
pub fn safe_relative_path(relative_path: &str) -> AppResult<PathBuf> {
    let path = Path::new(relative_path);
    if path.is_absolute() || is_windows_absolute(relative_path) {
        return Err(AppError::Message(format!(
            "路径必须是相对路径: {}",
            relative_path
        )));
    }

    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(value) if !has_drive_prefix(value) => safe.push(value),
            _ => return Err(AppError::Message(format!("路径不安全: {}", relative_path))),
        }
    }

    if safe.as_os_str().is_empty() {
        return Err(AppError::Message("路径不能为空".to_string()));
    }
    Ok(safe)
}

/// 写入前检查整批文件名：Windows 会把 `a:b` 写进 `a` 的备用数据流，目录里只剩空文件，
/// 所以有一个就整批拒绝。macOS/Linux 上冒号合法，恒为通过。
pub(crate) fn reject_unstorable_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> AppResult<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    let mut bad: Vec<&str> = names
        .into_iter()
        .filter(|name| name.contains(':'))
        .collect();
    if bad.is_empty() {
        return Ok(());
    }
    bad.sort_unstable();
    let more = if bad.len() > 5 {
        format!(" 等 {} 个", bad.len())
    } else {
        String::new()
    };
    bad.truncate(5);
    Err(AppError::UnstorableName(format!(
        "Windows 存不下带冒号的文件名：{}{more}；未写入任何内容，来源未改动，请在来源处改名后重试",
        bad.join("、")
    )))
}

/// 将任意字符串转换为安全的目录名：保留字母数字（含 CJK 等 Unicode）与 _ -，其余替换为 -，并截断长度；
/// 避免中文名被全部映射成 ---- 导致不同技能的备份路径互相冲突。
pub(crate) fn safe_label(label: &str) -> String {
    let value = label
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '-'
            }
        })
        .take(80)
        .collect::<String>();
    if value.is_empty() {
        "import".to_string()
    } else {
        value
    }
}

/// 规范化技能/目录标题为小写，用作分组 key。
pub(crate) fn normalize_title(title: &str) -> String {
    title.trim().to_lowercase()
}

/// Sanitize a raw zip entry path for safe extraction.
/// Returns None if the path is unsafe (absolute, contains traversal, or empty).
pub(crate) fn sanitize_zip_path(raw: &str) -> Option<PathBuf> {
    if is_windows_absolute(raw) {
        return None;
    }
    let path = Path::new(raw);
    let mut safe = PathBuf::new();
    let mut depth = 0i32;

    for component in path.components() {
        match component {
            Component::Normal(name) if !has_drive_prefix(name) => {
                let s = name.to_string_lossy();
                // Reject null bytes
                if s.contains('\0') {
                    return None;
                }
                safe.push(name);
                depth += 1;
            }
            Component::ParentDir => {
                // Allow ../ only if we have depth to spare
                depth -= 1;
                if depth < 0 {
                    return None;
                }
                safe.pop();
            }
            Component::CurDir => {
                // Skip ./ components
            }
            _ => {
                // Reject absolute paths, drive letters, etc.
                return None;
            }
        }
    }

    if safe.as_os_str().is_empty() {
        return None;
    }
    Some(safe)
}

/// 创建无控制台窗口的 Command（Windows 适用）。
pub(crate) fn command_no_window(program: &str) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// 将 SystemTime 转换为 RFC3339 字符串。
pub(crate) fn system_time_to_rfc3339(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339()
}

// ---- Catalog 搜索辅助函数（从 service.rs 搬入）----

pub(crate) fn catalog_matches_query(skill: &CatalogSkill, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let fields = [
        skill.name.as_str(),
        skill.description.as_deref().unwrap_or(""),
        skill.source_name.as_str(),
        skill.relative_path.as_str(),
    ];
    fields
        .iter()
        .any(|field| field.to_ascii_lowercase().contains(query))
        || skill
            .tags
            .iter()
            .any(|tag| tag.to_ascii_lowercase().contains(query))
}

pub(crate) fn page_catalog_skills(
    skills: Vec<CatalogSkill>,
    page: Option<usize>,
    page_size: Option<usize>,
) -> CatalogSearchResult {
    let total = skills.len();
    let page = page.unwrap_or(1).max(1);
    let page_size = match page_size {
        Some(usize::MAX) => usize::MAX,
        Some(value) => value.clamp(1, 500),
        None => 100,
    };
    let start = page.saturating_sub(1).saturating_mul(page_size);
    let items = skills
        .into_iter()
        .skip(start)
        .take(page_size)
        .collect::<Vec<_>>();
    let has_more = start.saturating_add(items.len()) < total;

    CatalogSearchResult {
        items,
        total,
        page,
        page_size,
        has_more,
    }
}

pub(crate) fn catalog_matches_filters(skill: &CatalogSkill, filters: &CatalogFilters) -> bool {
    if !filters.source_ids.is_empty() && !filters.source_ids.contains(&skill.source_id) {
        return false;
    }
    if !filters.agent_types.is_empty()
        && !filters.agent_types.iter().any(|agent| {
            skill
                .supported_agents
                .iter()
                .any(|supported| supported.eq_ignore_ascii_case(agent))
        })
    {
        return false;
    }
    if !filters.install_statuses.is_empty()
        && !filters.install_statuses.contains(&skill.install_status)
    {
        return false;
    }
    if let Some(has_data) = filters.has_download_data {
        let skill_has_data = skill.download_count.is_some() || skill.install_count.is_some();
        if skill_has_data != has_data {
            return false;
        }
    }
    if !filters.content_capabilities.is_empty() {
        for capability in &filters.content_capabilities {
            let matches = match capability.as_str() {
                "scripts" => skill.has_scripts,
                "references" => skill.has_references,
                "assets" => skill.has_assets,
                "skillMdOnly" => {
                    skill.has_skill_md
                        && !skill.has_scripts
                        && !skill.has_references
                        && !skill.has_assets
                }
                _ => true,
            };
            if !matches {
                return false;
            }
        }
    }
    if let Some(days) = filters.time_window_days {
        let Some(updated_at) = &skill.updated_at else {
            return false;
        };
        let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(updated_at) else {
            return false;
        };
        let cutoff = chrono::Utc::now() - chrono::Duration::days(days);
        if parsed.with_timezone(&chrono::Utc) < cutoff {
            return false;
        }
    }
    true
}

pub(crate) fn catalog_skill_is_installed(
    skill: &CatalogSkill,
    installed_titles: &HashSet<String>,
    installed_slugs: &HashSet<String>,
) -> bool {
    if skill.source_id == "clawhub" {
        return clawhub_skill_slug(skill)
            .map(|slug| installed_slugs.contains(&normalize_title(&slug)))
            .unwrap_or_else(|| installed_titles.contains(&normalize_title(&skill.name)));
    }
    installed_titles.contains(&normalize_title(&skill.name))
}

fn clawhub_skill_slug(skill: &CatalogSkill) -> Option<String> {
    skill
        .source_path
        .strip_prefix("clawhub://")
        .filter(|value| !value.trim().is_empty())
        .map(ToString::to_string)
        .or_else(|| (!skill.relative_path.trim().is_empty()).then(|| skill.relative_path.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_relative_path_rejects_unsafe_paths() {
        // 绝对路径（含 Windows 盘符与 POSIX 根）应被拒绝
        for bad in ["C:\\x", "C:/x", "/etc/passwd", "\\\\server\\share"] {
            assert!(safe_relative_path(bad).is_err(), "should reject: {bad}");
        }
        // 空路径 / 仅 . / .. 应被拒绝
        for bad in ["", ".", "..", "a/../b", "./../b"] {
            assert!(safe_relative_path(bad).is_err(), "should reject: {bad}");
        }
        // 合法相对路径应通过（含 CJK 目录名）
        for ok in ["a", "a/b/c.txt", "中文/技能/子目录"] {
            assert!(safe_relative_path(ok).is_ok(), "should accept: {ok}");
        }
    }

    /// 判断不依赖当前系统，三个平台结果相同。
    #[test]
    fn windows_absolute_paths_are_recognized_on_every_platform() {
        for path in ["C:\\x", "C:/x", "z:/", "\\\\server\\share", "\\\\?\\C:\\x"] {
            assert!(is_windows_absolute(path), "应识别为绝对路径：{path}");
        }
        let names = [
            "a:b.txt", "C:", "C:x", "\\x", "a\\b", "a/C:/x", "1:/x", "中:/x", "a/b", "",
        ];
        for path in names {
            assert!(!is_windows_absolute(path), "不应识别为绝对路径：{path}");
        }
        // macOS/Linux 上合法的文件名仍可导入。
        #[cfg(unix)]
        for path in names.into_iter().filter(|path| !path.is_empty()) {
            assert!(safe_relative_path(path).is_ok(), "应接受：{path}");
            assert!(sanitize_zip_path(path).is_some(), "应接受：{path}");
        }
    }

    /// `PathBuf::push` 遇到盘符会丢掉前面的路径，拼接后就到了目标目录之外。
    #[cfg(windows)]
    #[test]
    fn drive_letters_inside_a_path_cannot_replace_the_base_directory() {
        for path in ["a/C:/x", "a\\C:\\x", "a/C:x", "a/b/z:"] {
            let safe = safe_relative_path(path);
            assert!(safe.is_err(), "应拒绝 {path}：{safe:?}");
            let safe = sanitize_zip_path(path);
            assert!(safe.is_none(), "应拒绝 {path}：{safe:?}");
        }
    }

    #[test]
    fn sanitize_zip_path_blocks_traversal_and_absolute() {
        assert!(sanitize_zip_path("../escape").is_none());
        assert!(sanitize_zip_path("a/../../escape").is_none());
        assert!(sanitize_zip_path("/etc/passwd").is_none());
        assert!(sanitize_zip_path("C:\\x").is_none());
        assert!(sanitize_zip_path("a/b\0c").is_none());
        let result = sanitize_zip_path("dir/file.txt");
        assert!(result.is_some());
        assert_eq!(result.unwrap(), Path::new("dir/file.txt"));
    }

    #[test]
    fn expand_user_path_expands_leading_tilde() {
        if let Some(home) = dirs::home_dir() {
            let expanded = expand_user_path("~/.opencode/skills");
            assert!(Path::new(&expanded).starts_with(&home));
        }
        assert_eq!(expand_user_path("C:\\x\\skills"), "C:\\x\\skills");
        assert_eq!(expand_user_path("  D:\\y  "), "D:\\y");
    }

    #[test]
    fn safe_label_preserves_cjk_and_truncates() {
        assert_eq!(safe_label("学术论文写作流水线"), "学术论文写作流水线");
        assert_eq!(safe_label("a b!"), "a-b-");
        assert_eq!(safe_label(""), "import");
        // 超过 80 字符截断
        let long = "x".repeat(120);
        assert_eq!(safe_label(&long).len(), 80);
    }

    #[test]
    fn paginates_catalog_search_results_without_dropping_total_count() {
        let skills: Vec<CatalogSkill> = (0..15)
            .map(|i| CatalogSkill {
                id: format!("test::{i:03}"),
                name: format!("Skill {i:03}"),
                source_id: "test".to_string(),
                source_name: "Test".to_string(),
                source_icon: "test".to_string(),
                source_path: format!("test://skill-{i:03}"),
                relative_path: format!("skill-{i:03}"),
                description: None,
                tags: Vec::new(),
                supported_agents: Vec::new(),
                published_at: None,
                updated_at: None,
                download_count: None,
                install_count: None,
                has_skill_md: true,
                has_scripts: false,
                has_references: false,
                has_assets: false,
                install_status: crate::models::CatalogInstallStatus::NotInstalled,
            })
            .collect();
        // 第一页 10 条
        let page1 = page_catalog_skills(skills.clone(), Some(1), Some(10));
        assert_eq!(page1.items.len(), 10);
        assert_eq!(page1.total, 15);
        assert_eq!(page1.page, 1);
        assert!(page1.has_more);
        // 第二页 5 条
        let page2 = page_catalog_skills(skills, Some(2), Some(10));
        assert_eq!(page2.items.len(), 5);
        assert_eq!(page2.total, 15);
        assert_eq!(page2.page, 2);
        assert!(!page2.has_more);
        // 全量窗口（usize::MAX）用于安装前直查
        let all = page_catalog_skills(
            (0..3)
                .map(|i| CatalogSkill {
                    id: format!("test::{i:03}"),
                    name: format!("Skill {i:03}"),
                    source_id: "test".to_string(),
                    source_name: "Test".to_string(),
                    source_icon: "test".to_string(),
                    source_path: format!("test://skill-{i:03}"),
                    relative_path: format!("skill-{i:03}"),
                    description: None,
                    tags: Vec::new(),
                    supported_agents: Vec::new(),
                    published_at: None,
                    updated_at: None,
                    download_count: None,
                    install_count: None,
                    has_skill_md: true,
                    has_scripts: false,
                    has_references: false,
                    has_assets: false,
                    install_status: crate::models::CatalogInstallStatus::NotInstalled,
                })
                .collect(),
            Some(1),
            Some(usize::MAX),
        );
        assert_eq!(all.items.len(), 3);
    }
}
