use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub supported_agents: Vec<String>,
    #[serde(default)]
    pub entry: Option<String>,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub manifest: SkillManifest,
    pub source_path: String,
    pub fingerprint: String,
    pub manifest_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkillCopy {
    pub agent_id: String,
    pub agent_name: String,
    pub skill_path: String,
    pub title: String,
    pub version: Option<String>,
    pub updated_at: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default = "default_true")]
    pub is_registered: bool,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub installed_at: Option<String>,
    #[serde(default)]
    pub is_symlink: bool,
    #[serde(default)]
    pub managed_by_hub: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupedSkill {
    pub title: String,
    pub best_copy: AgentSkillCopy,
    pub copies: Vec<AgentSkillCopy>,
    pub installed_agent_ids: Vec<String>,
    pub missing_agent_ids: Vec<String>,
    #[serde(default)]
    pub user_tags: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub installed_at: Option<String>,
    #[serde(default)]
    pub is_universal: bool,
    #[serde(default)]
    pub universal_agent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSkillFile {
    pub relative_path: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportSkillResult {
    pub imported: usize,
    pub skipped: usize,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum AgentType {
    Universal,
    Codex,
    Claude,
    ClaudeCode,
    ClaudeCowork,
    Cursor,
    Trae,
    Custom,
    CherryStudio,
    #[serde(alias = "opencode")]
    OpenCode,
    Antigravity,
    Devin,
    #[serde(rename = "mimocode")]
    MimoCode,
    XiaomiMimo,
    Alma,
    Qoder,
    QoderCn,
    Dsh,
    OrcaBots,
    Hermes,
    Kiro,
    /// 多个工具共同读取的 `~/.agents/skills`；它是一个目录，不是预设，也不会存进设置。
    /// 始终放在最后：[`AgentType::ALL`] 的长度按它算。
    Shared,
}

impl AgentType {
    /// 全部类型，顺序和定义一致；漏写一个就编译不过。
    pub const ALL: [AgentType; AgentType::Shared as usize + 1] = [
        AgentType::Universal,
        AgentType::Codex,
        AgentType::Claude,
        AgentType::ClaudeCode,
        AgentType::ClaudeCowork,
        AgentType::Cursor,
        AgentType::Trae,
        AgentType::Custom,
        AgentType::CherryStudio,
        AgentType::OpenCode,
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
        AgentType::Shared,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AgentType::Universal => "universal",
            AgentType::Codex => "codex",
            AgentType::Claude => "claude",
            AgentType::ClaudeCode => "claudeCode",
            AgentType::ClaudeCowork => "claudeCowork",
            AgentType::Cursor => "cursor",
            AgentType::Trae => "trae",
            AgentType::Custom => "custom",
            AgentType::CherryStudio => "cherryStudio",
            AgentType::OpenCode => "opencode",
            AgentType::Antigravity => "antigravity",
            AgentType::Devin => "devin",
            AgentType::MimoCode => "mimocode",
            AgentType::XiaomiMimo => "xiaomiMimo",
            AgentType::Alma => "alma",
            AgentType::Qoder => "qoder",
            AgentType::QoderCn => "qoderCn",
            AgentType::Dsh => "dsh",
            AgentType::OrcaBots => "orcaBots",
            AgentType::Hermes => "hermes",
            AgentType::Kiro => "kiro",
            AgentType::Shared => "shared",
        }
    }

    /// 内置 Agent 类型的默认展示名；自定义类型没有默认名称。
    pub fn default_name(&self) -> Option<&'static str> {
        match self {
            AgentType::Universal => Some("Skills Manager 中枢"),
            AgentType::Codex => Some("Codex"),
            AgentType::Claude => Some("Claude"),
            AgentType::ClaudeCode => Some("Claude Code"),
            AgentType::ClaudeCowork => Some("Claude Desktop Cowork"),
            AgentType::Cursor => Some("Cursor"),
            AgentType::Trae => Some("Trae"),
            AgentType::CherryStudio => Some("Cherry Studio"),
            AgentType::OpenCode => Some("OpenCode"),
            AgentType::Antigravity => Some("Antigravity"),
            AgentType::Devin => Some("Devin CLI"),
            AgentType::MimoCode => Some("MiMo Code"),
            AgentType::XiaomiMimo => Some("小米 MiMo 桌面版"),
            AgentType::Alma => Some("Alma"),
            AgentType::Qoder => Some("Qoder"),
            AgentType::QoderCn => Some("Qoder CN"),
            AgentType::Dsh => Some("DSH"),
            AgentType::OrcaBots => Some("Orca Bot"),
            AgentType::Hermes => Some("Hermes"),
            AgentType::Kiro => Some("Kiro"),
            AgentType::Shared => Some("共享目录"),
            AgentType::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryPathEntry {
    pub path: String,
    pub label: String,
    pub skills_subdir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub agent_type: AgentType,
    pub skills_path: String,
    #[serde(default)]
    pub adapter_config: Option<Value>,
    #[serde(default)]
    pub user_tags: Vec<String>,
    #[serde(default)]
    pub supports_universal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ConflictPolicy {
    Prompt,
    BackupOverwrite,
    Skip,
    Rename,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstallResult {
    pub agent_id: String,
    pub skill_id: String,
    pub action: String,
    pub target_path: String,
    pub backup_path: Option<String>,
    pub message: String,
    #[serde(default)]
    pub distribution_method: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialData {
    pub skills: Vec<GroupedSkill>,
    pub agents: Vec<AgentProfile>,
    /// 用户隐藏的 Harness；只用来显示和恢复，不参与安装与同步。
    #[serde(default)]
    pub hidden_agents: Vec<AgentProfile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CatalogSourceKind {
    BuiltIn,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSource {
    pub id: String,
    pub name: String,
    pub url: String,
    pub kind: CatalogSourceKind,
    pub icon: String,
    pub enabled: bool,
    #[serde(default)]
    pub last_refreshed_at: Option<String>,
    #[serde(default)]
    pub cache_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CatalogSort {
    Downloads,
    PublishedDesc,
    UpdatedDesc,
    Source,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CatalogInstallStatus {
    NotInstalled,
    Installed,
    UpdateAvailable,
    Conflict,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSkill {
    pub id: String,
    pub name: String,
    pub source_id: String,
    pub source_name: String,
    pub source_icon: String,
    pub source_path: String,
    pub relative_path: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub supported_agents: Vec<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub download_count: Option<u64>,
    #[serde(default)]
    pub install_count: Option<u64>,
    pub has_skill_md: bool,
    pub has_scripts: bool,
    pub has_references: bool,
    pub has_assets: bool,
    pub install_status: CatalogInstallStatus,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum CatalogSafetyMode {
    #[default]
    All,
    NonSuspicious,
}

impl CatalogSafetyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            CatalogSafetyMode::All => "all",
            CatalogSafetyMode::NonSuspicious => "nonSuspicious",
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSearchResult {
    pub items: Vec<CatalogSkill>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CatalogFilters {
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub agent_types: Vec<String>,
    #[serde(default)]
    pub install_statuses: Vec<CatalogInstallStatus>,
    #[serde(default)]
    pub has_download_data: Option<bool>,
    #[serde(default)]
    pub time_window_days: Option<i64>,
    #[serde(default)]
    pub content_capabilities: Vec<String>,
    #[serde(default)]
    pub safety_mode: CatalogSafetyMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogRefreshResult {
    pub source_id: String,
    pub refreshed: bool,
    pub skill_count: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogRefreshStatus {
    pub source_id: String,
    pub safety_mode: CatalogSafetyMode,
    pub is_running: bool,
    pub is_complete: bool,
    pub fetched_count: usize,
    pub next_cursor: Option<String>,
    pub generation: i64,
    pub last_error: Option<String>,
    pub updated_at: Option<String>,
}

// ── MCP 数据模型 ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum McpTransport {
    Stdio,
    Http,
    Sse,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    pub name: String,
    pub transport: McpTransport,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentMcpServer {
    pub agent_id: String,
    /// 有几份配置的 Harness 带上是哪一份，例如 Qoder CLI。
    pub agent_name: String,
    /// 写入目标名：cursor、qoder.cli、custom:<id>。
    #[serde(default)]
    pub target: String,
    pub config_path: String,
    pub config: McpServerConfig,
    /// 导入资源库后不会保留的字段名。
    #[serde(default)]
    pub dropped: Vec<String>,
    /// 这个工具的配置分不清 SSE 和 HTTP。
    #[serde(skip)]
    pub sse_unknown: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GroupedMcpServer {
    pub name: String,
    pub copies: Vec<AgentMcpServer>,
    pub agent_ids: Vec<String>,
    #[serde(default)]
    pub disabled_agent_ids: Vec<String>,
}

// ── Skills 同步数据模型 ───────────────────────────────────────────────

/// 同步配置。`secretAccessKey` 与加密口令不在此结构内（存 OS 钥匙串）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default = "default_region")]
    pub region: String,
    #[serde(default = "default_true")]
    pub path_style: bool,
    #[serde(default)]
    pub access_key_id: String,
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u64,
    #[serde(default = "default_true")]
    pub encrypt: bool,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: String::new(),
            bucket: String::new(),
            region: default_region(),
            path_style: true,
            access_key_id: String::new(),
            poll_secs: default_poll_secs(),
            encrypt: true,
        }
    }
}

/// 同步状态（下发给前端徽标 / 设置页）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub configured: bool,
    pub enabled: bool,
    pub running: bool,
    #[serde(default)]
    pub retired: bool,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    pub pending_conflicts: usize,
    pub device_id: String,
    pub device_name: String,
}

/// 单台设备发布的清单（加密前的明文结构）。存于 `devices/<deviceId>.json`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceManifest {
    pub schema_version: u32,
    pub device_id: String,
    pub device_name: String,
    pub updated_at: String,
    #[serde(default)]
    pub skills: HashMap<String, ManifestSkillEntry>,
    #[serde(default)]
    pub agents: HashMap<String, ManifestAgentMeta>,
}

/// 清单中的单个 skill 条目；key = `normalize(name)`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestSkillEntry {
    /// 展示名（manifest name），与 key 的关系为 `normalize(name)`。
    pub name: String,
    /// 中枢内目录名，供远端还原。
    pub dir_name: String,
    /// 明文 zip 的 sha256（身份哈希）。
    pub hash: String,
    /// `blobs/<hash>.bin`。
    pub blob: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub installed_at: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub no_full_coverage: bool,
    /// 墓碑：true 表示该 skill 已被删除。
    #[serde(default)]
    pub deleted: bool,
    pub updated_at: String,
}

/// agent 便携元数据；`portableKey` 为内置 `AgentType::as_str()` 或 custom 名称。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ManifestAgentMeta {
    #[serde(default)]
    pub user_tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SyncConflictKind {
    /// 两端内容都变了。
    BothModified,
    /// 一端删除、另一端修改。
    DeleteVsModify,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflict {
    /// `normalize(name)`。
    pub skill_id: String,
    pub name: String,
    pub dir_name: String,
    #[serde(default)]
    pub local_hash: Option<String>,
    #[serde(default)]
    pub remote_hash: Option<String>,
    pub remote_device_id: String,
    pub kind: SyncConflictKind,
    pub detected_at: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SyncConflictChoice {
    Local,
    Remote,
    /// 都留：远端改名保存。
    Rename,
}

fn default_region() -> String {
    "us-east-1".to_string()
}

fn default_poll_secs() -> u64 {
    60
}

// ── 远程源码与外部 Agent 集成 ───────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RemoteSourceType {
    SingleSkill,
    MultiSkill,
    McpServer,
    Both,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DetectedSkillInfo {
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: Option<String>,
    pub relative_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DetectedMcpInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub transport: McpTransport,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentChoice {
    pub id: String,
    pub name: String,
    pub agent_type: AgentType,
    pub skills_dir: String,
    pub is_hub: bool,
    pub supports_universal: bool,
    pub supports_mcp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSourceInspection {
    pub url: String,
    pub repo_name: String,
    pub branch: Option<String>,
    pub subpath: Option<String>,
    pub detected_type: RemoteSourceType,
    #[serde(default)]
    pub skills: Vec<DetectedSkillInfo>,
    #[serde(default)]
    pub mcp_servers: Vec<DetectedMcpInfo>,
    #[serde(default)]
    pub available_agents: Vec<AgentChoice>,
    #[serde(default)]
    pub recommended_agent_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInstallOptions {
    pub url: String,
    pub target_agent_ids: Vec<String>,
    pub conflict_policy: ConflictPolicy,
    #[serde(default)]
    pub to_hub: Option<bool>,
    /// 如果是多技能仓库，指定要安装的技能 relative_path 或 name
    #[serde(default)]
    pub selected_skills: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInstallResult {
    pub url: String,
    pub results: Vec<InstallResult>,
    pub message: String,
}

// ── Skill 来源更新 / 程序自更新 ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SkillUpdateState {
    UpToDate,
    UpdateAvailable,
    /// 上游未变，但中枢内容被本机改过。
    LocalModified,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateInfo {
    pub title: String,
    pub dir_name: String,
    pub source_url: String,
    pub state: SkillUpdateState,
    /// 有上游更新且中枢内容也被本机改过；更新前会备份。
    #[serde(default)]
    pub local_modified: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateResult {
    pub title: String,
    pub dir_name: String,
    pub updated: bool,
    #[serde(default)]
    pub error: bool,
    #[serde(default)]
    pub backup_path: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    #[serde(default)]
    pub latest_version: Option<String>,
    pub has_update: bool,
    #[serde(default)]
    pub release_name: Option<String>,
    #[serde(default)]
    pub release_notes: Option<String>,
    #[serde(default)]
    pub release_url: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub asset_name: Option<String>,
    #[serde(default)]
    pub asset_size: Option<u64>,
    /// 当前运行形态能否自动替换 exe（开发构建或非 Windows 时为 false）。
    pub can_auto_install: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInstallResult {
    pub version: String,
    pub exe_path: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::AgentType;

    #[test]
    fn opencode_accepts_wire_alias_without_changing_state_format() {
        assert_eq!(
            serde_json::from_str::<AgentType>("\"opencode\"").unwrap(),
            AgentType::OpenCode
        );
        assert_eq!(
            serde_json::from_str::<AgentType>("\"openCode\"").unwrap(),
            AgentType::OpenCode
        );
        assert_eq!(
            serde_json::to_string(&AgentType::OpenCode).unwrap(),
            "\"openCode\""
        );
    }
}
