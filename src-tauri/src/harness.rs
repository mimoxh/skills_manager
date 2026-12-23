use crate::{
    models::{AgentProfile, AgentType},
    util::effective_supports_universal,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

mod agent_type_wire {
    use crate::models::AgentType;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(agent_type: &AgentType, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(agent_type.as_str())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<AgentType, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        match value.as_str() {
            "codex" => Ok(AgentType::Codex),
            "claude" => Ok(AgentType::Claude),
            "claudeCode" => Ok(AgentType::ClaudeCode),
            "claudeCowork" => Ok(AgentType::ClaudeCowork),
            "cursor" => Ok(AgentType::Cursor),
            "trae" => Ok(AgentType::Trae),
            "opencode" => Ok(AgentType::OpenCode),
            "cherryStudio" => Ok(AgentType::CherryStudio),
            _ => Err(serde::de::Error::custom(format!(
                "未知 Harness 类型: {value}"
            ))),
        }
    }
}

/// 平台根目录；纯数据，便于在任意主机上断言 Windows/macOS 的路径规则。
pub struct PlatformRoots {
    pub home: PathBuf,
    pub roaming_app_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub app_support: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
}

pub struct PresetLocation {
    pub agent_type: AgentType,
    pub traces: Vec<PathBuf>,
    pub skills_path: Option<PathBuf>,
    pub mcp_config_path: Option<PathBuf>,
}

pub struct PresetDetection {
    pub profiles: Vec<AgentProfile>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessPreset {
    #[serde(rename = "type", with = "agent_type_wire")]
    pub agent_type: AgentType,
    pub name: String,
    pub status: HarnessStatus,
    pub in_main_list: bool,
    /// 这个预设在本机的 Harness 都已隐藏：既不在主列表，也不该出现在「添加」菜单。
    #[serde(default)]
    pub hidden: bool,
    pub agent_ids: Vec<String>,
    pub skills_path: Option<String>,
    pub mcp_config_path: Option<String>,
    /// 能否作为 MCP 写入目标；有配置文件不代表能写。
    #[serde(default)]
    pub mcp_writable: bool,
    pub message: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum HarnessStatus {
    Detected,
    Added,
    NotDetected,
    Unreadable,
}

pub const PRESET_TYPES: [AgentType; 8] = [
    AgentType::Codex,
    AgentType::Claude,
    AgentType::ClaudeCode,
    AgentType::ClaudeCowork,
    AgentType::Cursor,
    AgentType::Trae,
    AgentType::OpenCode,
    AgentType::CherryStudio,
];

/// 内置类型里有 MCP 写入适配的几种。
pub fn type_supports_mcp(agent_type: &AgentType) -> bool {
    matches!(
        agent_type,
        AgentType::Codex | AgentType::ClaudeCode | AgentType::OpenCode | AgentType::Trae
    )
}

/// 该 Harness 是否可作为 MCP 写入目标。
pub fn supports_mcp(agent: &AgentProfile) -> bool {
    type_supports_mcp(&agent.agent_type)
        || (agent.agent_type == AgentType::Custom
            && agent
                .adapter_config
                .as_ref()
                .and_then(|config| config.get("mcpFormat"))
                .and_then(|value| value.as_str())
                .and_then(crate::mcp_adapter::mcp_format_to_agent_type)
                .is_some())
}

/// CLI 与 MCP 共用的 Harness 摘要。
pub fn agent_summary(agent: &AgentProfile) -> serde_json::Value {
    let is_hub = agent.agent_type == AgentType::Universal
        || crate::util::is_universal_skills_path(&agent.skills_path);
    serde_json::json!({
        "id": agent.id,
        "name": agent.name,
        "type": agent.agent_type.as_str(),
        "skillsPath": agent.skills_path,
        "isHub": is_hub,
        "supportsUniversal": agent.supports_universal,
        "supportsMcp": supports_mcp(agent),
    })
}

/// 带 `hidden` 标记的摘要；只在调用方要求包含已隐藏的 Harness 时使用。
pub fn agent_summary_with_hidden(
    agent: &AgentProfile,
    hidden: &std::collections::HashSet<String>,
) -> serde_json::Value {
    let mut summary = agent_summary(agent);
    summary["hidden"] = hidden.contains(&agent.id).into();
    summary
}

fn appdata<'a>(os: &str, roots: &'a PlatformRoots) -> Option<&'a PathBuf> {
    if os == "windows" {
        roots.roaming_app_data.as_ref()
    } else if os == "macos" {
        roots.app_support.as_ref()
    } else {
        None
    }
}

fn localdata<'a>(os: &str, roots: &'a PlatformRoots) -> Option<&'a PathBuf> {
    if os == "windows" {
        roots.local_app_data.as_ref()
    } else if os == "macos" {
        roots.app_support.as_ref()
    } else {
        None
    }
}

/// 纯路径计算，不访问文件系统。os 取 std::env::consts::OS 的值。
pub fn preset_locations(os: &str, roots: &PlatformRoots) -> Vec<PresetLocation> {
    let home = &roots.home;
    let appdata = appdata(os, roots);
    let localdata = localdata(os, roots);
    let opencode_dir = roots
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| home.join(".config"))
        .join("opencode");

    PRESET_TYPES
        .iter()
        .map(|agent_type| {
            let (traces, skills_path, mcp_config_path) = match agent_type {
                AgentType::Codex => (
                    vec![home.join(".codex")],
                    Some(home.join(".codex").join("skills")),
                    Some(home.join(".codex").join("config.toml")),
                ),
                AgentType::Claude => (
                    appdata
                        .map(|path| vec![path.join("Claude")])
                        .unwrap_or_default(),
                    appdata.map(|path| path.join("Claude").join("skills")),
                    appdata.map(|path| path.join("Claude").join("claude_desktop_config.json")),
                ),
                AgentType::ClaudeCode => (
                    vec![home.join(".claude"), home.join(".claude.json")],
                    Some(home.join(".claude").join("skills")),
                    Some(home.join(".claude.json")),
                ),
                AgentType::ClaudeCowork => (
                    localdata
                        .map(|path| vec![path.join("Claude-3p").join("local-agent-mode-sessions")])
                        .unwrap_or_default(),
                    None,
                    None,
                ),
                AgentType::Cursor => (
                    vec![home.join(".cursor")],
                    Some(home.join(".cursor").join("skills")),
                    Some(home.join(".cursor").join("mcp.json")),
                ),
                AgentType::Trae => (
                    [
                        vec![home.join(".trae")],
                        appdata
                            .map(|path| vec![path.join("Trae")])
                            .unwrap_or_default(),
                    ]
                    .concat(),
                    Some(home.join(".trae").join("skills")),
                    appdata.map(|path| path.join("Trae").join("User").join("mcp.json")),
                ),
                AgentType::OpenCode => (
                    vec![opencode_dir.clone(), home.join(".opencode.json")],
                    Some(opencode_dir.join("skills")),
                    Some(opencode_dir.join("opencode.json")),
                ),
                AgentType::CherryStudio => (
                    appdata
                        .map(|path| vec![path.join("CherryStudio")])
                        .unwrap_or_default(),
                    appdata.map(|path| path.join("CherryStudio").join("Data").join("Skills")),
                    None,
                ),
                AgentType::Universal | AgentType::Custom => unreachable!(),
            };
            PresetLocation {
                agent_type: agent_type.clone(),
                traces,
                skills_path,
                mcp_config_path,
            }
        })
        .collect()
}

/// 当前进程的根目录；home 无法解析时 None。
pub fn current_roots() -> Option<PlatformRoots> {
    Some(PlatformRoots {
        home: crate::isolation::home_dir()?,
        roaming_app_data: crate::isolation::roaming_app_data(),
        local_app_data: crate::isolation::local_app_data(),
        app_support: if std::env::consts::OS == "macos" {
            crate::isolation::config_dir()
        } else {
            None
        },
        xdg_config_home: crate::isolation::xdg_config_home(),
    })
}

pub fn current_preset_locations() -> Vec<PresetLocation> {
    current_roots()
        .map(|roots| preset_locations(std::env::consts::OS, &roots))
        .unwrap_or_default()
}

pub fn location_for(agent_type: &AgentType) -> Option<PresetLocation> {
    current_preset_locations()
        .into_iter()
        .find(|location| &location.agent_type == agent_type)
}

fn check_trace(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_dir() {
                if let Err(error) = fs::read_dir(path) {
                    if error.kind() != ErrorKind::NotFound {
                        return Err(format!("无法读取安装痕迹 {}: {}", path.display(), error));
                    }
                }
            }
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("无法检查安装痕迹 {}: {}", path.display(), error)),
    }
}

fn check_skills_path(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => {
            if let Err(error) = fs::read_dir(path) {
                if error.kind() != ErrorKind::NotFound {
                    return Err(format!("无法读取技能目录 {}: {}", path.display(), error));
                }
            }
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("无法检查技能目录 {}: {}", path.display(), error)),
    }
}

/// 预设 Harness 识别结果的稳定 id；Cowork 以插件根目录为身份，其余以技能目录为身份。
pub fn preset_agent_id(
    agent_type: &AgentType,
    skills_path: &str,
    plugin_root: Option<&Path>,
) -> Option<String> {
    if !PRESET_TYPES.contains(agent_type) {
        return None;
    }
    if agent_type == &AgentType::ClaudeCowork {
        return plugin_root.map(|path| format!("claudeCowork:{}", path.to_string_lossy()));
    }
    Some(format!("{}:{}", agent_type.as_str(), skills_path))
}

/// Cowork 插件包的 skills 目录；返回（插件根目录，manifest 路径）。
pub fn claude_cowork_plugin_package(skills_path: &Path) -> Option<(PathBuf, PathBuf)> {
    if !skills_path.is_dir() {
        return None;
    }
    let plugin_root = skills_path.parent()?.to_path_buf();
    let manifest_path = plugin_root.join("manifest.json");
    let plugin_json = plugin_root.join(".claude-plugin").join("plugin.json");
    if manifest_path.exists() && plugin_json.exists() {
        Some((plugin_root, manifest_path))
    } else {
        None
    }
}

pub(crate) fn detect_claude_cowork_profiles(
    session_root: &Path,
) -> Result<Vec<AgentProfile>, String> {
    let skills_plugin_root = session_root.join("skills-plugin");
    let workspaces = match fs::read_dir(&skills_plugin_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "无法读取 Cowork 插件目录 {}: {}",
                skills_plugin_root.display(),
                error
            ))
        }
    };
    let mut profiles = Vec::new();
    for workspace in workspaces.filter_map(Result::ok) {
        let Ok(file_type) = workspace.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Ok(plugins) = fs::read_dir(workspace.path()) else {
            continue;
        };
        for plugin in plugins.filter_map(Result::ok) {
            let Ok(file_type) = plugin.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let skills_path = plugin.path().join("skills");
            let Some((plugin_root, manifest_path)) = claude_cowork_plugin_package(&skills_path)
            else {
                continue;
            };
            profiles.push(AgentProfile {
                id: preset_agent_id(
                    &AgentType::ClaudeCowork,
                    skills_path.to_string_lossy().as_ref(),
                    Some(&plugin_root),
                )
                .unwrap_or_default(),
                name: "Claude Desktop Cowork".to_string(),
                agent_type: AgentType::ClaudeCowork,
                skills_path: skills_path.to_string_lossy().to_string(),
                adapter_config: Some(serde_json::json!({
                    "pluginRoot": plugin_root.to_string_lossy(),
                    "manifestPath": manifest_path.to_string_lossy()
                })),
                user_tags: Vec::new(),
                supports_universal: false,
            });
        }
    }
    profiles.sort_by(|a, b| a.skills_path.cmp(&b.skills_path));
    Ok(profiles)
}

/// 只按安装痕迹识别预设，绝不创建或修改任何文件。
pub fn detect(location: &PresetLocation) -> PresetDetection {
    let mut found = false;
    for trace in &location.traces {
        match check_trace(trace) {
            Ok(true) => found = true,
            Ok(false) => {}
            Err(error) => {
                return PresetDetection {
                    profiles: Vec::new(),
                    error: Some(error),
                }
            }
        }
    }
    if let Some(skills_path) = &location.skills_path {
        if let Err(error) = check_skills_path(skills_path) {
            return PresetDetection {
                profiles: Vec::new(),
                error: Some(error),
            };
        }
    }

    if location.agent_type == AgentType::ClaudeCowork {
        let Some(session_root) = location.traces.first() else {
            return PresetDetection {
                profiles: Vec::new(),
                error: None,
            };
        };
        return match detect_claude_cowork_profiles(session_root) {
            Ok(profiles) => PresetDetection {
                profiles,
                error: None,
            },
            Err(error) => PresetDetection {
                profiles: Vec::new(),
                error: Some(error),
            },
        };
    }

    if !found {
        return PresetDetection {
            profiles: Vec::new(),
            error: None,
        };
    }
    let Some(skills_path) = &location.skills_path else {
        return PresetDetection {
            profiles: Vec::new(),
            error: None,
        };
    };
    let skills_path = skills_path.to_string_lossy().to_string();
    let name = location
        .agent_type
        .default_name()
        .unwrap_or_default()
        .to_string();
    PresetDetection {
        profiles: vec![AgentProfile {
            id: preset_agent_id(&location.agent_type, &skills_path, None).unwrap_or_default(),
            name,
            agent_type: location.agent_type.clone(),
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: effective_supports_universal(false, &skills_path, false),
            skills_path,
        }],
        error: None,
    }
}
