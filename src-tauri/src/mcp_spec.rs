//! MCP 配置的声明式单表：每个内置 Harness 的配置在哪里、怎么写、能不能写、依据是什么。
//! 路径、扫描、写入、界面状态和测试都从这里取，不再各写一份。

use crate::{
    error::{AppError, AppResult},
    harness::{PlatformRoots, PRESET_TYPES},
    legacy_migration::LegacyLocations,
    mcp_dialect::{self, Dialect},
    models::{AgentProfile, AgentType},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 声明的依据有多可靠。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Official,
    Source,
    Measured,
    ThirdParty,
}

/// 一份 MCP 配置。同一个 Harness 可以有几份，例如 Qoder 的 IDE 和命令行版。
#[derive(Clone, Copy)]
pub struct Surface {
    /// 写入目标名：cursor、qoder.cli。
    pub id: &'static str,
    /// 同一 Harness 有几份时用来区分；只有一份时为空。
    pub label: &'static str,
    pub dialect: &'static Dialect,
    /// 工具会合并读取的文件，靠后的优先生效；这个平台没有时为空。
    pub files: fn(&Place) -> Vec<PathBuf>,
    /// 都不存在时新建最后一个，默认是第一个。
    pub fresh_last: bool,
    /// 本程序以前写过、但工具并不读取的位置：只用来搬走旧条目。
    pub retired: fn(&Place) -> Vec<PathBuf>,
    /// 工具只认标准 JSON。
    pub strict: bool,
    /// 工具写配置前会占用 `<文件>.lock` 目录。
    pub lock: bool,
    /// 写了也不会加载的服务名。
    pub reserved: &'static [&'static str],
    /// 不能写入的原因；为空时可以写。
    pub readonly: Option<&'static str>,
    /// 还会读这份配置的其他工具。
    pub readers: &'static [Reader],
    pub evidence: (Level, &'static str),
}

#[derive(Clone, Copy)]
pub struct Reader {
    pub agent_type: AgentType,
    /// 只读这个文件名；None 表示都读。
    pub file: Option<&'static str>,
    /// 里面的 SSE 服务它也能用。
    pub sse: bool,
}

pub enum McpDecl {
    Files(&'static [Surface]),
    /// 还缺证据：不读不写，界面说明缺什么。
    Unverified {
        why: &'static str,
        file: fn(&Place) -> Option<PathBuf>,
    },
    Excluded(&'static str),
}

/// 算路径要用的平台信息。
pub struct Place<'a> {
    pub os: &'a str,
    pub roots: &'a PlatformRoots,
}

impl Place<'_> {
    fn home(&self, path: &str) -> PathBuf {
        join(&self.roots.home, path)
    }

    /// 工具自己的目录：环境变量改过就用改过的，否则在用户目录下。
    fn own(&self, moved: &Option<PathBuf>, default: &str, file: &str) -> PathBuf {
        join(&moved.clone().unwrap_or_else(|| self.home(default)), file)
    }

    /// `$XDG_CONFIG_HOME`，默认 `~/.config`。
    fn config(&self, path: &str) -> PathBuf {
        self.own(&self.roots.xdg_config_home, ".config", path)
    }

    /// `%APPDATA%`，macOS 上是 `~/Library/Application Support`。
    fn app(&self, path: &str) -> Option<PathBuf> {
        let base = match self.os {
            "windows" => &self.roots.roaming_app_data,
            "macos" => &self.roots.app_support,
            _ => &None,
        };
        base.as_ref().map(|base| join(base, path))
    }

    /// Windows 的 `%LOCALAPPDATA%`。
    fn local(&self, path: &str) -> Option<PathBuf> {
        let base = self.roots.local_app_data.as_ref();
        base.filter(|_| self.os == "windows")
            .map(|base| join(base, path))
    }
}

/// 逐段拼接，分隔符和系统一致。
fn join(base: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(base.to_path_buf(), |base, part| base.join(part))
}

const BASE: Surface = Surface {
    id: "",
    label: "",
    dialect: &mcp_dialect::GENERIC,
    files: |_| Vec::new(),
    fresh_last: false,
    retired: |_| Vec::new(),
    strict: false,
    lock: false,
    reserved: &[],
    readonly: None,
    readers: &[],
    evidence: (Level::ThirdParty, ""),
};

const NOT_YET: Option<&str> = Some("写入还没开放");

const CODEX: &[Surface] = &[Surface {
    id: "codex",
    dialect: &mcp_dialect::CODEX,
    files: |at| vec![at.own(&at.roots.codex_home, ".codex", "config.toml")],
    evidence: (Level::Source, "openai/codex config/src/mcp_types.rs"),
    ..BASE
}];

const CLAUDE_CODE: &[Surface] = &[Surface {
    id: "claudeCode",
    dialect: &mcp_dialect::CLAUDE,
    files: |at| {
        let moved = at.roots.claude_config_dir.as_ref();
        vec![moved.unwrap_or(&at.roots.home).join(".claude.json")]
    },
    strict: true,
    lock: true,
    reserved: &[
        "workspace",
        "claude-in-chrome",
        "computer-use",
        "Claude Preview",
        "Claude Browser",
    ],
    readers: &[
        Reader {
            agent_type: AgentType::Devin,
            file: None,
            sse: true,
        },
        Reader {
            agent_type: AgentType::MimoCode,
            file: None,
            sse: false,
        },
    ],
    evidence: (Level::Official, "code.claude.com/docs/en/mcp"),
    ..BASE
}];

const CURSOR: &[Surface] = &[Surface {
    id: "cursor",
    dialect: &mcp_dialect::CURSOR,
    files: |at| vec![at.home(".cursor/mcp.json")],
    readonly: NOT_YET,
    readers: &[Reader {
        agent_type: AgentType::Devin,
        file: None,
        sse: true,
    }],
    evidence: (Level::Official, "cursor.com/docs/mcp"),
    ..BASE
}];

const TRAE: &[Surface] = &[Surface {
    id: "trae",
    dialect: &mcp_dialect::TRAE,
    files: |at| Vec::from_iter(at.app("Trae/User/mcp.json")),
    evidence: (
        Level::Official,
        "docs.trae.ai/ide/add-mcp-servers；路径据官方社区",
    ),
    ..BASE
}];

const OPENCODE: &[Surface] = &[Surface {
    id: "opencode",
    dialect: &mcp_dialect::OPENCODE,
    files: |at| {
        vec![
            at.config("opencode/opencode.json"),
            at.config("opencode/opencode.jsonc"),
        ]
    },
    retired: |at| {
        let mut files = vec![at.home(".opencode.json")];
        files.extend(at.local("opencode/opencode.json"));
        files
    },
    reserved: &["servers", "timeout"],
    readers: &[Reader {
        agent_type: AgentType::Devin,
        file: Some("opencode.json"),
        sse: true,
    }],
    evidence: (Level::Source, "anomalyco/opencode config"),
    ..BASE
}];

const ANTIGRAVITY: &[Surface] = &[Surface {
    id: "antigravity",
    dialect: &mcp_dialect::ANTIGRAVITY,
    files: |at| vec![at.home(".gemini/config/mcp_config.json")],
    readonly: NOT_YET,
    evidence: (Level::Official, "antigravity.google/docs/mcp"),
    ..BASE
}];

const DEVIN: &[Surface] = &[Surface {
    id: "devin",
    dialect: &mcp_dialect::DEVIN,
    files: |at| match at.os {
        "windows" => Vec::from_iter(at.app("devin/mcp_config.json")),
        _ => vec![at.home(".config/devin/mcp_config.json")],
    },
    readonly: NOT_YET,
    evidence: (
        Level::Official,
        "Devin CLI 自带文档 extensibility/mcp/configuration",
    ),
    ..BASE
}];

const MIMOCODE: &[Surface] = &[Surface {
    id: "mimocode",
    dialect: &mcp_dialect::MIMOCODE,
    files: |at| {
        let dir = match &at.roots.mimocode_home {
            Some(moved) => moved.join("config"),
            None => at.config("mimocode"),
        };
        ["config.json", "mimocode.json", "mimocode.jsonc"]
            .map(|name| dir.join(name))
            .to_vec()
    },
    fresh_last: true,
    readonly: NOT_YET,
    evidence: (Level::Official, "mimo.xiaomi.com/mimocode/config-files"),
    ..BASE
}];

const ALMA: &[Surface] = &[Surface {
    id: "alma",
    dialect: &mcp_dialect::ALMA,
    files: |at| vec![at.home(".config/alma/mcp.json")],
    strict: true,
    readonly: NOT_YET,
    evidence: (Level::Source, "yetone/alma electron/mcp-client.ts"),
    ..BASE
}];

const QODER: &[Surface] = &[
    Surface {
        id: "qoder.ide",
        label: "IDE",
        dialect: &mcp_dialect::QODER_IDE,
        files: |at| vec![at.home(".qoder/mcp.json")],
        readonly: NOT_YET,
        evidence: (
            Level::Measured,
            "负责人本机；写法见 docs.qoder.com/user-guide/chat/model-context-protocol",
        ),
        ..BASE
    },
    Surface {
        id: "qoder.cli",
        label: "CLI",
        dialect: &mcp_dialect::QODER_CLI,
        files: |at| vec![at.own(&at.roots.qoder_config_dir, ".qoder", "settings.json")],
        readonly: NOT_YET,
        evidence: (Level::Official, "docs.qoder.com/cli/mcp-reference"),
        ..BASE
    },
];

const QODER_CN: &[Surface] = &[
    Surface {
        id: "qoderCn.ide",
        label: "IDE",
        dialect: &mcp_dialect::QODER_IDE,
        files: |at| vec![at.home(".qoder-cn/mcp.json")],
        readonly: NOT_YET,
        evidence: (
            Level::Official,
            "docs.qoder.cn/user-guide/guide-for-using-mcp",
        ),
        ..BASE
    },
    Surface {
        id: "qoderCn.cli",
        label: "CLI",
        dialect: &mcp_dialect::QODER_CLI,
        files: |at| vec![at.own(&at.roots.qodercn_config_dir, ".qoder-cn", "settings.json")],
        readonly: NOT_YET,
        evidence: (Level::Measured, "qoderclicn 1.2.6"),
        ..BASE
    },
];

const DSH: &[Surface] = &[Surface {
    id: "dsh",
    dialect: &mcp_dialect::DSH,
    files: |at| vec![at.own(&at.roots.dsh_home, ".dsh", "cordis.patch.yml")],
    readonly: Some("配置是 YAML 补丁，还不能保住注释和 !!js 表达式，暂时只能导入"),
    evidence: (Level::Official, "deepseek-harness mcp-client README"),
    ..BASE
}];

const HERMES: &[Surface] = &[Surface {
    id: "hermes",
    dialect: &mcp_dialect::HERMES,
    files: |at| {
        let mut files = vec![at.own(&at.roots.hermes_home, ".hermes", "config.yaml")];
        if at.roots.hermes_home.is_none() {
            files.extend(at.local("hermes/config.yaml"));
        }
        files
    },
    readonly: Some("配置是 YAML，还不能保住注释，暂时只能导入"),
    evidence: (Level::Official, "hermes-agent MCP 配置参考"),
    ..BASE
}];

const KIRO: &[Surface] = &[Surface {
    id: "kiro",
    dialect: &mcp_dialect::KIRO,
    files: |at| vec![at.own(&at.roots.kiro_home, ".kiro", "settings/mcp.json")],
    readonly: NOT_YET,
    evidence: (Level::Official, "kiro.dev/docs/mcp/configuration"),
    ..BASE
}];

/// 每个内置 Harness 的声明。没有 `_` 分支：新增内置 Harness 时这里不写就编译不过。
pub const fn declared(agent_type: &AgentType) -> Option<McpDecl> {
    Some(match agent_type {
        AgentType::Codex => McpDecl::Files(CODEX),
        AgentType::Claude => McpDecl::Unverified {
            why: "Windows 的 MSIX 安装可能读另一份配置文件，待实测",
            file: |at| at.app("Claude/claude_desktop_config.json"),
        },
        AgentType::ClaudeCode => McpDecl::Files(CLAUDE_CODE),
        AgentType::ClaudeCowork => {
            McpDecl::Excluded("没有自己的用户级 MCP 配置，本机服务在 Claude 桌面版里设置")
        }
        AgentType::Cursor => McpDecl::Files(CURSOR),
        AgentType::Trae => McpDecl::Files(TRAE),
        AgentType::OpenCode => McpDecl::Files(OPENCODE),
        AgentType::CherryStudio => McpDecl::Excluded("MCP 存在应用自己的数据库里，暂不支持读写"),
        AgentType::Antigravity => McpDecl::Files(ANTIGRAVITY),
        AgentType::Devin => McpDecl::Files(DEVIN),
        AgentType::MimoCode => McpDecl::Files(MIMOCODE),
        AgentType::XiaomiMimo => McpDecl::Unverified {
            why: "引擎目录里的配置没有 mcp 字段，是否和 MiMo Code 共用待实测",
            file: |_| None,
        },
        AgentType::Alma => McpDecl::Files(ALMA),
        AgentType::Qoder => McpDecl::Files(QODER),
        AgentType::QoderCn => McpDecl::Files(QODER_CN),
        AgentType::Dsh => McpDecl::Files(DSH),
        AgentType::OrcaBots => McpDecl::Excluded("Bot 彼此隔离，请用 orca bot tools 管理"),
        AgentType::Hermes => McpDecl::Files(HERMES),
        AgentType::Kiro => McpDecl::Files(KIRO),
        AgentType::Universal | AgentType::Custom | AgentType::Shared => return None,
    })
}

// 编译期核对：内置 Harness 一个不漏、一个不重，而且都有声明。
const _: () = {
    let mut seen = [0; AgentType::ALL.len()];
    let mut index = 0;
    while index < PRESET_TYPES.len() {
        seen[PRESET_TYPES[index] as usize] += 1;
        index += 1;
    }
    index = 0;
    while index < AgentType::ALL.len() {
        let agent_type = AgentType::ALL[index];
        assert!(
            agent_type as usize == index,
            "AgentType::ALL 的顺序和定义不一致"
        );
        let expected = if declared(&agent_type).is_some() {
            1
        } else {
            0
        };
        assert!(
            seen[index] == expected,
            "内置 Harness 要在 PRESET_TYPES 里出现一次，并且有 MCP 声明"
        );
        index += 1;
    }
};

pub fn surfaces(agent_type: &AgentType) -> &'static [Surface] {
    match declared(agent_type) {
        Some(McpDecl::Files(surfaces)) => surfaces,
        _ => &[],
    }
}

/// 目标名对应的内置类型与配置。
pub fn find(target: &str) -> Option<(AgentType, &'static Surface)> {
    PRESET_TYPES.into_iter().find_map(|agent_type| {
        let surface = surfaces(&agent_type)
            .iter()
            .find(|surface| surface.id == target)?;
        Some((agent_type, surface))
    })
}

/// 给人看的目标名，本机没有这个 Harness 时也能用。
pub fn target_name(target: &str) -> String {
    if let Some((agent_type, surface)) = find(target) {
        return with_label(agent_type.default_name().unwrap_or(target), surface.label);
    }
    let preset = PRESET_TYPES.iter().find(|preset| preset.as_str() == target);
    let name = preset.and_then(AgentType::default_name);
    name.unwrap_or(target).to_string()
}

fn with_label(name: &str, label: &str) -> String {
    format!("{name} {label}").trim_end().to_string()
}

/// 把用户写的目标换成标准目标名。Harness 有几份配置而没写明时报错，列出可选的写法。
pub fn canonical_target(loc: &LegacyLocations, target: &str) -> AppResult<String> {
    for agent_type in &PRESET_TYPES {
        let surfaces = surfaces(agent_type);
        let ids: Vec<&str> = surfaces.iter().map(|surface| surface.id).collect();
        if let Some(id) = ids.iter().find(|id| id.eq_ignore_ascii_case(target)) {
            return Ok(id.to_string());
        }
        if agent_type.as_str().eq_ignore_ascii_case(target) {
            if ids.is_empty() {
                return Ok(agent_type.as_str().to_string());
            }
            return Err(AppError::Message(format!(
                "{} 有几份 MCP 配置，请写明 {}",
                target_name(agent_type.as_str()),
                ids.join(" 或 ")
            )));
        }
    }
    crate::variant_verification::canonical_target(loc, target)
}

// ── 本机的配置 ────────────────────────────────────────────────────────

/// 某个 Harness 的一份 MCP 配置，路径和写法都已确定。
pub struct Endpoint {
    /// 写入目标名：cursor、qoder.cli、custom:<id>。
    pub target: String,
    /// 给人看的名字：Cursor、Qoder CLI。
    pub name: String,
    pub dialect: &'static Dialect,
    pub files: Vec<PathBuf>,
    /// 新条目写进哪个文件：已存在的最后一个；都不存在时按声明新建。
    pub path: PathBuf,
    /// 自定义 Harness 没有。
    pub surface: Option<&'static Surface>,
}

impl Endpoint {
    /// 不能写入的原因。
    pub fn readonly(&self) -> Option<&'static str> {
        self.surface?.readonly
    }

    /// 工具写这个文件前会先占锁时，给出它的名字。
    pub fn locked_by(&self, file: &Path) -> Option<String> {
        let locks = self.surface.is_some_and(|surface| surface.lock);
        (locks && self.files.iter().any(|own| own == file)).then(|| self.name.clone())
    }

    /// 本程序以前写过、但工具并不读取的位置。
    pub fn retired(&self) -> Vec<PathBuf> {
        let surface = self.surface.zip(crate::harness::current_roots());
        surface.map_or(Vec::new(), |(surface, roots)| {
            (surface.retired)(&here(&roots))
        })
    }
}

fn here(roots: &PlatformRoots) -> Place<'_> {
    Place {
        os: std::env::consts::OS,
        roots,
    }
}

/// 没有可用配置时为空；用户自己填的格式或路径不合规时报错。
pub fn endpoints(agent: &AgentProfile) -> AppResult<Vec<Endpoint>> {
    let setting = |key| {
        let value = agent.adapter_config.as_ref()?.get(key)?.as_str()?.trim();
        (!value.is_empty()).then_some(value)
    };
    let name = match agent.name.trim() {
        "" => agent.agent_type.default_name().unwrap_or(&agent.id),
        name => name,
    };
    if agent.agent_type == AgentType::Custom {
        let Some(format) = setting("mcpFormat") else {
            return Ok(Vec::new());
        };
        let dialect = mcp_dialect::custom(format)
            .ok_or_else(|| AppError::Message(format!("不支持的 MCP 格式：{format}")))?;
        let path = setting("mcpConfigPath").unwrap_or_default();
        let path = resolve_custom_config_path(path, dialect.extensions)?;
        let endpoint = path.map(|path| Endpoint {
            target: format!("custom:{}", agent.id),
            name: name.to_string(),
            dialect,
            files: vec![path.clone()],
            path,
            surface: None,
        });
        return Ok(Vec::from_iter(endpoint));
    }
    let Some(roots) = crate::harness::current_roots() else {
        return Ok(Vec::new());
    };
    let surfaces = surfaces(&agent.agent_type);
    let mut endpoints = Vec::new();
    for surface in surfaces {
        // 只有一份配置的工具可以改到用户指定的文件。
        let moved = match setting("mcpConfigPath").filter(|_| surfaces.len() == 1) {
            Some(path) => resolve_custom_config_path(path, surface.dialect.extensions)?,
            None => None,
        };
        let files = moved.map_or_else(|| (surface.files)(&here(&roots)), |path| vec![path]);
        let fresh = if surface.fresh_last {
            files.last()
        } else {
            files.first()
        };
        let path = files.iter().rev().find(|file| file.exists()).or(fresh);
        if let Some(path) = path.cloned() {
            endpoints.push(Endpoint {
                target: surface.id.to_string(),
                name: with_label(name, surface.label),
                dialect: surface.dialect,
                files,
                path,
                surface: Some(surface),
            });
        }
    }
    Ok(endpoints)
}

/// 本机所有内置 Harness 的 MCP 配置位置，不论装没装。
pub fn host_files() -> Vec<(&'static str, PathBuf)> {
    let Some(roots) = crate::harness::current_roots() else {
        return Vec::new();
    };
    let surfaces = PRESET_TYPES.iter().flat_map(surfaces);
    surfaces
        .flat_map(|surface| {
            (surface.files)(&here(&roots))
                .into_iter()
                .map(|file| (surface.id, file))
        })
        .collect()
}

/// 校验并解析用户自定义的 `mcpConfigPath`（来自 adapterConfig）。
/// 仅接受扩展名匹配且父目录存在的路径，防止配置被指向任意文件造成任意读写。
pub fn resolve_custom_config_path(input: &str, extensions: &[&str]) -> AppResult<Option<PathBuf>> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(input);
    let extension = path.extension().and_then(|extension| extension.to_str());
    if !extension.is_some_and(|found| extensions.iter().any(|e| found.eq_ignore_ascii_case(e))) {
        return Err(AppError::Message(format!(
            "mcpConfigPath 必须指向 {} 文件: {input}",
            extensions.join(" / ")
        )));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if parent.is_some_and(|parent| !parent.is_dir()) {
        return Err(AppError::Message(format!(
            "mcpConfigPath 的父目录不存在: {input}"
        )));
    }
    Ok(Some(path))
}

// ── 界面状态 ──────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum McpState {
    Writable,
    Readonly,
    /// 还缺证据，先不读写。
    Unverified,
    #[default]
    Unsupported,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessMcp {
    pub state: McpState,
    pub reason: Option<String>,
    pub entries: Vec<McpEntryPoint>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpEntryPoint {
    pub target: String,
    pub label: String,
    pub config_path: Option<String>,
    /// 不理会用户指定的文件时的位置。
    pub default_path: Option<String>,
    pub writable: bool,
    pub reason: Option<String>,
}

/// 一个内置 Harness 的 MCP 支持情况；没有装时给出默认位置。
pub fn overview(agent_type: &AgentType, agent: Option<&AgentProfile>) -> HarnessMcp {
    let (state, reason) = match declared(agent_type) {
        Some(McpDecl::Files(surfaces)) => match surfaces.iter().find_map(|s| s.readonly) {
            Some(reason) if surfaces.iter().all(|s| s.readonly.is_some()) => {
                (McpState::Readonly, Some(reason))
            }
            _ => (McpState::Writable, None),
        },
        Some(McpDecl::Unverified { why, .. }) => (McpState::Unverified, Some(why)),
        Some(McpDecl::Excluded(why)) => (McpState::Unsupported, Some(why)),
        None => (McpState::Unsupported, None),
    };
    let default = AgentProfile {
        id: String::new(),
        name: String::new(),
        agent_type: *agent_type,
        skills_path: String::new(),
        adapter_config: None,
        user_tags: Vec::new(),
        supports_universal: false,
    };
    let default = endpoints(&default).unwrap_or_default();
    let current = agent.and_then(|agent| endpoints(agent).ok());
    let path_in = |endpoints: &[Endpoint], target: &str| {
        let endpoint = endpoints
            .iter()
            .find(|endpoint| endpoint.target == target)?;
        Some(endpoint.path.to_string_lossy().to_string())
    };
    let entry = |surface: &Surface| McpEntryPoint {
        target: surface.id.to_string(),
        label: surface.label.to_string(),
        config_path: path_in(current.as_ref().unwrap_or(&default), surface.id),
        default_path: path_in(&default, surface.id),
        writable: surface.readonly.is_none(),
        reason: surface.readonly.map(str::to_string),
    };
    HarnessMcp {
        state,
        reason: reason.map(str::to_string),
        entries: surfaces(agent_type).iter().map(entry).collect(),
    }
}

/// 还没核实的工具可能读的配置文件，只用来告诉用户在哪里。
pub fn unverified_file(agent_type: &AgentType) -> Option<PathBuf> {
    let Some(McpDecl::Unverified { file, .. }) = declared(agent_type) else {
        return None;
    };
    file(&here(&crate::harness::current_roots()?))
}
