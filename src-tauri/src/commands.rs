use crate::{
    change_gate::exclusive,
    error::{AppError, AppResult},
    custom_harness::HarnessVerification,
    distribution::DistributionPreview,
    harness::HarnessPreset,
    harness_takeover::{HarnessScan, TakeoverOutcome},
    install_versions::{VersionOperation, VersionPreview},
    library_drafts::{
        DraftDetail, DraftListOutcome, DraftShow, PromoteOutcome, PromoteRequest, SweepReport,
    },
    library_import::{CompareOutcome, ImportDecision, ImportOutcome, ImportScan},
    library_install::InstallListing,
    library_revisions::{LibraryListing, LibrarySkillEntry, RevisionFileText},
    models::{
        AgentProfile, CatalogFilters, CatalogRefreshResult, CatalogRefreshStatus,
        CatalogSafetyMode, CatalogSearchResult, CatalogSort, CatalogSource, ConflictPolicy,
        GroupedMcpServer, GroupedSkill, ImportSkillFile, ImportSkillResult, InitialData,
        InstallResult, McpOperationResult, McpServerConfig, RemoteInstallOptions,
        RemoteInstallResult, RemoteMcpInstallOptions, RemoteSourceInspection, SyncConfig,
        SyncConflict, SyncConflictChoice, SyncStatus, SkillUpdateInfo, SkillUpdateResult,
        AppUpdateInfo, AppUpdateInstallResult,
    },
    service::AppService,
    store::PendingHubSkill,
    variant_verification::{ManualVerdict, VerificationOutcome, VerifyRequest},
};
use tauri::State;

async fn run_blocking<T, F>(task: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> AppResult<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| AppError::Message(format!("后台任务失败: {}", error)))?
}

/// 桌面本人的写入：不需要确认码，但与 CLI、MCP 的维护操作互斥。
async fn run_change<T, F>(
    locations: crate::legacy_migration::LegacyLocations,
    task: F,
) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> AppResult<T> + Send + 'static,
{
    run_blocking(move || exclusive(&locations, task)).await
}

#[tauri::command]
pub async fn get_initial_data(service: State<'_, AppService>) -> AppResult<InitialData> {
    let service = service.inner().clone();
    run_blocking(move || service.get_initial_data()).await
}

#[tauri::command]
pub async fn import_skill_upload(
    file_name: String,
    files: Vec<ImportSkillFile>,
    target_agent_ids: Vec<String>,
    conflict_policy: ConflictPolicy,
    to_hub: Option<bool>,
    service: State<'_, AppService>,
) -> AppResult<ImportSkillResult> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || {
        service.import_uploaded_files(
            &file_name,
            &files,
            &target_agent_ids,
            conflict_policy,
            to_hub.unwrap_or(true),
        )
    })
    .await
}

#[tauri::command]
pub fn detect_agents(service: State<AppService>) -> AppResult<Vec<AgentProfile>> {
    service.detect_agents()
}

#[tauri::command]
pub fn list_agents(service: State<AppService>) -> AppResult<Vec<AgentProfile>> {
    service.list_saved_agents()
}

#[tauri::command]
pub fn list_harness_presets(service: State<AppService>) -> AppResult<Vec<HarnessPreset>> {
    service.list_harness_presets()
}

#[tauri::command(async)]
pub fn add_agent(profile: AgentProfile, service: State<AppService>) -> AppResult<AgentProfile> {
    exclusive(&service.locations()?, || {
        service.add_agent(profile)
    })
}

#[tauri::command(async)]
pub fn remove_agent(agent_id: String, service: State<AppService>) -> AppResult<()> {
    exclusive(&service.locations()?, || {
        service.remove_agent(&agent_id)
    })
}

#[tauri::command]
pub async fn get_harness_verification(
    agent_id: String,
    skill: Option<String>,
    service: State<'_, AppService>,
) -> AppResult<HarnessVerification> {
    let service = service.inner().clone();
    run_blocking(move || service.harness_verification(&agent_id, skill.as_deref())).await
}

#[tauri::command]
pub async fn record_harness_verification(
    agent_id: String,
    skill: Option<String>,
    result: String,
    note: Option<String>,
    service: State<'_, AppService>,
) -> AppResult<HarnessVerification> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || {
        service.record_harness_verification(&agent_id, skill.as_deref(), &result, note)
    })
    .await
}

#[tauri::command]
pub async fn scan_agent_skills(service: State<'_, AppService>) -> AppResult<Vec<GroupedSkill>> {
    let service = service.inner().clone();
    run_blocking(move || service.scan_agent_skills()).await
}

#[tauri::command]
pub fn read_agent_skill_readme(
    skill_path: String,
    service: State<AppService>,
) -> AppResult<Option<String>> {
    service.read_agent_skill_readme(&skill_path)
}

#[tauri::command]
pub async fn sync_grouped_skill(
    title: String,
    source_agent_id: Option<String>,
    target_agent_ids: Vec<String>,
    conflict_policy: ConflictPolicy,
    to_hub: Option<bool>,
    service: State<'_, AppService>,
) -> AppResult<Vec<InstallResult>> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || {
        service.sync_grouped_skill(
            &title,
            source_agent_id.as_deref(),
            target_agent_ids,
            conflict_policy,
            to_hub.unwrap_or(true),
        )
    })
    .await
}

#[tauri::command]
pub async fn set_hub_skill_targets(
    title: String, target_agent_ids: Vec<String>, service: State<'_, AppService>,
) -> AppResult<Vec<InstallResult>> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || service.set_hub_skill_targets(&title, &target_agent_ids)).await
}

#[tauri::command]
pub fn list_pending_hub_skills(service: State<AppService>) -> AppResult<Vec<PendingHubSkill>> {
    service.list_pending_hub_skills()
}

#[tauri::command]
pub fn acknowledge_pending_hub_skills(keys: Vec<String>, service: State<AppService>) -> AppResult<()> {
    service.acknowledge_pending_hub_skills(&keys)
}

#[tauri::command(async)]
pub fn uninstall_skill(
    skill_id: String,
    agent_id: String,
    service: State<AppService>,
) -> AppResult<()> {
    exclusive(&service.locations()?, || {
        service.uninstall_skill(&skill_id, &agent_id)
    })
}

#[tauri::command(async)]
pub fn uninstall_skill_from_agents(
    skill_id: String,
    agent_ids: Vec<String>,
    service: State<AppService>,
) -> AppResult<()> {
    exclusive(&service.locations()?, || {
        service.uninstall_skill_from_agents(&skill_id, &agent_ids)
    })
}

#[tauri::command(async)]
pub fn rollback_last(
    agent_id: String,
    skill_id: String,
    service: State<AppService>,
) -> AppResult<()> {
    exclusive(&service.locations()?, || {
        service.rollback_last(&agent_id, &skill_id)
    })
}

#[tauri::command(async)]
pub fn repair_claude_cowork_manifest(
    agent_id: String,
    service: State<AppService>,
) -> AppResult<ImportSkillResult> {
    exclusive(&service.locations()?, || {
        service.repair_claude_cowork_manifest(&agent_id)
    })
}

#[tauri::command]
pub fn toggle_no_full_coverage(title: String, service: State<AppService>) -> AppResult<bool> {
    service.toggle_no_full_coverage(&title)
}

#[tauri::command]
pub fn toggle_no_full_coverage_mcp(title: String, service: State<AppService>) -> AppResult<bool> {
    service.toggle_no_full_coverage_mcp(&title)
}

#[tauri::command(async)]
pub fn set_skill_tags(
    title: String,
    tags: Vec<String>,
    service: State<AppService>,
) -> AppResult<Vec<String>> {
    exclusive(&service.locations()?, || {
        service.set_skill_tags(&title, tags)
    })
}

#[tauri::command(async)]
pub fn set_agent_tags(
    agent_id: String,
    tags: Vec<String>,
    service: State<AppService>,
) -> AppResult<Vec<String>> {
    exclusive(&service.locations()?, || {
        service.set_agent_tags(&agent_id, tags)
    })
}

#[tauri::command]
pub fn list_catalog_sources(service: State<AppService>) -> AppResult<Vec<CatalogSource>> {
    service.list_catalog_sources()
}

#[tauri::command]
pub fn save_catalog_source(
    source: CatalogSource,
    service: State<AppService>,
) -> AppResult<CatalogSource> {
    service.save_catalog_source(source)
}

#[tauri::command]
pub async fn refresh_catalog_source(
    source_id: String,
    service: State<'_, AppService>,
) -> AppResult<CatalogRefreshResult> {
    let service = service.inner().clone();
    run_blocking(move || service.refresh_catalog_source(&source_id)).await
}

#[tauri::command]
pub async fn start_catalog_refresh(
    source_id: String,
    safety_mode: CatalogSafetyMode,
    service: State<'_, AppService>,
) -> AppResult<CatalogRefreshStatus> {
    let service = service.inner().clone();
    run_blocking(move || service.start_catalog_refresh(&source_id, safety_mode)).await
}

#[tauri::command]
pub fn get_catalog_refresh_status(
    source_id: String,
    safety_mode: CatalogSafetyMode,
    service: State<AppService>,
) -> AppResult<CatalogRefreshStatus> {
    service.get_catalog_refresh_status(&source_id, safety_mode)
}

#[tauri::command]
pub fn cancel_catalog_refresh(
    source_id: String,
    safety_mode: CatalogSafetyMode,
    service: State<AppService>,
) -> AppResult<CatalogRefreshStatus> {
    service.cancel_catalog_refresh(&source_id, safety_mode)
}

#[tauri::command]
pub async fn search_catalog_skills(
    query: Option<String>,
    sort: CatalogSort,
    filters: CatalogFilters,
    page: Option<usize>,
    page_size: Option<usize>,
    service: State<'_, AppService>,
) -> AppResult<CatalogSearchResult> {
    let service = service.inner().clone();
    run_blocking(move || {
        service.search_catalog_skills(query.as_deref(), sort, filters, page, page_size)
    })
    .await
}

#[tauri::command]
pub async fn install_catalog_skill(
    catalog_skill_id: String,
    target_agent_ids: Vec<String>,
    conflict_policy: ConflictPolicy,
    to_hub: Option<bool>,
    service: State<'_, AppService>,
) -> AppResult<Vec<InstallResult>> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || {
        service.install_catalog_skill(
            &catalog_skill_id,
            target_agent_ids,
            conflict_policy,
            to_hub.unwrap_or(true),
        )
    })
    .await
}

// ── Skills 同步 Commands ──────────────────────────────────────────────

#[tauri::command]
pub fn sync_get_config(service: State<AppService>) -> AppResult<SyncConfig> {
    service.sync_get_config()
}

#[tauri::command]
pub fn sync_set_config(
    config: SyncConfig,
    secret_access_key: Option<String>,
    encrypt_password: Option<String>,
    service: State<AppService>,
) -> AppResult<SyncConfig> {
    service.sync_set_config(config, secret_access_key, encrypt_password)
}

#[tauri::command]
pub async fn sync_now(service: State<'_, AppService>) -> AppResult<SyncStatus> {
    let service = service.inner().clone();
    run_blocking(move || service.sync_now()).await
}

#[tauri::command]
pub fn sync_status(service: State<AppService>) -> AppResult<SyncStatus> {
    service.sync_status()
}

#[tauri::command]
pub fn sync_list_conflicts(service: State<AppService>) -> AppResult<Vec<SyncConflict>> {
    service.sync_list_conflicts()
}

#[tauri::command]
pub fn sync_resolve_conflict(
    skill_id: String,
    choice: SyncConflictChoice,
    service: State<AppService>,
) -> AppResult<SyncStatus> {
    service.sync_resolve_conflict(&skill_id, choice)
}

#[tauri::command]
pub fn sync_test_connection(
    config: SyncConfig,
    service: State<AppService>,
) -> AppResult<String> {
    service.sync_test_connection(config)
}

#[tauri::command]
pub async fn sync_gc(service: State<'_, AppService>) -> AppResult<usize> {
    let service = service.inner().clone();
    run_blocking(move || service.sync_gc()).await
}

// ── MCP Commands ──────────────────────────────────────────────────────

#[tauri::command]
pub fn scan_mcp_servers(
    service: State<AppService>,
) -> AppResult<(Vec<GroupedMcpServer>, Vec<String>)> {
    let agents = service.list_agents()?;
    service.mcp().scan_mcp_servers(&agents)
}

#[tauri::command(async)]
pub fn add_mcp_server(
    agent_ids: Vec<String>,
    config: McpServerConfig,
    conflict_policy: ConflictPolicy,
    service: State<AppService>,
) -> AppResult<Vec<McpOperationResult>> {
    exclusive(&service.locations()?, || {
        let agents = service.list_agents()?;
        service
            .mcp()
            .add_mcp_server(&agents, &agent_ids, &config, conflict_policy)
    })
}

#[tauri::command(async)]
pub fn update_mcp_server(
    agent_id: String,
    original_name: String,
    config: McpServerConfig,
    service: State<AppService>,
) -> AppResult<McpOperationResult> {
    exclusive(&service.locations()?, || {
        let agents = service.list_agents()?;
        service
            .mcp()
            .update_mcp_server(&agents, &agent_id, &original_name, &config)
    })
}

#[tauri::command(async)]
pub fn remove_mcp_server(
    agent_id: String,
    name: String,
    service: State<AppService>,
) -> AppResult<McpOperationResult> {
    exclusive(&service.locations()?, || {
        let agents = service.list_agents()?;
        service.mcp().remove_mcp_server(&agents, &agent_id, &name)
    })
}

#[tauri::command(async)]
pub fn toggle_mcp_server(
    agent_id: String,
    name: String,
    disabled: bool,
    service: State<AppService>,
) -> AppResult<McpOperationResult> {
    exclusive(&service.locations()?, || {
        let agents = service.list_agents()?;
        service
            .mcp()
            .toggle_mcp_server(&agents, &agent_id, &name, disabled)
    })
}

#[tauri::command(async)]
pub fn sync_mcp_server(
    server_name: String,
    source_agent_id: String,
    target_agent_ids: Vec<String>,
    conflict_policy: ConflictPolicy,
    service: State<AppService>,
) -> AppResult<Vec<McpOperationResult>> {
    exclusive(&service.locations()?, || {
        let agents = service.list_agents()?;
        service.mcp().sync_mcp_server(
            &agents,
            &server_name,
            &source_agent_id,
            &target_agent_ids,
            conflict_policy,
        )
    })
}

#[tauri::command(async)]
pub fn remove_mcp_server_from_agents(
    server_name: String,
    agent_ids: Vec<String>,
    service: State<AppService>,
) -> AppResult<Vec<McpOperationResult>> {
    exclusive(&service.locations()?, || {
        let agents = service.list_agents()?;
        service
            .mcp()
            .remove_mcp_server_from_agents(&agents, &server_name, &agent_ids)
    })
}

#[tauri::command]
pub fn list_library_mcp_servers(
    service: State<AppService>,
) -> AppResult<Vec<crate::mcp_library::StoredServerView>> {
    service.list_library_mcp_servers()
}

#[tauri::command(async)]
pub fn fill_library_mcp_server(
    name: String,
    secrets: std::collections::BTreeMap<String, String>,
    local_paths: std::collections::BTreeMap<String, String>,
    service: State<AppService>,
) -> AppResult<crate::mcp_library::FillOutcome> {
    exclusive(&service.locations()?, || {
        service.fill_library_mcp_server(&name, secrets, local_paths)
    })
}

#[tauri::command]
pub fn scan_mcp_import_candidates(
    service: State<AppService>,
) -> AppResult<crate::mcp_library::McpScanResult> {
    let (candidates, warnings) = service.scan_mcp_import_candidates()?;
    Ok(crate::mcp_library::McpScanResult {
        candidates: candidates.iter().map(Into::into).collect(),
        warnings,
    })
}

#[tauri::command(async)]
pub fn import_mcp_servers(
    selections: Vec<crate::mcp_library::McpImportSelection>,
    service: State<AppService>,
) -> AppResult<crate::mcp_library::ImportOutcome> {
    exclusive(&service.locations()?, || {
        let selections: Vec<(String, Option<String>)> = selections
            .into_iter()
            .map(|selection| (selection.id, selection.rename))
            .collect();
        service.import_mcp_servers(&selections)
    })
}

#[tauri::command(async)]
pub fn add_library_mcp_servers(
    text: String,
    service: State<AppService>,
) -> AppResult<crate::mcp_library::ImportOutcome> {
    exclusive(&service.locations()?, || {
        service.add_library_mcp_servers(&text)
    })
}

// ── 远程源码与外部 Agent 集成 Commands ─────────────────────────────────────

#[tauri::command]
pub async fn inspect_remote_source(
    url: String,
    service: State<'_, AppService>,
) -> AppResult<RemoteSourceInspection> {
    let service = service.inner().clone();
    run_blocking(move || service.inspect_remote_source(&url)).await
}

#[tauri::command]
pub async fn install_remote_source(
    options: RemoteInstallOptions,
    service: State<'_, AppService>,
) -> AppResult<RemoteInstallResult> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || service.install_remote_source(options)).await
}

#[tauri::command(async)]
pub fn install_remote_mcp(
    options: RemoteMcpInstallOptions,
    service: State<AppService>,
) -> AppResult<Vec<McpOperationResult>> {
    exclusive(&service.locations()?, || {
        service.install_remote_mcp(options)
    })
}

#[tauri::command]
pub fn get_self_executable_path() -> AppResult<String> {
    let exe = std::env::current_exe()
        .map_err(|e| AppError::Message(format!("获取程序路径失败: {}", e)))?;
    Ok(exe.to_string_lossy().to_string())
}

// ── 更新 Commands ─────────────────────────────────────────────────────

#[tauri::command]
pub async fn check_skill_updates(service: State<'_, AppService>) -> AppResult<Vec<SkillUpdateInfo>> {
    let service = service.inner().clone();
    run_blocking(move || service.check_skill_updates()).await
}

#[tauri::command]
pub async fn update_skills_from_source(
    dir_names: Vec<String>,
    service: State<'_, AppService>,
) -> AppResult<Vec<SkillUpdateResult>> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || service.update_skills_from_source(&dir_names)).await
}

#[tauri::command]
pub fn get_app_version() -> String {
    crate::app_update::current_version().to_string()
}

#[tauri::command]
pub async fn check_app_update() -> AppResult<AppUpdateInfo> {
    run_blocking(crate::app_update::check_app_update).await
}

#[tauri::command]
pub async fn install_app_update() -> AppResult<AppUpdateInstallResult> {
    run_blocking(crate::app_update::install_app_update).await
}

#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    app.restart();
}

#[tauri::command(async)]
pub fn register_self_as_mcp(
    target_agent_ids: Vec<String>,
    service: State<AppService>,
) -> AppResult<Vec<McpOperationResult>> {
    exclusive(&service.locations()?, || {
        service.register_self_as_mcp(&target_agent_ids)
    })
}

/// 迁移预览模式：只提供 `get_migration_preview`，绝不构造 AppService。
pub mod migration_mode {
    use super::run_blocking;
    use crate::{
        error::{AppError, AppResult},
        legacy_migration::{prepare_preview, LegacyLocations, MigrationStartup},
        library::{confirm_migration as confirm_library_migration, ConfirmRequest, ConflictChoice},
    };
    use std::{collections::HashMap, sync::Arc};

    /// 迁移预览模式的共享状态；`lock` 串行化 React StrictMode 的重复调用（第二次复用同一备份）。
    pub struct MigrationModeState {
        pub locations: LegacyLocations,
        pub lock: std::sync::Mutex<()>,
        pub notice: Option<String>,
    }

    /// 备份并生成预览；备份失败原样向上传播。
    pub(crate) async fn run(state: Arc<MigrationModeState>) -> AppResult<MigrationStartup> {
        run_blocking(move || {
            let _guard = state
                .lock
                .lock()
                .map_err(|_| AppError::Message("迁移预览锁失效".to_string()))?;
            let preview = prepare_preview(&state.locations)?;
            Ok(MigrationStartup::Ready {
                preview,
                notice: state.notice.clone(),
            })
        })
        .await
    }

    /// 迁移预览模式中的确认迁移；与预览共用同一把锁，防止重复并发写。
    pub(crate) async fn confirm(
        state: Arc<MigrationModeState>,
        preview_id: String,
        decisions: HashMap<String, String>,
    ) -> AppResult<crate::library::ConfirmOutcome> {
        run_blocking(move || {
            let _guard = state
                .lock
                .lock()
                .map_err(|_| AppError::Message("迁移确认锁失效".to_string()))?;
            let mut parsed = std::collections::BTreeMap::new();
            for (group, choice) in decisions {
                let Some(choice) = ConflictChoice::parse(&choice) else {
                    return Err(AppError::Message(format!(
                        "非法的同名组选择：{choice}（可选 history、variant、separate）"
                    )));
                };
                parsed.insert(group, choice);
            }
            let request = ConfirmRequest {
                preview_id,
                decisions: parsed,
            };
            crate::change_gate::exclusive(&state.locations, || {
                confirm_library_migration(&state.locations, &request)
            })
        })
        .await
    }
}

/// 正常模式：恒为 NotNeeded，绝不调用 prepare_preview。
pub mod normal_mode {
    use crate::{error::AppResult, legacy_migration::MigrationStartup};

    pub(crate) fn not_needed(notice: Option<String>) -> AppResult<MigrationStartup> {
        Ok(MigrationStartup::NotNeeded { notice })
    }
}

/// 桌面启动模式：两种模式都 manage 此枚举，`get_migration_preview` 按模式分派。
/// （tauri 宏禁止同名命令共存且不支持 Option<State>，故以单一命令按启动模式分派。）
pub enum MigrationStartupMode {
    Migration(std::sync::Arc<migration_mode::MigrationModeState>),
    Normal {
        locations: crate::legacy_migration::LegacyLocations,
        notice: Option<String>,
    },
}

fn normal_library_sync_locations(
    mode: &MigrationStartupMode,
) -> AppResult<crate::legacy_migration::LegacyLocations> {
    match mode {
        MigrationStartupMode::Migration(_) => Err(AppError::Message(
            "迁移预览模式下不可用".to_string(),
        )),
        MigrationStartupMode::Normal { locations, .. } => Ok(locations.clone()),
    }
}

/// 唯一的 `get_migration_preview` 命令：迁移预览模式备份并生成预览；正常模式恒为 NotNeeded，绝不调用 prepare_preview。
#[tauri::command]
pub async fn get_migration_preview(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::legacy_migration::MigrationStartup> {
    match mode.inner() {
        MigrationStartupMode::Migration(state) => migration_mode::run(state.clone()).await,
        MigrationStartupMode::Normal { notice, .. } => normal_mode::not_needed(notice.clone()),
    }
}

/// 迁移预览模式确认迁移；正常模式调用属于界面错误。
#[tauri::command]
pub async fn confirm_migration(
    preview_id: String,
    decisions: std::collections::HashMap<String, String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library::ConfirmOutcome> {
    match mode.inner() {
        MigrationStartupMode::Migration(state) => {
            migration_mode::confirm(state.clone(), preview_id, decisions).await
        }
        MigrationStartupMode::Normal { .. } => Err(AppError::Message(
            "当前不是迁移预览模式，无法确认迁移".to_string(),
        )),
    }
}

/// 正常模式资源库迁移状态。
#[tauri::command]
pub async fn get_migration_status(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library::MigrationStatus> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(state) => state.locations.clone(),
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || Ok(crate::library::migration_status(&locations))).await
}

/// 正常模式下列出资源库 Skill。
#[tauri::command]
pub async fn list_library_skills(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<LibraryListing> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || crate::library_revisions::list_library(&locations)).await
}

/// 正常模式下查看资源库 Skill 详情。
#[tauri::command]
pub async fn get_library_skill(
    name: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<LibrarySkillEntry> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || crate::library_revisions::show_library_skill(&locations, &name)).await
}

/// 正常模式下按目标验证资源库修订。
#[tauri::command]
pub async fn verify_library_revision(
    revision: String,
    target: String,
    manual_result: Option<String>,
    note: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<VerificationOutcome> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_change(locations.clone(), move || {
        crate::variant_verification::verify_revision(
            &locations,
            &VerifyRequest {
                revision,
                target,
                manual: manual_result.map(|result| ManualVerdict { result, note }),
            },
        )
    })
    .await
}

fn draft_locations(
    mode: &MigrationStartupMode,
) -> AppResult<crate::legacy_migration::LegacyLocations> {
    match mode {
        MigrationStartupMode::Migration(_) => {
            Err(AppError::Message("迁移预览模式下不可用".to_string()))
        }
        MigrationStartupMode::Normal { locations, .. } => Ok(locations.clone()),
    }
}

fn sweep_drafts_or_default(locations: &crate::legacy_migration::LegacyLocations) -> SweepReport {
    crate::library_drafts::sweep_drafts(locations, crate::library_drafts::draft_now())
        .unwrap_or_default()
}

/// 正常模式下列出草稿，并执行过期提醒与清理。
#[tauri::command]
pub async fn list_drafts(mode: State<'_, MigrationStartupMode>) -> AppResult<DraftListOutcome> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || {
        let sweep = sweep_drafts_or_default(&locations);
        crate::library_drafts::list_drafts(&locations, crate::library_drafts::draft_now(), sweep)
    })
    .await
}

/// 正常模式下查看草稿详情。
#[tauri::command]
pub async fn get_draft(id: String, mode: State<'_, MigrationStartupMode>) -> AppResult<DraftShow> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || {
        let _ = sweep_drafts_or_default(&locations);
        crate::library_drafts::show_draft(&locations, &id, crate::library_drafts::draft_now())
    })
    .await
}

/// 正常模式下从资源库修订复制草稿。
#[tauri::command]
pub async fn create_draft(
    revision: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<DraftDetail> {
    let locations = draft_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let _ = sweep_drafts_or_default(&locations);
        crate::library_drafts::create_from_revision(&locations, &revision)
    })
    .await
}

/// 正常模式下导入文件夹为草稿。
#[tauri::command]
pub async fn import_draft(
    folder: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<DraftDetail> {
    let locations = draft_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let _ = sweep_drafts_or_default(&locations);
        crate::library_drafts::import_folder(&locations, std::path::Path::new(&folder))
    })
    .await
}

/// 正常模式下验证草稿当前内容。
#[tauri::command]
pub async fn verify_draft(
    id: String,
    target: String,
    manual_result: Option<String>,
    note: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<VerificationOutcome> {
    let locations = draft_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let _ = sweep_drafts_or_default(&locations);
        crate::library_drafts::verify_draft(
            &locations,
            &id,
            &target,
            manual_result.map(|result| ManualVerdict { result, note }),
        )
    })
    .await
}

/// 正常模式下把通过验证的草稿入库。
#[tauri::command]
pub async fn promote_draft(
    id: String,
    skill: Option<String>,
    variant: Option<String>,
    targets: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<PromoteOutcome> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || {
        let _ = sweep_drafts_or_default(&locations);
        let request = PromoteRequest {
            id,
            skill,
            variant,
            targets,
        };
        let outcome = exclusive(&locations, || {
            crate::library_drafts::promote_draft(&locations, &request)
        })?;
        let _ = crate::library_ai_classify::classify_after_ingest(
            &locations,
            &outcome.skill,
            &outcome.revision,
        );
        Ok(outcome)
    })
    .await
}

/// 正常模式下列出本机 Harness 与资源库独立安装记录。
#[tauri::command]
pub async fn list_library_installs(
    skill: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<InstallListing> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || crate::library_install::list_installs(&locations, skill.as_deref())).await
}

/// 正常模式下只读生成统一分发预览。
#[tauri::command]
pub async fn preview_distribution(
    skill: String,
    targets: Vec<String>,
    removes: Vec<String>,
    replaces: Option<Vec<String>>,
    choices: std::collections::BTreeMap<String, String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<DistributionPreview> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || {
        crate::distribution::preview_distribution(
            &locations,
            &crate::distribution::DistributionRequest {
                skill,
                targets,
                removes,
                replaces: replaces.unwrap_or_default(),
                choices: choices.into_iter().collect(),
                preview_id: None,
                select: Vec::new(),
                deselect: Vec::new(),
            },
        )
    })
    .await
}

/// 正常模式下按预览编号确认统一分发。
#[tauri::command]
pub async fn confirm_distribution(
    skill: String,
    targets: Vec<String>,
    removes: Vec<String>,
    replaces: Option<Vec<String>>,
    choices: std::collections::BTreeMap<String, String>,
    preview_id: String,
    select: Vec<String>,
    deselect: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<DistributionPreview> {
    let locations = draft_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::distribution::confirm_distribution(
            &locations,
            &crate::distribution::DistributionRequest {
                skill,
                targets,
                removes,
                replaces: replaces.unwrap_or_default(),
                choices: choices.into_iter().collect(),
                preview_id: Some(preview_id),
                select,
                deselect,
            },
        )
    })
    .await
}

/// 正常模式下只读预览 MCP 分发。
#[tauri::command]
pub async fn preview_mcp_distribution(
    targets: Vec<String>,
    removes: Vec<String>,
    service: State<'_, AppService>,
) -> AppResult<crate::mcp_distribution::McpDistributionOutput> {
    let service = service.inner().clone();
    run_blocking(move || {
        crate::mcp_distribution::preview_mcp_distribution(&service, &targets, &removes)
    })
    .await
}

/// 正常模式下按预览编号确认 MCP 分发。
#[tauri::command]
pub async fn confirm_mcp_distribution(
    targets: Vec<String>,
    removes: Vec<String>,
    preview_id: String,
    select: Vec<String>,
    deselect: Vec<String>,
    service: State<'_, AppService>,
) -> AppResult<crate::mcp_distribution::McpDistributionOutput> {
    let service = service.inner().clone();
    run_change(service.locations()?, move || {
        crate::mcp_distribution::confirm_mcp_distribution(
            &service,
            &targets,
            &removes,
            &preview_id,
            &select,
            &deselect,
        )
    })
    .await
}

/// 正常模式下列出 Harness 分类持续关联。
#[tauri::command]
pub async fn list_harness_category_links(
    target: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || {
        crate::harness_category_links::list_links(&locations, target.as_deref())
    })
    .await
}

/// 正常模式下添加 Harness 分类持续关联；只写 harness-tags.json，不动 Harness。
#[tauri::command]
pub async fn link_harness_categories(
    target: String,
    categories: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::harness_category_links::link_categories(&locations, &target, &categories)
    })
    .await
}

/// 正常模式下移除 Harness 分类持续关联；只写 harness-tags.json，不动 Harness。
#[tauri::command]
pub async fn unlink_harness_categories(
    target: String,
    categories: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::harness_category_links::unlink_categories(&locations, &target, &categories)
    })
    .await
}

/// 正常模式下手动保留安装；只写 harness-tags.json，不动 Harness。
#[tauri::command]
pub async fn keep_library_install(
    skill: String,
    target: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::harness_category_links::keep_install(&locations, &skill, &target)
    })
    .await
}

/// 正常模式下取消手动保留；只写 harness-tags.json，不动 Harness。
#[tauri::command]
pub async fn unkeep_library_install(
    skill: String,
    target: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::harness_category_links::unkeep_install(&locations, &skill, &target)
    })
    .await
}

/// 正常模式下只读生成关联分类分发预览。
#[tauri::command]
pub async fn preview_link_distribution(
    targets: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || {
        crate::harness_category_links::preview_link_distribution(
            &locations,
            &crate::harness_category_links::LinkDistributionRequest {
                targets,
                preview_id: None,
                select: Vec::new(),
                deselect: Vec::new(),
            },
        )
    })
    .await
}

/// 正常模式下按预览编号确认关联分类分发。
#[tauri::command]
pub async fn confirm_link_distribution(
    targets: Vec<String>,
    preview_id: String,
    select: Vec<String>,
    deselect: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::harness_category_links::confirm_link_distribution(
            &locations,
            &crate::harness_category_links::LinkDistributionRequest {
                targets,
                preview_id: Some(preview_id),
                select,
                deselect,
            },
        )
    })
    .await
}

/// 正常模式下列出内置维护 Skill 与各 Harness 的安装状态。
#[tauri::command]
pub async fn list_maintenance_skills(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::maintenance_skills::MaintenanceSkillList> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || crate::maintenance_skills::list(&locations)).await
}

/// 正常模式下只读预览维护 Skill 的安装、升级与移除。
#[tauri::command]
pub async fn preview_maintenance_skills(
    targets: Vec<String>,
    removes: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::maintenance_skills::MaintenancePreview> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || {
        crate::maintenance_skills::preview(
            &locations,
            &crate::maintenance_skills::MaintenanceRequest {
                targets,
                removes,
                ..Default::default()
            },
        )
    })
    .await
}

/// 正常模式下按预览编号确认维护 Skill 的安装、升级与移除。
#[tauri::command]
pub async fn confirm_maintenance_skills(
    targets: Vec<String>,
    removes: Vec<String>,
    preview_id: String,
    select: Vec<String>,
    deselect: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::maintenance_skills::MaintenancePreview> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::maintenance_skills::confirm(
            &locations,
            &crate::maintenance_skills::MaintenanceRequest {
                targets,
                removes,
                preview_id: Some(preview_id),
                select,
                deselect,
            },
        )
    })
    .await
}

/// 正常模式下只读列出本机修改、资源库直改与备份。
#[tauri::command]
pub async fn list_local_edits(
    skill: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || {
        let listing = crate::local_edits::list_local_edits(&locations, skill.as_deref())?;
        Ok(serde_json::to_value(listing)?)
    })
    .await
}

/// 正常模式下把本机修改转为本机自管。
#[tauri::command]
pub async fn keep_local_edit(
    skill: String,
    target: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let outcome = crate::local_edits::keep_local_edit(&locations, &skill, &target)?;
        Ok(serde_json::to_value(outcome)?)
    })
    .await
}

/// 正常模式下把本机修改存回待验证草稿。
#[tauri::command]
pub async fn save_local_edit(
    skill: String,
    target: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let outcome = crate::local_edits::save_local_edit(&locations, &skill, &target)?;
        Ok(serde_json::to_value(outcome)?)
    })
    .await
}

/// 正常模式下把被直接修改的资源库修订导入为草稿。
#[tauri::command]
pub async fn import_modified_revision(
    revision: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let outcome = crate::local_edits::import_modified_revision(&locations, &revision)?;
        Ok(serde_json::to_value(outcome)?)
    })
    .await
}

/// 正常模式下只读预览资源库直改恢复。
#[tauri::command]
pub async fn preview_revision_restore(
    revision: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || {
        let preview = crate::local_edits::preview_revision_restore(&locations, &revision)?;
        Ok(serde_json::to_value(preview)?)
    })
    .await
}

/// 正常模式下按预览编号确认资源库直改恢复。
#[tauri::command]
pub async fn confirm_revision_restore(
    revision: String,
    preview_id: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let outcome =
            crate::local_edits::confirm_revision_restore(&locations, &revision, &preview_id)?;
        Ok(serde_json::to_value(outcome)?)
    })
    .await
}

/// 正常模式下只读生成固定、取消固定、回退或批量更新预览。
#[tauri::command]
pub async fn preview_install_versions(
    operation: VersionOperation,
    skills: Vec<String>,
    targets: Vec<String>,
    version: Option<String>,
    revision: Option<String>,
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<VersionPreview> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || {
        crate::install_versions::preview_versions(
            &locations,
            &crate::install_versions::VersionRequest {
                operation,
                skills,
                targets,
                version,
                revision,
                preview_id,
                select,
                deselect,
            },
        )
    })
    .await
}

/// 正常模式下按预览编号确认固定、取消固定、回退或批量更新。
#[tauri::command]
pub async fn confirm_install_versions(
    operation: VersionOperation,
    skills: Vec<String>,
    targets: Vec<String>,
    version: Option<String>,
    revision: Option<String>,
    preview_id: String,
    select: Vec<String>,
    deselect: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<VersionPreview> {
    let locations = draft_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::install_versions::confirm_versions(
            &locations,
            &crate::install_versions::VersionRequest {
                operation,
                skills,
                targets,
                version,
                revision,
                preview_id: Some(preview_id),
                select,
                deselect,
            },
        )
    })
    .await
}

/// 正常模式下只读检查资源库 Skill 的上游更新。
#[tauri::command]
pub async fn preview_library_upstream(
    skills: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_upstream::UpstreamPreview> {
    let locations = draft_locations(mode.inner())?;
    run_blocking(move || {
        crate::library_upstream::preview_upstream(
            &locations,
            &crate::library_upstream::UpstreamRequest {
                skills,
                preview_id: None,
                select: Vec::new(),
                deselect: Vec::new(),
            },
        )
    })
    .await
}

/// 正常模式下按预览编号确认所选上游更新。
#[tauri::command]
pub async fn confirm_library_upstream(
    skills: Vec<String>,
    preview_id: String,
    select: Vec<String>,
    deselect: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_upstream::UpstreamPreview> {
    let locations = draft_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::library_upstream::confirm_upstream(
            &locations,
            &crate::library_upstream::UpstreamRequest {
                skills,
                preview_id: Some(preview_id),
                select,
                deselect,
            },
        )
    })
    .await
}

/// 正常模式下读取资源库修订中的文本文件预览。
#[tauri::command]
pub async fn read_library_revision_file(
    revision: String,
    path: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<RevisionFileText> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || crate::library_revisions::read_revision_file(&locations, &revision, &path))
        .await
}

/// 正常模式下查看资源库 Skill 的版本历史。
#[tauri::command]
pub async fn get_library_skill_history(
    name: String,
    variant: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_recommend::LibraryHistory> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || {
        crate::library_recommend::library_history(&locations, &name, variant.as_deref())
    })
    .await
}

/// 正常模式下手动改选一个变体的推荐版本：只写资源库索引，不动 Harness。
#[tauri::command]
pub async fn set_library_recommended(
    name: String,
    variant: Option<String>,
    version: Option<String>,
    revision: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_recommend::RecommendOutcome> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_change(locations.clone(), move || {
        crate::library_recommend::set_recommended(
            &locations,
            &crate::library_recommend::RecommendRequest {
                skill: name,
                variant,
                version,
                revision,
            },
        )
    })
    .await
}

/// 正常模式下扫描统一导入来源。
#[tauri::command]
pub async fn scan_library_import(
    source: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<ImportScan> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || crate::library_import::scan_import(&locations, &source)).await
}

/// 正常模式下扫描各 Harness 中尚未管理的技能。
#[tauri::command]
pub async fn scan_harness_skills(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<HarnessScan> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || crate::harness_takeover::scan_harness(&locations)).await
}

/// 正常模式下接管勾选的 Harness 技能。
#[tauri::command]
pub async fn take_over_harness_skills(
    ids: Vec<String>,
    decisions: Option<Vec<ImportDecision>>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<TakeoverOutcome> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    let decisions = decisions.unwrap_or_default();
    run_change(locations.clone(), move || crate::harness_takeover::take_over(&locations, &ids, &decisions)).await
}

/// 正常模式下导入统一来源中勾选的技能。
#[tauri::command]
pub async fn import_library_skills(
    source: String,
    paths: Vec<String>,
    decisions: Option<Vec<ImportDecision>>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<ImportOutcome> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    let decisions = decisions.unwrap_or_default();
    run_blocking(move || {
        let outcome = exclusive(&locations, || {
            crate::library_import::import_selected(&locations, &source, &paths, &decisions)
        })?;
        for item in &outcome.imported {
            let _ = crate::library_ai_classify::classify_after_ingest(
                &locations,
                &item.outcome.skill,
                &item.outcome.revision,
            );
        }
        Ok(outcome)
    })
    .await
}

/// 正常模式下只读比较统一来源中的同名技能。
#[tauri::command]
pub async fn compare_library_import(
    source: String,
    paths: Option<Vec<String>>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<CompareOutcome> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message("迁移预览模式下不可用".to_string()));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || {
        crate::library_import::compare_import(&locations, &source, paths.as_deref())
    })
    .await
}

fn category_locations(
    mode: &MigrationStartupMode,
) -> AppResult<crate::legacy_migration::LegacyLocations> {
    match mode {
        MigrationStartupMode::Migration(_) => {
            Err(AppError::Message("迁移预览模式下不可用".to_string()))
        }
        MigrationStartupMode::Normal { locations, .. } => Ok(locations.clone()),
    }
}

/// 正常模式下列出分类与计数。
#[tauri::command]
pub async fn list_library_categories(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_categories::CategoryListing> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || crate::library_categories::list_categories(&locations)).await
}

/// 正常模式下新增分类。
#[tauri::command]
pub async fn add_library_category(
    name: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_categories::add_category(&locations, &name)).await
}

/// 正常模式下重命名分类。
#[tauri::command]
pub async fn rename_library_category(
    from: String,
    to: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_categories::rename_category(&locations, &from, &to)).await
}

/// 正常模式下删除分类；仍被使用或有关联 Harness 且未确认时返回 confirmationRequired。
#[tauri::command]
pub async fn delete_library_category(
    name: String,
    confirmed: bool,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_categories::delete_category(&locations, &name, confirmed))
        .await
}

/// 正常模式下手动设置一个 Skill 的分类（非空即锁定，空数组清空为待分类）。
#[tauri::command]
pub async fn set_library_skill_categories(
    skill: String,
    categories: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::library_categories::set_skill_categories(&locations, &skill, &categories)
    })
    .await
}

/// 正常模式下解锁一个 Skill 的分类。
#[tauri::command]
pub async fn unlock_library_skill_categories(
    skill: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_categories::unlock_skill_categories(&locations, &skill))
        .await
}

/// 正常模式下读取 AI 自动分类配置状态；密钥永不回显。
#[tauri::command]
pub async fn get_ai_classify_config(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_ai_classify::AiConfigView> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || crate::library_ai_classify::ai_config_status(&locations)).await
}

/// 正常模式下保存 AI 自动分类配置；密钥直接写入本机机密存储。
#[tauri::command]
pub async fn save_ai_classify_config(
    endpoint: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    clear_api_key: Option<bool>,
    clear: Option<bool>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_ai_classify::AiConfigView> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        crate::library_ai_classify::configure_ai(
            &locations,
            &crate::library_ai_classify::AiConfigOptions {
                endpoint,
                model,
                api_key,
                clear_api_key: clear_api_key.unwrap_or(false),
                clear: clear.unwrap_or(false),
                ..Default::default()
            },
        )
    })
    .await
}

/// 正常模式下列出 AI 自动分类待审项。
#[tauri::command]
pub async fn list_ai_classify_reviews(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || crate::library_ai_classify::list_reviews(&locations)).await
}

/// 正常模式下批准 AI 自动分类待审项；批准后锁定分类。
#[tauri::command]
pub async fn approve_ai_classify_review(
    skill: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_ai_classify::approve_review(&locations, &skill)).await
}

/// 正常模式下忽略 AI 自动分类待审项。
#[tauri::command]
pub async fn dismiss_ai_classify_review(
    skill: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = category_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_ai_classify::dismiss_review(&locations, &skill)).await
}

/// 正常模式下手动运行 AI 自动分类。
#[tauri::command]
pub async fn run_ai_classify(
    skills: Vec<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_ai_classify::AutoClassificationReport> {
    let locations = category_locations(mode.inner())?;
    run_blocking(move || crate::library_ai_classify::run_classify(&locations, &skills)).await
}

/// 正常模式下读取新版 S3 同步状态。
#[tauri::command]
pub async fn get_library_sync_status(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_sync::SyncStatusView> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library_sync::library_sync_status(&locations)).await
}

/// 正常模式下以桌面表单值保存新版 S3 同步配置；机密只写机密存储。
#[tauri::command]
pub async fn save_library_sync_config(
    input: crate::library_sync::LibrarySyncConfigInput,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_sync::SyncConfigView> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_sync::save_library_sync_config(&locations, input)).await
}

/// 正常模式下用桌面表单值测试新版 S3 连接，不保存任何输入。
#[tauri::command]
pub async fn test_library_sync_connection(
    input: crate::library_sync::LibrarySyncConfigInput,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_sync::ConnectionReport> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || {
        let connection_input = crate::library_sync::ConnectionInput {
            endpoint: input.endpoint.unwrap_or_default(),
            bucket: input.bucket.unwrap_or_default(),
            region: input.region,
            access_key_id: input.access_key_id,
            secret_access_key: input.secret_access_key,
        };
        crate::library_sync::test_connection(&locations, Some(&connection_input))
    })
    .await
}

/// 正常模式下手动执行一次新版 S3 同步。
#[tauri::command]
pub async fn run_library_sync(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_sync::SyncReport> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library_sync::run_library_sync(&locations)).await
}

/// 正常模式下记录疑似敏感修订的排除或确认决定。
#[tauri::command]
pub async fn decide_library_sync_revision(
    revision: String,
    decision: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_sync::SyncDecisionView> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let (exclude, not_sensitive) = match decision.as_str() {
            "exclude" => (true, false),
            "notSensitive" => (false, true),
            _ => {
                return Err(AppError::Message(
                    "decision 必须是 exclude 或 notSensitive".to_string(),
                ))
            }
        };
        crate::library_sync::decide_library_sync(&locations, &revision, exclude, not_sensitive)
    })
    .await
}

/// 正常模式下列出统一同步冲突清单；离线计算，不连接远端。
#[tauri::command]
pub async fn list_library_sync_conflicts(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library_sync_conflicts::SyncConflictList> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library_sync_conflicts::list_conflicts(&locations)).await
}

/// 正常模式下解决一个同步冲突；任何拒绝都是零写入。
#[tauri::command]
pub async fn resolve_library_sync_conflict(
    id: String,
    resolution: String,
    device: Option<String>,
    decide: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        let parsed = match resolution.as_str() {
            "local" => crate::library_sync_conflicts::ConflictResolution::Local,
            "remote" => crate::library_sync_conflicts::ConflictResolution::Remote(device),
            "keep" => crate::library_sync_conflicts::ConflictResolution::Keep,
            "delete" => crate::library_sync_conflicts::ConflictResolution::Delete,
            "decide" => {
                let Some(decide) = decide else {
                    return Err(AppError::Message(
                        "decide 解决方式需要同时给出 decide 参数".to_string(),
                    ));
                };
                crate::library_sync_conflicts::ConflictResolution::Decide(decide)
            }
            other => {
                return Err(AppError::Message(format!(
                    "resolution 必须是 local/remote/keep/delete/decide：{other}"
                )))
            }
        };
        let resolved = crate::library_sync_conflicts::resolve_conflict(&locations, &id, parsed)?;
        serde_json::to_value(&resolved).map_err(AppError::from)
    })
    .await
}

/// 只读回退计划：校验备份并列出仍留在 Harness 的新版安装与 MCP 写入。
#[tauri::command]
pub async fn get_migration_rollback_plan(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<crate::library::RollbackPlan> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library::rollback_plan(&locations)).await
}

/// 请求重启后执行回退；先只读验证计划，成功后只写一次性请求文件。
#[tauri::command]
pub async fn request_migration_rollback(
    app: tauri::AppHandle,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<()> {
    let locations = match mode.inner() {
        MigrationStartupMode::Migration(_) => {
            return Err(AppError::Message(
                "迁移预览模式下不能请求回退".to_string(),
            ));
        }
        MigrationStartupMode::Normal { locations, .. } => locations.clone(),
    };
    run_blocking(move || {
        let plan = crate::library::rollback_plan(&locations)?;
        let migration = locations.data_dir.join("migration");
        std::fs::create_dir_all(&migration)?;
        let request = serde_json::json!({
            "requestedAt": chrono::Utc::now().to_rfc3339(),
            "backup": plan.backup,
        });
        std::fs::write(
            migration.join("rollback-request.json"),
            serde_json::to_string_pretty(&request)?,
        )?;
        Ok(())
    })
    .await?;
    app.restart()
}

/// 正常模式下列出回收站。
#[tauri::command]
pub async fn list_library_trash(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library_trash::list_trash(&locations)).await
}

/// 正常模式下删除 Skill / 变体 / 版本进入回收站。
#[tauri::command]
pub async fn delete_library_item(
    skill: String,
    variant: Option<String>,
    version: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || {
        if let Some(variant) = variant {
            if let Some(version) = version {
                let outcome =
                    crate::library_trash::delete_version(&locations, &skill, &variant, &version)?;
                return serde_json::to_value(outcome).map_err(AppError::from);
            }
            let outcome = crate::library_trash::delete_variant(&locations, &skill, &variant)?;
            return serde_json::to_value(outcome).map_err(AppError::from);
        }
        if version.is_some() {
            return Err(AppError::Message("删除版本需要同时提供变体".to_string()));
        }
        let outcome = crate::library_deletions::delete_skill(&locations, &skill)?;
        serde_json::to_value(outcome).map_err(AppError::from)
    })
    .await
}

/// 正常模式下恢复回收站项。
#[tauri::command]
pub async fn restore_library_trash_item(
    id: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_trash::restore_trash_item(&locations, &id)).await
}

/// 正常模式下查看状态历史。
#[tauri::command]
pub async fn list_library_state_history(
    skill: Option<String>,
    mcp: Option<String>,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || {
        crate::library_history::state_history(&locations, skill.as_deref(), mcp.as_deref())
    })
    .await
}

/// 正常模式下恢复历史条目。
#[tauri::command]
pub async fn restore_library_state(
    entry_id: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_history::state_restore(&locations, &entry_id)).await
}

/// 正常模式下清理预览。
#[tauri::command]
pub async fn preview_library_purge(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library_trash::preview_purge(&locations)).await
}

/// 正常模式下按编号确认清理。
#[tauri::command]
pub async fn confirm_library_purge(
    preview_id: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_trash::confirm_purge(&locations, &preview_id)).await
}

/// 正常模式下列出同步设备。
#[tauri::command]
pub async fn list_library_devices(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::library_usage::devices_view(&locations)).await
}

/// 正常模式下退役设备。
#[tauri::command]
pub async fn retire_library_device(
    device_id: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_change(locations.clone(), move || crate::library_usage::retire_device(&locations, &device_id)).await
}

/// 正常模式下列出 CLI 与 MCP 发起的待批准申请。
#[tauri::command]
pub async fn list_change_requests(
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::change_gate::list_requests(&locations, false)).await
}

/// 本人在桌面工作台批准申请；内容或目标变化过的申请会失效且不执行。
#[tauri::command]
pub async fn approve_change_request(
    id: String,
    mode: State<'_, MigrationStartupMode>,
    service: State<'_, AppService>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    let service = service.inner().clone();
    run_blocking(move || {
        crate::change_gate::approve(
            &crate::change_gate::Ctx::new(&locations, Some(&service)),
            &id,
        )
    })
    .await
}

/// 本人在桌面工作台拒绝申请；不执行任何改动。
#[tauri::command]
pub async fn reject_change_request(
    id: String,
    mode: State<'_, MigrationStartupMode>,
) -> AppResult<serde_json::Value> {
    let locations = normal_library_sync_locations(mode.inner())?;
    run_blocking(move || crate::change_gate::reject(&locations, &id)).await
}
