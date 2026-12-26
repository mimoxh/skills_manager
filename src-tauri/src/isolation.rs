//! 隔离运行：设置 `SKILLS_MANAGER_ISOLATION_ROOT` 后，桌面、CLI、MCP 的宿主路径全部落在该目录内。
//!
//! 布局：`home/` 充当用户主目录（平台惯用的应用数据子目录也在其中），`data/` 为数据目录，
//! `hub/` 为技能中枢，`tmp/` 为临时目录，`secrets/` 为机密存储。
//! 未设置该变量时所有函数返回与正式运行相同的位置。

use crate::error::{AppError, AppResult};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

pub const ISOLATION_ROOT_ENV: &str = "SKILLS_MANAGER_ISOLATION_ROOT";

/// 当前进程的隔离根目录。变量存在且非空即视为隔离模式。
pub fn root() -> Option<PathBuf> {
    std::env::var_os(ISOLATION_ROOT_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub fn is_active() -> bool {
    root().is_some()
}

/// debug 构建在账户真实主目录启动时的拒绝原因；release 构建与显式隔离/放行不受影响。
#[cfg(debug_assertions)]
pub fn debug_real_home_refusal() -> Option<String> {
    if root().is_some() {
        return None;
    }
    if std::env::var("SKILLS_MANAGER_DEV_ALLOW_REAL_HOME").as_deref() == Ok("1") {
        return None;
    }
    let real_home = debug_account_home_dir()?;
    let effective_home = debug_effective_home_dir(&real_home);
    if comparable_home_path(&effective_home) != comparable_home_path(&real_home) {
        return None;
    }
    Some(format!(
        "debug 构建不得在账户真实主目录 {} 中运行；请改用隔离脚本（设置 SKILLS_MANAGER_ISOLATION_ROOT，或把 HOME 等指向 mktemp 临时目录），或显式设置 SKILLS_MANAGER_DEV_ALLOW_REAL_HOME=1",
        real_home.display()
    ))
}

#[cfg(debug_assertions)]
fn comparable_home_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(all(debug_assertions, unix))]
fn debug_account_home_dir() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("SKILLS_MANAGER_DEV_TEST_REAL_HOME").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    unix_account_home_dir()
}

#[cfg(all(debug_assertions, unix))]
fn debug_effective_home_dir(real_home: &Path) -> PathBuf {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| real_home.to_path_buf())
}

#[cfg(all(debug_assertions, unix))]
fn unix_account_home_dir() -> Option<PathBuf> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};

    unsafe {
        let mut passwd: libc::passwd = std::mem::zeroed();
        let mut result = std::ptr::null_mut();
        let mut size = libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX);
        if size < 1024 {
            size = 1024;
        }
        for _ in 0..8 {
            let mut buffer = vec![0u8; size as usize];
            let status = libc::getpwuid_r(
                libc::getuid(),
                &mut passwd,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            );
            if status == libc::ERANGE {
                size *= 2;
                continue;
            }
            if status != 0 || result.is_null() || passwd.pw_dir.is_null() {
                return None;
            }
            let bytes = CStr::from_ptr(passwd.pw_dir).to_bytes();
            return Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)));
        }
        None
    }
}

#[cfg(all(debug_assertions, windows))]
fn debug_account_home_dir() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("SKILLS_MANAGER_DEV_TEST_REAL_HOME").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    dirs::home_dir()
}

#[cfg(all(debug_assertions, windows))]
fn debug_effective_home_dir(real_home: &Path) -> PathBuf {
    let _ = real_home;
    dirs::home_dir().unwrap_or_else(|| real_home.to_path_buf())
}

/// 用户主目录。
pub fn home_dir() -> Option<PathBuf> {
    match root() {
        Some(root) => Some(root.join("home")),
        None => dirs::home_dir(),
    }
}

/// 应用数据目录的默认位置。
pub fn default_data_dir() -> PathBuf {
    match root() {
        Some(root) => root.join("data"),
        None => dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("skill-sync-manager"),
    }
}

/// 技能中枢：正式运行时在程序旁，隔离时在隔离根目录内。
pub fn hub_dir() -> std::io::Result<PathBuf> {
    if let Some(root) = root() {
        return Ok(root.join("hub"));
    }
    let exe = std::env::current_exe()?;
    let parent = exe
        .parent()
        .ok_or_else(|| std::io::Error::other("无法定位程序所在目录"))?;
    Ok(parent.join("skills"))
}

/// 隔离时按平台惯例放在隔离用户目录中的子目录；`None` 表示该平台没有这个位置。
fn isolated_home_subdir(windows: &[&str], macos: &[&str], other: &[&str]) -> Option<PathBuf> {
    let parts = if cfg!(windows) {
        windows
    } else if cfg!(target_os = "macos") {
        macos
    } else {
        other
    };
    if parts.is_empty() {
        return None;
    }
    let mut path = home_dir()?;
    path.extend(parts);
    Some(path)
}

/// Windows 的 `%APPDATA%`（漫游应用数据）。
pub fn roaming_app_data() -> Option<PathBuf> {
    if root().is_some() {
        return isolated_home_subdir(&["AppData", "Roaming"], &[], &[]);
    }
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// Windows 的 `%LOCALAPPDATA%`（本地应用数据）。
pub fn local_app_data() -> Option<PathBuf> {
    if root().is_some() {
        return isolated_home_subdir(&["AppData", "Local"], &[], &[]);
    }
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

/// 平台配置目录（与 `dirs::config_dir` 同义）。
pub fn config_dir() -> Option<PathBuf> {
    if root().is_some() {
        return isolated_home_subdir(
            &["AppData", "Roaming"],
            &["Library", "Application Support"],
            &[".config"],
        );
    }
    dirs::config_dir()
}

/// 非空的 `XDG_CONFIG_HOME`；隔离时不采用宿主值，调用方回退到隔离用户目录下的 `.config`。
pub fn xdg_config_home() -> Option<PathBuf> {
    if root().is_some() {
        return None;
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 工具自己的目录变量（如 `CODEX_HOME`）；只认绝对路径，隔离时不采用宿主值。
pub fn tool_home(variable: &str) -> Option<PathBuf> {
    if root().is_some() {
        return None;
    }
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// 隔离根目录中的标记文件；只有带标记的目录才会被复用或清理。
pub const MARKER_FILE: &str = ".skills-manager-isolation";

const SUBDIRS: [&str; 5] = ["home", "data", "hub", "tmp", "secrets"];

fn refuse(reason: String) -> AppError {
    AppError::Message(format!("隔离运行被拒绝：{reason}"))
}

/// 用于比较的路径键：Windows 不区分大小写，统一分隔符。
fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/').to_string();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn is_within(path: &Path, base: &Path) -> bool {
    // 上级跳转会让字面前缀失真，一律视为越界。
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let (path, base) = (path_key(path), path_key(base));
    path == base || path.starts_with(&format!("{base}/"))
}

/// 真实用户数据所在的位置（不受隔离影响）。隔离根目录不得包含真实用户目录，也不得位于这些位置内。
fn real_user_locations() -> Vec<PathBuf> {
    let mut locations = Vec::new();
    if let Some(home) = dirs::home_dir() {
        for name in [
            ".codex",
            ".claude",
            ".claude.json",
            ".cursor",
            ".trae",
            ".trae-cn",
            ".agents",
            ".config",
            ".opencode.json",
            ".gemini",
            ".qoder",
            ".qoder-cn",
            ".dsh",
            ".orca",
            ".hermes",
            ".kiro",
        ] {
            locations.push(home.join(name));
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        locations.push(local.join("skill-sync-manager"));
        locations.push(local.join("Claude-3p"));
        locations.push(local.join("opencode"));
        locations.push(local.join("hermes"));
    }
    if let Some(config) = dirs::config_dir() {
        for name in [
            "Claude",
            "CherryStudio",
            "Trae",
            "devin",
            "cognition",
            "Xiaomi MiMo",
            "hermes-studio",
            "kirocrew-desktop",
        ] {
            locations.push(config.join(name));
        }
    }
    for variable in [
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "DSH_HOME",
        "DSH_AGENTS_HOME",
    ] {
        locations.extend(
            std::env::var_os(variable)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
        );
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        locations.push(exe_dir.join("skills"));
    }
    locations
}

/// 校验隔离根目录：必须是绝对路径、不含上级跳转、不与真实用户数据重叠。只做路径比较。
pub fn validate_root(root: &Path) -> AppResult<()> {
    if root.as_os_str().is_empty() {
        return Err(refuse("隔离根目录为空".into()));
    }
    if !root.is_absolute() {
        return Err(refuse(format!(
            "隔离根目录必须是绝对路径：{}",
            root.display()
        )));
    }
    if root.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(refuse(format!(
            "隔离根目录不得包含上级跳转：{}",
            root.display()
        )));
    }
    if root.parent().is_none() {
        return Err(refuse(format!(
            "隔离根目录不得是磁盘根目录：{}",
            root.display()
        )));
    }
    // 根目录本身是联接或符号链接时，实际读写位置不受字面路径约束。
    if fs::symlink_metadata(root).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(refuse(format!(
            "隔离根目录本身是链接，实际位置无法保证隔离：{}",
            root.display()
        )));
    }
    if let Some(home) = dirs::home_dir() {
        if is_within(&home, root) {
            return Err(refuse(format!(
                "隔离根目录 {} 与真实用户目录 {} 重叠",
                root.display(),
                home.display()
            )));
        }
    }
    if let Some(location) = real_user_locations()
        .into_iter()
        .find(|loc| is_within(root, loc))
    {
        return Err(refuse(format!(
            "隔离根目录 {} 位于真实用户数据 {} 内",
            root.display(),
            location.display()
        )));
    }
    Ok(())
}

/// 隔离实例会读写的全部宿主位置（只做路径解析）。
pub fn host_paths() -> Vec<(String, Option<PathBuf>)> {
    use crate::mcp_adapter::McpAdapter;
    use crate::models::{AgentProfile, AgentType};

    let mut paths: Vec<(String, Option<PathBuf>)> = vec![
        (
            "数据目录".into(),
            Some(crate::store::resolve_data_dir_from(std::env::var_os(
                "SKILLS_MANAGER_DATA_DIR",
            ))),
        ),
        ("技能中枢".into(), hub_dir().ok()),
        ("用户主目录".into(), home_dir()),
        ("技能锁".into(), crate::skill_scan::skill_lock_path()),
    ];
    // 同一目录可能有几个工具读，这里只为做越界检查，逐个列出即可。
    for location in crate::harness::current_preset_locations() {
        for root in location.read_roots {
            paths.push((
                format!("{} 技能目录", location.agent_type.as_str()),
                Some(root.path),
            ));
        }
    }
    let mcp: [(&dyn McpAdapter, AgentType); 4] = [
        (&crate::mcp_claude::ClaudeMcpAdapter, AgentType::ClaudeCode),
        (&crate::mcp_codex::CodexMcpAdapter, AgentType::Codex),
        (
            &crate::mcp_opencode::OpenCodeMcpAdapter,
            AgentType::OpenCode,
        ),
        (&crate::mcp_trae::TraeMcpAdapter, AgentType::Trae),
    ];
    for (adapter, agent_type) in mcp {
        let profile = AgentProfile {
            id: String::new(),
            name: String::new(),
            agent_type: agent_type.clone(),
            skills_path: String::new(),
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: false,
        };
        paths.push((
            format!("{} MCP 配置", agent_type.as_str()),
            adapter.config_path(&profile).ok(),
        ));
    }
    paths
}

/// 字面在根目录内，且经联接、符号链接解析后仍在根目录内。
/// 取路径上最深的已存在祖先解析真实位置；根目录尚不存在时其中不可能有链接。
fn contains(root: &Path, path: &Path) -> bool {
    if !is_within(path, root) {
        return false;
    }
    let Ok(real_root) = fs::canonicalize(root) else {
        return true;
    };
    let existing = path.ancestors().find(|p| fs::symlink_metadata(p).is_ok());
    match existing.map(fs::canonicalize) {
        Some(Ok(real)) => real.starts_with(&real_root),
        // 断开的链接等无法解析的情况按越界处理。
        Some(Err(_)) => false,
        None => true,
    }
}

fn ensure_contained(root: &Path) -> AppResult<()> {
    let escaped: Vec<String> = host_paths()
        .into_iter()
        .filter(|(_, path)| !path.as_deref().is_some_and(|p| contains(root, p)))
        .map(|(label, path)| match path {
            Some(path) => format!("{label}：{}", path.display()),
            None => format!("{label}：无法解析"),
        })
        .collect();
    if escaped.is_empty() {
        return Ok(());
    }
    Err(refuse(format!(
        "以下路径越出隔离根目录 {}：\n  {}",
        root.display(),
        escaped.join("\n  ")
    )))
}

/// 启动时进入隔离模式：校验根目录与全部宿主路径，通过后才创建目录，并让子进程继承隔离环境。
/// 未设置隔离变量时返回 `Ok(None)`；任何校验失败都在写入文件前返回错误。
pub fn enter_from_env() -> AppResult<Option<PathBuf>> {
    let Some(raw) = std::env::var_os(ISOLATION_ROOT_ENV) else {
        return Ok(None);
    };
    let root = PathBuf::from(raw);
    validate_root(&root)?;
    let has_marker = root.join(MARKER_FILE).is_file();
    let non_empty = fs::read_dir(&root)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false);
    if non_empty && !has_marker {
        return Err(refuse(format!(
            "{} 已存在内容但没有隔离标记 {MARKER_FILE}",
            root.display()
        )));
    }
    ensure_contained(&root)?;

    fs::create_dir_all(&root)?;
    if !has_marker {
        fs::write(root.join(MARKER_FILE), "Skills Manager isolation root\n")?;
    }
    for dir in SUBDIRS {
        fs::create_dir_all(root.join(dir))?;
    }
    propagate_env(&root)?;
    Ok(Some(root))
}

/// 让 git、真实 Harness 等子进程也只看到隔离用户目录与隔离临时目录。
fn propagate_env(root: &Path) -> AppResult<()> {
    let home = root.join("home");
    let tmp = root.join("tmp");
    let mut vars: Vec<(&str, PathBuf)> = vec![
        ("HOME", home.clone()),
        ("USERPROFILE", home.clone()),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("XDG_DATA_HOME", home.join(".local").join("share")),
        ("XDG_CACHE_HOME", home.join(".cache")),
        ("TEMP", tmp.clone()),
        ("TMP", tmp.clone()),
        ("TMPDIR", tmp),
    ];
    if let Some(path) = roaming_app_data() {
        vars.push(("APPDATA", path));
    }
    if let Some(path) = local_app_data() {
        vars.push(("LOCALAPPDATA", path));
    }
    // WebView2 运行时以此变量覆盖应用传入的用户数据目录：即使某个窗口漏设数据目录，也只写进隔离根目录。
    if let Some(path) = webview_data_dir() {
        vars.push(("WEBVIEW2_USER_DATA_FOLDER", path));
    }
    for (name, path) in vars {
        fs::create_dir_all(&path)?;
        std::env::set_var(name, path);
    }
    // git 子进程只读隔离用户目录中的配置：跳过系统配置（macOS 命令行工具在其中启用 osxkeychain，
    // Git for Windows 启用凭据管理器），忽略宿主指定的全局配置与环境配置，避免经凭据助手读写系统钥匙串。
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    std::env::set_var("GIT_CONFIG_GLOBAL", home.join(".gitconfig"));
    for name in [
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
    ] {
        std::env::remove_var(name);
    }
    Ok(())
}

/// 删除带隔离标记的根目录；没有标记或与真实用户数据重叠时拒绝。
pub fn clean(root: &Path) -> AppResult<()> {
    validate_root(root)?;
    if !root.join(MARKER_FILE).is_file() {
        return Err(refuse(format!(
            "{} 没有隔离标记 {MARKER_FILE}，不予清理",
            root.display()
        )));
    }
    crate::revision_guard::remove_tree(root)?;
    Ok(())
}

/// 状态文件中保存的路径（Harness 目录、适配器配置、discovery 等）也必须在隔离根目录内，
/// 防止把真实状态文件复制进隔离环境后读写真实目录。`saved` 为（说明，原始路径）。
pub fn ensure_saved_paths_contained(saved: &[(String, String)]) -> AppResult<()> {
    let Some(root) = root() else {
        return Ok(());
    };
    let escaped: Vec<String> = saved
        .iter()
        .filter(|(_, raw)| !raw.trim().is_empty())
        .filter_map(|(label, raw)| {
            let path = PathBuf::from(crate::util::expand_user_path(raw));
            (!path.is_absolute() || !contains(&root, &path))
                .then(|| format!("{label}：{}", path.display()))
        })
        .collect();
    if escaped.is_empty() {
        return Ok(());
    }
    Err(refuse(format!(
        "状态文件中保存的路径越出隔离根目录 {}：\n  {}",
        root.display(),
        escaped.join("\n  ")
    )))
}

/// 桌面 WebView 的数据目录。正式运行返回 `None` 沿用框架默认位置；
/// 隔离时显式放进隔离数据目录，因为框架默认位置走系统已知文件夹，不受环境变量影响。
pub fn webview_data_dir() -> Option<PathBuf> {
    root().map(|root| root.join("data").join("webview"))
}

/// 桌面能否以隔离模式运行（`os` 取 `std::env::consts::OS`）。只有能把 WebView 数据目录放进
/// 隔离根目录的平台才允许；其余平台无法保证隔离，必须拒绝。
pub fn desktop_isolation_support(os: &str) -> AppResult<()> {
    match os {
        "windows" => Ok(()),
        "macos" => Err(refuse(
            "macOS 的 WKWebView 不支持指定数据目录，框架提供的数据存储仍位于真实用户资料库下，\
             无法保证桌面隔离；CLI 与 stdio MCP 仍可隔离运行"
                .into(),
        )),
        other => Err(refuse(format!(
            "{other} 上的桌面 WebView 隔离尚未验证，无法保证隔离；CLI 与 stdio MCP 仍可隔离运行"
        ))),
    }
}
