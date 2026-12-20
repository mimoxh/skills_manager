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
            ".agents",
            ".config",
            ".opencode.json",
        ] {
            locations.push(home.join(name));
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        locations.push(local.join("skill-sync-manager"));
        locations.push(local.join("Claude-3p"));
        locations.push(local.join("opencode"));
    }
    if let Some(config) = dirs::config_dir() {
        for name in ["Claude", "CherryStudio", "Trae"] {
            locations.push(config.join(name));
        }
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
    for agent_type in [
        AgentType::Codex,
        AgentType::Claude,
        AgentType::ClaudeCode,
        AgentType::Cursor,
        AgentType::Trae,
        AgentType::OpenCode,
        AgentType::CherryStudio,
    ] {
        if let Some(path) = crate::adapter::default_skills_path(&agent_type) {
            paths.push((format!("{} 技能目录", agent_type.as_str()), Some(path)));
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

fn ensure_contained(root: &Path) -> AppResult<()> {
    let escaped: Vec<String> = host_paths()
        .into_iter()
        .filter(|(_, path)| !path.as_deref().is_some_and(|p| is_within(p, root)))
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
    for (name, path) in vars {
        fs::create_dir_all(&path)?;
        std::env::set_var(name, path);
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
    fs::remove_dir_all(root)?;
    Ok(())
}

/// 已保存的 Harness 路径（技能目录与适配器配置中的路径）也必须在隔离根目录内，
/// 防止把真实状态文件复制进隔离环境后误写真实目录。
pub fn ensure_saved_agents_contained(agents: &[crate::models::AgentProfile]) -> AppResult<()> {
    let Some(root) = root() else {
        return Ok(());
    };
    let mut escaped = Vec::new();
    for agent in agents {
        let mut candidates = vec![("技能目录", agent.skills_path.clone())];
        if let Some(serde_json::Value::Object(config)) = &agent.adapter_config {
            for (key, value) in config {
                if let Some(text) = value.as_str() {
                    if key.to_lowercase().contains("path") || key.to_lowercase().contains("root") {
                        candidates.push((key.as_str(), text.to_string()));
                    }
                }
            }
        }
        for (label, raw) in candidates {
            if raw.trim().is_empty() {
                continue;
            }
            let path = PathBuf::from(crate::util::expand_user_path(&raw));
            if !path.is_absolute() || !is_within(&path, &root) {
                escaped.push(format!(
                    "{}（{}）{label}：{}",
                    agent.name,
                    agent.id,
                    path.display()
                ));
            }
        }
    }
    if escaped.is_empty() {
        return Ok(());
    }
    Err(refuse(format!(
        "已保存的 Harness 路径越出隔离根目录 {}：\n  {}",
        root.display(),
        escaped.join("\n  ")
    )))
}

/// 桌面 WebView 的数据目录。正式运行返回 `None` 沿用框架默认位置；
/// 隔离时显式放进隔离数据目录，因为框架默认位置走系统已知文件夹，不受环境变量影响。
pub fn webview_data_dir() -> Option<PathBuf> {
    root().map(|root| root.join("data").join("webview"))
}
