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
        crate::harness::PRESET_TYPES
            .into_iter()
            .find(|agent_type| agent_type.as_str() == value)
            .ok_or_else(|| serde::de::Error::custom(format!("未知 Harness 类型: {value}")))
    }
}

/// 平台根目录；纯数据，便于在任意主机上断言 Windows/macOS 的路径规则。
#[derive(Default)]
pub struct PlatformRoots {
    pub home: PathBuf,
    pub roaming_app_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub app_support: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub dsh_home: Option<PathBuf>,
    pub dsh_agents_home: Option<PathBuf>,
}

/// 从资源库安装到哪里。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InstallStrategy {
    /// 工具原生读取 `~/.agents/skills`：装一份，所有读它的工具同时生效。
    Shared,
    /// 只装进工具自己的目录。
    Own,
}

/// 一个技能目录相对某个工具的类别。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RootKind {
    Own,
    Shared,
    /// 别的工具的目录，这个工具顺带读取。
    Foreign,
    /// 工具自己维护的系统内置 Skill。
    System,
    /// 桌面应用内置的引擎目录。
    Builtin,
}

/// 本程序能对这个工具做什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Writable,
    /// 有自己的安装方式，不从资源库直接安装。
    Special,
    /// 应用内置内容：只读，不接管。
    Builtin,
    /// 彼此隔离的私有目录：只读，不计入全局计数。
    Isolated,
}

#[derive(Clone, Debug)]
pub struct ReadRoot {
    pub path: PathBuf,
    pub kind: RootKind,
    /// 为什么认为工具会读这里。
    pub verified: &'static str,
}

/// 工具自己的目录有几个候选时怎样选。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnRoot {
    /// 总是第一个。
    First,
    /// 第一个已经安装的产品；都没有时用第一个。
    Installed,
    /// 只认已经存在的目录；没有就只提示，不猜路径。
    Existing,
}

pub struct PresetLocation {
    pub agent_type: AgentType,
    pub traces: Vec<PathBuf>,
    /// 工具自己的主目录，也是它的稳定身份；与装到哪里无关。
    pub skills_path: Option<PathBuf>,
    pub mcp_config_path: Option<PathBuf>,
    pub strategy: InstallStrategy,
    pub access: Access,
    /// 按优先级排列；同名时靠前的生效。
    pub read_roots: Vec<ReadRoot>,
    /// 用户容易放错、但工具并不读取的目录。
    pub misplaced: Vec<PathBuf>,
    /// 只说明装了桌面端的痕迹。
    desktop: Vec<PathBuf>,
    own_root: OwnRoot,
}

impl PresetLocation {
    fn new(agent_type: AgentType) -> Self {
        Self {
            agent_type,
            traces: Vec::new(),
            skills_path: None,
            mcp_config_path: None,
            strategy: InstallStrategy::Own,
            access: Access::Writable,
            read_roots: Vec::new(),
            misplaced: Vec::new(),
            desktop: Vec::new(),
            own_root: OwnRoot::First,
        }
    }

    fn traces(mut self, traces: impl IntoIterator<Item = PathBuf>) -> Self {
        self.traces.extend(traces);
        self
    }

    fn reads(mut self, kind: RootKind, path: Option<PathBuf>, verified: &'static str) -> Self {
        if let Some(path) = path {
            if self.skills_path.is_none() {
                self.skills_path = Some(path.clone());
            }
            self.read_roots.push(ReadRoot {
                path,
                kind,
                verified,
            });
        }
        self
    }

    fn own(self, path: Option<PathBuf>, verified: &'static str) -> Self {
        self.reads(RootKind::Own, path, verified)
    }

    fn shared(mut self, path: &Path, verified: &'static str) -> Self {
        self.strategy = InstallStrategy::Shared;
        self.reads(RootKind::Shared, Some(path.to_path_buf()), verified)
    }

    fn mcp(mut self, path: Option<PathBuf>) -> Self {
        self.mcp_config_path = path;
        self
    }

    fn access(mut self, access: Access) -> Self {
        self.access = access;
        self
    }
}

pub struct PresetDetection {
    pub profiles: Vec<AgentProfile>,
    pub error: Option<String>,
    /// 识别到了应用、但没有可用的技能目录时的只读提示。
    pub notice: Option<String>,
}

impl PresetDetection {
    pub fn profiles(profiles: Vec<AgentProfile>) -> Self {
        Self {
            profiles,
            error: None,
            notice: None,
        }
    }

    fn error(error: String) -> Self {
        Self {
            profiles: Vec::new(),
            error: Some(error),
            notice: None,
        }
    }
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

pub const PRESET_TYPES: [AgentType; 19] = [
    AgentType::Codex,
    AgentType::Claude,
    AgentType::ClaudeCode,
    AgentType::ClaudeCowork,
    AgentType::Cursor,
    AgentType::Trae,
    AgentType::OpenCode,
    AgentType::CherryStudio,
    AgentType::Antigravity,
    AgentType::Devin,
    AgentType::MimoCode,
    AgentType::XiaomiMimo,
    AgentType::Alma,
    AgentType::Qoder,
    AgentType::QoderCn,
    AgentType::Dsh,
    AgentType::OrcaBots,
    AgentType::Hermes,
    AgentType::Kiro,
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

const OFFICIAL: &str = "官方文档";
const MEASURED: &str = "本机实测";
const SOURCE: &str = "上游源码";
const OBSERVED: &str = "本机目录，未见官方说明";

/// 声明式单表：每个工具读哪些目录、按什么顺序、装到哪里。
/// 纯路径计算，不访问文件系统。os 取 std::env::consts::OS 的值。
pub fn preset_locations(os: &str, roots: &PlatformRoots) -> Vec<PresetLocation> {
    let home = &roots.home;
    let appdata = |name: &str| appdata(os, roots).map(|path| path.join(name));
    let localdata = localdata(os, roots);
    let config = roots
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| home.join(".config"));
    let skills = |path: PathBuf| Some(path.join("skills"));
    let shared = &home.join(".agents").join("skills");
    let claude_skills = home.join(".claude").join("skills");
    let codex = roots
        .codex_home
        .clone()
        .unwrap_or_else(|| home.join(".codex"));
    let claude = roots.claude_config_dir.clone();
    let claude_json = claude.as_ref().unwrap_or(home).join(".claude.json");
    let claude = claude.unwrap_or_else(|| home.join(".claude"));
    let dsh = roots.dsh_home.clone().unwrap_or_else(|| home.join(".dsh"));

    PRESET_TYPES
        .iter()
        .map(|agent_type| {
            let base = PresetLocation::new(agent_type.clone());
            match agent_type {
                AgentType::Codex => base
                    .traces([codex.clone()])
                    .own(skills(codex.clone()), SOURCE)
                    .shared(shared, MEASURED)
                    .reads(
                        RootKind::System,
                        Some(codex.join("skills").join(".system")),
                        MEASURED,
                    )
                    .mcp(Some(codex.join("config.toml"))),
                AgentType::Claude => base
                    .traces(appdata("Claude"))
                    .own(appdata("Claude").and_then(skills), OBSERVED)
                    .mcp(appdata("Claude").map(|path| path.join("claude_desktop_config.json"))),
                AgentType::ClaudeCode => base
                    .traces([claude.clone(), claude_json.clone()])
                    .own(skills(claude.clone()), OFFICIAL)
                    .mcp(Some(claude_json.clone())),
                // 插件目录逐个识别，没有固定位置。
                AgentType::ClaudeCowork => base
                    .traces(
                        localdata
                            .map(|path| path.join("Claude-3p").join("local-agent-mode-sessions")),
                    )
                    .access(Access::Special),
                AgentType::Cursor => base
                    .traces([home.join(".cursor")])
                    .own(skills(home.join(".cursor")), OFFICIAL)
                    .shared(shared, OFFICIAL)
                    .mcp(Some(home.join(".cursor").join("mcp.json"))),
                AgentType::Trae => {
                    let mut trae = base
                        .traces([home.join(".trae"), home.join(".trae-cn")])
                        .traces(appdata("Trae"))
                        .own(skills(home.join(".trae")), OBSERVED)
                        .own(skills(home.join(".trae-cn")), OBSERVED)
                        .mcp(appdata("Trae").map(|path| path.join("User").join("mcp.json")));
                    trae.own_root = OwnRoot::Installed;
                    trae
                }
                AgentType::OpenCode => base
                    .traces([config.join("opencode"), home.join(".opencode.json")])
                    .own(skills(config.join("opencode")), OFFICIAL)
                    .reads(RootKind::Foreign, Some(claude_skills.clone()), OFFICIAL)
                    .shared(shared, OFFICIAL)
                    .mcp(Some(config.join("opencode").join("opencode.json"))),
                AgentType::CherryStudio => base
                    .traces(appdata("CherryStudio"))
                    .own(
                        appdata("CherryStudio").map(|path| path.join("Data").join("Skills")),
                        OBSERVED,
                    )
                    .access(Access::Special),
                AgentType::Antigravity => {
                    let gemini = home.join(".gemini");
                    base.traces([
                        gemini.join("config"),
                        gemini.join("antigravity-cli"),
                        gemini.join("antigravity"),
                    ])
                    .traces(appdata("Antigravity"))
                    .own(skills(gemini.join("config")), OFFICIAL)
                    .own(skills(gemini.join("antigravity-cli")), OFFICIAL)
                    .own(skills(gemini), OFFICIAL)
                    .shared(shared, OFFICIAL)
                }
                AgentType::Devin if os == "windows" => {
                    let misplaced = home.join(".config").join("devin");
                    let mut devin = base
                        .traces(appdata("devin"))
                        .traces(appdata("cognition"))
                        .traces([misplaced.clone()])
                        .own(appdata("devin").and_then(skills), MEASURED)
                        .own(appdata("cognition").and_then(skills), MEASURED)
                        .shared(shared, MEASURED);
                    devin.misplaced.extend(skills(misplaced));
                    devin
                }
                AgentType::Devin => {
                    let base_dir = home.join(".config");
                    base.traces([base_dir.join("devin"), base_dir.join("cognition")])
                        .own(skills(base_dir.join("devin")), OFFICIAL)
                        .own(skills(base_dir.join("cognition")), OFFICIAL)
                        .shared(shared, OFFICIAL)
                }
                AgentType::MimoCode => base
                    .traces([config.join("mimocode")])
                    .own(skills(config.join("mimocode")), SOURCE)
                    .shared(shared, SOURCE),
                AgentType::XiaomiMimo => base
                    .traces(appdata("Xiaomi MiMo"))
                    .reads(
                        RootKind::Builtin,
                        appdata("Xiaomi MiMo")
                            .map(|path| path.join("engine-config").join("skills")),
                        MEASURED,
                    )
                    .access(Access::Builtin),
                AgentType::Alma => {
                    let alma = home.join(".config").join("alma");
                    base.traces([alma.clone()])
                        .own(skills(alma), OFFICIAL)
                        .reads(RootKind::Foreign, Some(claude_skills.clone()), OFFICIAL)
                }
                AgentType::Qoder => base
                    .traces([home.join(".qoder")])
                    .own(skills(home.join(".qoder")), OFFICIAL),
                AgentType::QoderCn => base
                    .traces([home.join(".qoder-cn")])
                    .own(skills(home.join(".qoder-cn")), OFFICIAL),
                AgentType::Dsh => {
                    let dsh = base.traces([dsh.clone()]).own(skills(dsh.clone()), SOURCE);
                    match &roots.dsh_agents_home {
                        // 改到别处后只有 dsh 自己读，不是大家共用的目录：装进它自己的目录。
                        Some(path) if &path.join("skills") != shared => {
                            dsh.reads(RootKind::Foreign, skills(path.clone()), SOURCE)
                        }
                        _ => dsh.shared(shared, SOURCE),
                    }
                }
                // 每个 Bot 一个私有目录，逐个识别。
                AgentType::OrcaBots => base
                    .traces([home.join(".orca").join("bots")])
                    .access(Access::Isolated),
                AgentType::Hermes => {
                    let local = (os == "windows")
                        .then(|| localdata.map(|path| path.join("hermes")))
                        .flatten();
                    let mut hermes = base
                        .traces(local.clone())
                        .traces([home.join(".hermes")])
                        .own(local.and_then(skills), OFFICIAL)
                        .own(skills(home.join(".hermes")), OFFICIAL);
                    hermes.desktop.extend(appdata("hermes-studio"));
                    hermes.own_root = OwnRoot::Existing;
                    hermes
                }
                AgentType::Kiro => {
                    let mut kiro = base
                        .traces([home.join(".kiro")])
                        .own(skills(home.join(".kiro")), OFFICIAL);
                    kiro.desktop.extend(appdata("kirocrew-desktop"));
                    kiro.own_root = OwnRoot::Existing;
                    kiro
                }
                AgentType::Universal | AgentType::Custom | AgentType::Shared => unreachable!(),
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
        codex_home: crate::isolation::tool_home("CODEX_HOME"),
        claude_config_dir: crate::isolation::tool_home("CLAUDE_CONFIG_DIR"),
        dsh_home: crate::isolation::tool_home("DSH_HOME"),
        dsh_agents_home: crate::isolation::tool_home("DSH_AGENTS_HOME"),
    })
}

/// 多个工具共同读取的 `~/.agents/skills`。
pub fn shared_skills_path() -> Option<PathBuf> {
    Some(crate::isolation::home_dir()?.join(".agents").join("skills"))
}

/// 是否就是（或经链接指向）共享目录；它由本程序作为原生共享目录管理，不能再当成单独的工具。
pub fn is_shared_skills_path(path: &str) -> bool {
    crate::util::is_legacy_universal_skills_path(path)
        || shared_skills_path().is_some_and(|shared| {
            crate::custom_harness::same_skills_path(path, &shared.to_string_lossy())
        })
}

/// 这一类工具允许做什么；自定义工具由用户指定目录，可写。
pub fn access_of(agent_type: &AgentType) -> Access {
    match agent_type {
        AgentType::ClaudeCowork | AgentType::CherryStudio => Access::Special,
        AgentType::XiaomiMimo => Access::Builtin,
        AgentType::OrcaBots => Access::Isolated,
        _ => Access::Writable,
    }
}

/// 只能看的工具：不写入、不接管、不进旧列表。
pub fn is_read_only(agent_type: &AgentType) -> bool {
    matches!(access_of(agent_type), Access::Builtin | Access::Isolated)
}

pub fn read_only_reason(agent_type: &AgentType) -> Option<&'static str> {
    match access_of(agent_type) {
        Access::Builtin => Some("这是桌面应用内置的引擎目录，只读显示，不写入也不接管"),
        Access::Isolated => Some("这是 Orca Bot 的私有目录，彼此隔离，只读显示，不写入也不分发"),
        Access::Writable | Access::Special => None,
    }
}

/// 某个已识别或已保存的工具实际读取的目录；主目录以它登记的位置为准。
pub fn read_roots_for(agent: &AgentProfile, location: Option<&PresetLocation>) -> Vec<ReadRoot> {
    let main = PathBuf::from(&agent.skills_path);
    let mut roots = location
        .map(|location| location.read_roots.clone())
        .unwrap_or_default();
    let same = |path: &Path| {
        crate::custom_harness::same_skills_path(&path.to_string_lossy(), &agent.skills_path)
    };
    if roots.iter().any(|root| same(&root.path)) {
        return roots;
    }
    match roots.first_mut() {
        Some(first) if first.kind != RootKind::Builtin => first.path = main.clone(),
        _ => roots.insert(
            0,
            ReadRoot {
                path: main.clone(),
                kind: RootKind::Own,
                verified: if agent.agent_type == AgentType::Custom {
                    "用户指定"
                } else {
                    MEASURED
                },
            },
        ),
    }
    for root in &mut roots {
        if root.kind == RootKind::System {
            root.path = main.join(".system");
        }
    }
    roots
}

/// 用户把工具改到自己指定的目录时，尊重这个目录，不改装到共享目录。
pub fn strategy_for(agent: &AgentProfile, location: Option<&PresetLocation>) -> InstallStrategy {
    let standard = |location: &&PresetLocation| {
        location.skills_path.as_ref().is_some_and(|path| {
            crate::custom_harness::same_skills_path(&path.to_string_lossy(), &agent.skills_path)
        })
    };
    location
        .filter(standard)
        .map_or(InstallStrategy::Own, |location| location.strategy)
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

/// 工具自己的目录：按表里的规则从候选中选一个；`None` 表示没有可用的目录。
pub fn own_skills_path(location: &PresetLocation) -> Option<PathBuf> {
    let mut candidates = location
        .read_roots
        .iter()
        .filter(|root| root.kind == RootKind::Own)
        .map(|root| &root.path);
    match location.own_root {
        OwnRoot::First => None,
        OwnRoot::Installed => candidates.find(|path| path.parent().is_some_and(Path::exists)),
        OwnRoot::Existing => return candidates.find(|path| path.is_dir()).cloned(),
    }
    .or(location.skills_path.as_ref())
    .cloned()
}

/// 每个 Orca Bot 的私有技能目录；没有 `skills` 目录的 Bot 不列。
fn detect_orca_bots(bots: &Path) -> Result<Vec<AgentProfile>, String> {
    let entries = match fs::read_dir(bots) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "无法读取 Orca Bot 目录 {}: {error}",
                bots.display()
            ))
        }
    };
    let mut profiles: Vec<AgentProfile> = entries
        .flatten()
        .filter(|entry| entry.path().join("skills").is_dir())
        .map(|entry| {
            let skills_path = entry.path().join("skills").to_string_lossy().to_string();
            AgentProfile {
                id: preset_agent_id(&AgentType::OrcaBots, &skills_path, None).unwrap_or_default(),
                name: format!("Orca Bot: {}", entry.file_name().to_string_lossy()),
                agent_type: AgentType::OrcaBots,
                skills_path,
                adapter_config: None,
                user_tags: Vec::new(),
                supports_universal: false,
            }
        })
        .collect();
    profiles.sort_by(|a, b| a.skills_path.cmp(&b.skills_path));
    Ok(profiles)
}

/// 只按安装痕迹识别预设，绝不创建或修改任何文件。
pub fn detect(location: &PresetLocation) -> PresetDetection {
    let mut found = false;
    let mut desktop = false;
    for (traces, seen) in [
        (&location.traces, &mut found),
        (&location.desktop, &mut desktop),
    ] {
        for trace in traces {
            match check_trace(trace) {
                Ok(exists) => *seen |= exists,
                Err(error) => return PresetDetection::error(error),
            }
        }
    }
    let own = own_skills_path(location);
    if let Some(skills_path) = &own {
        if let Err(error) = check_skills_path(skills_path) {
            return PresetDetection::error(error);
        }
    }

    let dynamic: Option<fn(&Path) -> Result<Vec<AgentProfile>, String>> = match location.agent_type
    {
        AgentType::ClaudeCowork => Some(detect_claude_cowork_profiles),
        AgentType::OrcaBots => Some(detect_orca_bots),
        _ => None,
    };
    if let Some(detect) = dynamic {
        return match location.traces.first().map(|root| detect(root)) {
            None => PresetDetection::profiles(Vec::new()),
            Some(Ok(profiles)) => PresetDetection::profiles(profiles),
            Some(Err(error)) => PresetDetection::error(error),
        };
    }

    if !found && !desktop {
        return PresetDetection::profiles(Vec::new());
    }
    let name = location
        .agent_type
        .default_name()
        .unwrap_or_default()
        .to_string();
    let Some(skills_path) = own else {
        return PresetDetection {
            profiles: Vec::new(),
            error: None,
            notice: (location.own_root == OwnRoot::Existing).then(|| {
                let what = if desktop { "桌面端" } else { &name };
                format!("已检测到{what}，未发现本地 Skills 目录")
            }),
        };
    };
    let skills_path = skills_path.to_string_lossy().to_string();
    PresetDetection::profiles(vec![AgentProfile {
        id: preset_agent_id(&location.agent_type, &skills_path, None).unwrap_or_default(),
        name,
        agent_type: location.agent_type.clone(),
        adapter_config: None,
        user_tags: Vec::new(),
        supports_universal: effective_supports_universal(false, &skills_path, false),
        skills_path,
    }])
}
