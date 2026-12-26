import { invoke } from "@tauri-apps/api/core";
import { hasTauriRuntime } from "./lib/env";
import { normalizeAgentType } from "./lib/agentType";
import type {
  ChangeRequest,
  AgentProfile,
  HarnessPreset,
  HarnessVerification,
  ImportSkillResult,
  InitialData,
  LibraryMcpServer,
  FillOutcome,
  McpImportOutcome,
  McpImportSelection,
  McpScanResult,
  AppUpdateInfo,
  AppUpdateInstallResult,
  MigrationStartup,
  ConfirmOutcome,
  MigrationRollbackPlan,
  MigrationStatus,
  CategoryDeleteOutcome,
  CategoryListing,
  CategoryRenameOutcome,
  SkillCategoriesOutcome,
  CompareOutcome,
  HarnessScan,
  ImportDecision,
  DistributionPreview,
  ImportOutcome,
  ImportScan,
  LibraryHistory,
  LibraryListing,
  LibraryRecommendOutcome,
  LibrarySkillEntry,
  LibraryVerificationOutcome,
  LibraryRevisionFiles,
  RevisionFileText,
  DraftDetail,
  DraftListOutcome,
  DraftShow,
  PromoteOutcome,
  TakeoverOutcome,
  LibrarySyncConfigInput,
  LibrarySyncConfigView,
  LibrarySyncConnectionReport,
  LibrarySyncConflictList,
  LibrarySyncConflictResolved,
  LibrarySyncDecisionView,
  LibrarySyncReport,
  LibrarySyncStatusView,
  InstallListing,
  RegistrationPreview,
  HarnessCategoryLinkListing,
  LinkDistributionPreview,
  MaintenanceSkillList,
  MaintenanceSkillPreview,
  AiClassifyConfigView,
  AiClassifyReviewListing,
  AiClassifyReport,
  McpDistributionOutput,
  McpInstallView,
  VersionOperation,
  VersionPreview,
  LibraryTrashView,
  TrashRestoreOutcome,
  LibraryStateHistoryView,
  StateRestoreOutcome,
  LibraryPurgePreview,
  LibraryDevicesView,
  KeepLocalEditOutcome,
  LocalEditsListing,
  RevisionImportOutcome,
  RevisionRestorePreview,
  SaveLocalEditOutcome,
  StaleRecordsPreview,
  UpstreamPreview,
} from "./types";

function command<T>(name: string, args: Record<string, unknown>, fallback: () => T | Promise<T>) {
  if (hasTauriRuntime()) {
    return invoke<T>(name, args);
  }
  // 浏览器预览没有后端：后备函数抛出的错误也要成为被拒绝的 Promise，否则会让整页白屏。
  return new Promise<T>((resolve) => resolve(fallback()));
}

function normalizeProfile(agent: AgentProfile): AgentProfile {
  return { ...agent, type: normalizeAgentType(agent.type) };
}

function normalizePreset(preset: HarnessPreset): HarnessPreset {
  return { ...preset, type: normalizeAgentType(preset.type) };
}

function normalizeInitialData(data: InitialData): InitialData {
  return { ...data, agents: data.agents.map(normalizeProfile), hiddenAgents: data.hiddenAgents.map(normalizeProfile) };
}

export const api = {
  getMigrationPreview() {
    return command<MigrationStartup>("get_migration_preview", {}, () => ({ status: "notNeeded" }));
  },
  confirmMigration(previewId: string, decisions: Record<string, string>) {
    return command<ConfirmOutcome>("confirm_migration", { previewId, decisions }, () => {
      throw new Error("Migration confirm is available in the desktop app");
    });
  },
  getMigrationStatus() {
    return command<MigrationStatus>("get_migration_status", {}, () => ({
      libraryInitialized: false,
      legacyDataPresent: false,
      needsPreview: false,
      library: null,
    }));
  },
  getMigrationRollbackPlan() {
    return command<MigrationRollbackPlan>("get_migration_rollback_plan", {}, () => {
      throw new Error("Migration rollback is available in the desktop app");
    });
  },
  requestMigrationRollback() {
    return command<void>("request_migration_rollback", {}, () => undefined);
  },
  listLibrarySkills() {
    return command<LibraryListing>("list_library_skills", {}, () => ({
      initialized: false,
      path: null,
      skills: [],
    }));
  },
  getLibrarySkill(name: string) {
    return command<LibrarySkillEntry>("get_library_skill", { name }, () => {
      throw new Error("Library skill detail is available in the desktop app");
    });
  },
  verifyLibraryRevision(revision: string, target: string, manualResult?: "passed" | "failed", note?: string) {
    return command<LibraryVerificationOutcome>(
      "verify_library_revision",
      { revision, target, manualResult, note },
      () => {
        throw new Error("Library revision verification is available in the desktop app");
      },
    );
  },
  listDrafts() {
    return command<DraftListOutcome>("list_drafts", {}, () => ({ drafts: [], notices: [], cleaned: [] }));
  },
  getDraft(id: string) {
    return command<DraftShow>("get_draft", { id }, () => {
      throw new Error("Draft detail is available in the desktop app");
    });
  },
  createDraft(revision: string) {
    return command<DraftDetail>("create_draft", { revision }, () => {
      throw new Error("Draft creation is available in the desktop app");
    });
  },
  importDraft(folder: string) {
    return command<DraftDetail>("import_draft", { folder }, () => {
      throw new Error("Draft import is available in the desktop app");
    });
  },
  verifyDraft(id: string, target: string, manualResult?: "passed" | "failed", note?: string) {
    return command<LibraryVerificationOutcome>(
      "verify_draft",
      { id, target, manualResult, note },
      () => {
        throw new Error("Draft verification is available in the desktop app");
      },
    );
  },
  promoteDraft(id: string, skill: string | undefined, variant: string | undefined, targets: string[]) {
    return command<PromoteOutcome>("promote_draft", { id, skill, variant, targets }, () => {
      throw new Error("Draft promotion is available in the desktop app");
    });
  },
  listLibraryInstalls(skill?: string) {
    return command<InstallListing>("list_library_installs", { skill: skill ?? null }, () => ({
      harnesses: [],
      installs: [],
      updateSuggestions: [],
      localCopies: [],
      readonlyCopies: [],
      roots: [],
      notices: [],
    }));
  },
  previewStaleRecords() {
    return command<StaleRecordsPreview>("preview_stale_records", {}, () => ({ executed: false, previewId: "", items: [] }));
  },
  cleanStaleRecords(previewId: string, select: string[]) {
    return command<StaleRecordsPreview>("clean_stale_records", { previewId, select }, () => {
      throw new Error("Cleaning stale records is available in the desktop app");
    });
  },
  previewTakeoverRegistration() {
    return command<RegistrationPreview>("preview_takeover_registration", {}, () => ({ executed: false, previewId: "", items: [] }));
  },
  confirmTakeoverRegistration(previewId: string, select: string[], deselect: string[]) {
    return command<RegistrationPreview>("confirm_takeover_registration", { previewId, select, deselect }, () => {
      throw new Error("Takeover registration is available in the desktop app");
    });
  },
  previewDistribution(
    skill: string,
    targets: string[],
    removes: string[],
    choices: Record<string, string>,
    replaces: string[] = [],
  ) {
    return command<DistributionPreview>("preview_distribution", { skill, targets, removes, replaces, choices }, () => {
      throw new Error("Distribution preview is available in the desktop app");
    });
  },
  confirmDistribution(
    skill: string,
    targets: string[],
    removes: string[],
    choices: Record<string, string>,
    previewId: string,
    select: string[],
    deselect: string[],
    replaces: string[] = [],
  ) {
    return command<DistributionPreview>(
      "confirm_distribution",
      { skill, targets, removes, replaces, choices, previewId, select, deselect },
      () => {
        throw new Error("Distribution confirmation is available in the desktop app");
      },
    );
  },
  listMcpInstalls() {
    return command<McpInstallView[]>("list_mcp_installs", {}, () => []);
  },
  previewSelfRegistration(targets: string[], removes: string[]) {
    return command<McpDistributionOutput>("preview_self_registration", { targets, removes }, () => {
      throw new Error("接入预览只能在桌面应用中使用");
    });
  },
  confirmSelfRegistration(
    targets: string[],
    removes: string[],
    previewId: string,
    select: string[],
    deselect: string[],
  ) {
    return command<McpDistributionOutput>(
      "confirm_self_registration",
      { targets, removes, previewId, select, deselect },
      () => {
        throw new Error("接入只能在桌面应用中确认");
      },
    );
  },
  previewMcpDistribution(targets: string[], removes: string[]) {
    return command<McpDistributionOutput>("preview_mcp_distribution", { targets, removes }, () => {
      throw new Error("MCP distribution preview is available in the desktop app");
    });
  },
  confirmMcpDistribution(
    targets: string[],
    removes: string[],
    previewId: string,
    select: string[],
    deselect: string[],
  ) {
    return command<McpDistributionOutput>(
      "confirm_mcp_distribution",
      { targets, removes, previewId, select, deselect },
      () => {
        throw new Error("MCP distribution confirmation is available in the desktop app");
      },
    );
  },
  previewInstallVersions(
    operation: VersionOperation,
    skills: string[],
    targets: string[],
    version?: string,
    revision?: string,
  ) {
    return command<VersionPreview>(
      "preview_install_versions",
      {
        operation,
        skills,
        targets,
        version: version ?? null,
        revision: revision ?? null,
        previewId: null,
        select: [],
        deselect: [],
      },
      () => {
        throw new Error("Install version preview is available in the desktop app");
      },
    );
  },
  confirmInstallVersions(
    operation: VersionOperation,
    skills: string[],
    targets: string[],
    version: string | undefined,
    revision: string | undefined,
    previewId: string,
    select: string[],
    deselect: string[],
  ) {
    return command<VersionPreview>(
      "confirm_install_versions",
      {
        operation,
        skills,
        targets,
        version: version ?? null,
        revision: revision ?? null,
        previewId,
        select,
        deselect,
      },
      () => {
        throw new Error("Install version confirmation is available in the desktop app");
      },
    );
  },
  previewLibraryUpstream(skills: string[] = []) {
    return command<UpstreamPreview>("preview_library_upstream", { skills }, () => {
      throw new Error("Library upstream preview is available in the desktop app");
    });
  },
  confirmLibraryUpstream(
    skills: string[],
    previewId: string,
    select: string[],
    deselect: string[],
  ) {
    return command<UpstreamPreview>(
      "confirm_library_upstream",
      { skills, previewId, select, deselect },
      () => {
        throw new Error("Library upstream confirmation is available in the desktop app");
      },
    );
  },
  getLibraryRevisionFiles(revision: string) {
    return command<LibraryRevisionFiles>("get_library_revision_files", { revision }, () => {
      throw new Error("Library revision files are available in the desktop app");
    });
  },
  readLibraryRevisionFile(revision: string, path: string) {
    return command<RevisionFileText>("read_library_revision_file", { revision, path }, () => {
      throw new Error("Library revision file preview is available in the desktop app");
    });
  },
  getLibrarySkillHistory(name: string, variant?: string) {
    return command<LibraryHistory>("get_library_skill_history", { name, variant: variant ?? null }, () => {
      throw new Error("Library skill history is available in the desktop app");
    });
  },
  setLibraryRecommended(name: string, variant: string, version: string, revision: string) {
    return command<LibraryRecommendOutcome>("set_library_recommended", { name, variant, version, revision }, () => {
      throw new Error("Setting the recommended version is available in the desktop app");
    });
  },
  scanLibraryImport(source: string) {
    return command<ImportScan>("scan_library_import", { source }, () => {
      throw new Error("Library import scan is available in the desktop app");
    });
  },
  importLibrarySkills(source: string, paths: string[], decisions?: ImportDecision[]) {
    return command<ImportOutcome>("import_library_skills", { source, paths, decisions: decisions ?? null }, () => {
      throw new Error("Library import is available in the desktop app");
    });
  },
  compareLibraryImport(source: string, paths?: string[]) {
    return command<CompareOutcome>("compare_library_import", { source, paths: paths ?? null }, () => {
      throw new Error("Library import comparison is available in the desktop app");
    });
  },
  scanHarnessSkills() {
    return command<HarnessScan>("scan_harness_skills", {}, () => {
      throw new Error("Harness skill scan is available in the desktop app");
    });
  },
  takeOverHarnessSkills(ids: string[], decisions?: ImportDecision[]) {
    return command<TakeoverOutcome>("take_over_harness_skills", { ids, decisions: decisions ?? null }, () => {
      throw new Error("Harness skill takeover is available in the desktop app");
    });
  },
  listLibraryCategories() {
    return command<CategoryListing>("list_library_categories", {}, () => ({
      categories: [],
      uncategorizedCount: 0,
      skillCount: 0,
    }));
  },
  addLibraryCategory(name: string) {
    return command<{ status: string; category: string }>("add_library_category", { name }, () => {
      throw new Error("Adding a category is available in the desktop app");
    });
  },
  renameLibraryCategory(from: string, to: string) {
    return command<CategoryRenameOutcome>("rename_library_category", { from, to }, () => {
      throw new Error("Renaming a category is available in the desktop app");
    });
  },
  deleteLibraryCategory(name: string, confirmed: boolean) {
    return command<CategoryDeleteOutcome>("delete_library_category", { name, confirmed }, () => {
      throw new Error("Deleting a category is available in the desktop app");
    });
  },
  setLibrarySkillCategories(skill: string, categories: string[]) {
    return command<SkillCategoriesOutcome>("set_library_skill_categories", { skill, categories }, () => {
      throw new Error("Setting skill categories is available in the desktop app");
    });
  },
  unlockLibrarySkillCategories(skill: string) {
    return command<SkillCategoriesOutcome>("unlock_library_skill_categories", { skill }, () => {
      throw new Error("Unlocking skill categories is available in the desktop app");
    });
  },
  getLibrarySyncStatus() {
    return command<LibrarySyncStatusView>("get_library_sync_status", {}, () => {
      throw new Error("Library sync status is available in the desktop app");
    });
  },
  saveLibrarySyncConfig(input: LibrarySyncConfigInput) {
    return command<LibrarySyncConfigView>("save_library_sync_config", { input }, () => {
      throw new Error("Saving library sync config is available in the desktop app");
    });
  },
  testLibrarySyncConnection(input: LibrarySyncConfigInput) {
    return command<LibrarySyncConnectionReport>("test_library_sync_connection", { input }, () => {
      throw new Error("Library sync connection test is available in the desktop app");
    });
  },
  runLibrarySync() {
    return command<LibrarySyncReport>("run_library_sync", {}, () => {
      throw new Error("Library sync is available in the desktop app");
    });
  },
  decideLibrarySyncRevision(revision: string, decision: "exclude" | "notSensitive") {
    return command<LibrarySyncDecisionView>("decide_library_sync_revision", { revision, decision }, () => {
      throw new Error("Library sync decisions are available in the desktop app");
    });
  },
  listChangeRequests() {
    return command<{ requests: ChangeRequest[] }>("list_change_requests", {}, () => ({ requests: [] }));
  },
  approveChangeRequest(id: string) {
    return command<ChangeRequest>("approve_change_request", { id }, () => {
      throw new Error("只能在桌面应用中批准申请");
    });
  },
  rejectChangeRequest(id: string) {
    return command<ChangeRequest>("reject_change_request", { id }, () => {
      throw new Error("只能在桌面应用中拒绝申请");
    });
  },
  listLibrarySyncConflicts() {
    return command<LibrarySyncConflictList>("list_library_sync_conflicts", {}, () => ({
      conflictCount: 0,
      conflicts: [],
    }));
  },
  resolveLibrarySyncConflict(id: string, resolution: string, device?: string, decide?: string) {
    return command<LibrarySyncConflictResolved>("resolve_library_sync_conflict", { id, resolution, device, decide }, () => {
      throw new Error("Resolving library sync conflicts is available in the desktop app");
    });
  },
  getInitialData() {
    return command<InitialData>("get_initial_data", {}, () => ({
      skills: [],
      agents: [],
      hiddenAgents: [],
    })).then(normalizeInitialData);
  },
  listAgents(includeHidden = false) {
    return command<AgentProfile[]>("list_agents", { includeHidden }, () => []).then((agents) => agents.map(normalizeProfile));
  },
  listHarnessPresets(includeHidden = false) {
    return command<HarnessPreset[]>("list_harness_presets", { includeHidden }, () => []).then((presets) => presets.map(normalizePreset));
  },
  addAgent(profile: AgentProfile) {
    return command<AgentProfile>("add_agent", { profile }, () => profile).then(normalizeProfile);
  },
  setAgentTags(agentId: string, tags: string[]) {
    return command<string[]>("set_agent_tags", { agentId, tags }, () => tags);
  },
  /** 只记下隐藏名单，设置、安装记录与磁盘文件都不动。 */
  hideAgent(agentId: string) {
    return command<void>("hide_agent", { agentId }, () => undefined);
  },
  unhideAgent(agentId: string) {
    return command<void>("unhide_agent", { agentId }, () => undefined);
  },
  getHarnessVerification(agentId: string, skill?: string | null) {
    return command<HarnessVerification>("get_harness_verification", { agentId, skill: skill ?? null }, () => ({
      harnessId: agentId,
      harnessName: "",
      skillsPath: "",
      mcpConfigPath: null,
      skill: skill ?? null,
      steps: [],
      records: [],
    }));
  },
  recordHarnessVerification(agentId: string, skill: string | null, result: "passed" | "failed", note?: string | null) {
    return command<HarnessVerification>("record_harness_verification", { agentId, skill, result, note: note ?? null }, () => ({
      harnessId: agentId,
      harnessName: "",
      skillsPath: "",
      mcpConfigPath: null,
      skill,
      steps: [],
      records: [],
    }));
  },
  repairClaudeCoworkManifest(agentId: string) {
    return command<ImportSkillResult>(
      "repair_claude_cowork_manifest",
      { agentId },
      () => ({
        imported: 0,
        skipped: 0,
        message: "Cowork manifest repair is available in the desktop app",
      }),
    );
  },
  // ── MCP 资源库 API（#24）──
  listLibraryMcpServers() {
    return command<LibraryMcpServer[]>("list_library_mcp_servers", {}, () => []);
  },
  removeLibraryMcpServer(name: string) {
    return command<unknown>("remove_library_mcp_server", { name }, () => undefined);
  },
  fillLibraryMcpServer(name: string, secrets: Record<string, string>, localPaths: Record<string, string>) {
    return command<FillOutcome>("fill_library_mcp_server", { name, secrets, localPaths }, () => ({
      name,
      filled: [],
      missingSecrets: [],
      missingLocalPaths: [],
      writable: false,
    }));
  },
  scanMcpImportCandidates() {
    return command<McpScanResult>("scan_mcp_import_candidates", {}, () => ({ candidates: [], warnings: [] }));
  },
  importMcpServers(selections: McpImportSelection[]) {
    return command<McpImportOutcome>("import_mcp_servers", { selections }, () => ({ imported: [], unchanged: [] }));
  },
  addLibraryMcpServers(text: string) {
    return command<McpImportOutcome>("add_library_mcp_servers", { text }, () => ({ imported: [], unchanged: [] }));
  },
  // ── 远程源码与外部 Agent 集成 API ──
  getSelfExecutablePath() {
    return command<string>("get_self_executable_path", {}, () => "SkillsManager.exe");
  },
  // ── 更新 API ──
  checkAppUpdate() {
    return command<AppUpdateInfo>("check_app_update", {}, () => ({
      currentVersion: __APP_VERSION__,
      latestVersion: null,
      hasUpdate: false,
      canAutoInstall: false,
      message: "Desktop only",
    }));
  },
  installAppUpdate() {
    return command<AppUpdateInstallResult>("install_app_update", {}, () => {
      throw new Error("Desktop only");
    });
  },
  openReleasePage() {
    return command<void>("open_release_page", {}, () => undefined);
  },
  restartApp() {
    return command<void>("restart_app", {}, () => undefined);
  },
  // ── Harness 分类关联 API ──
  listHarnessCategoryLinks(target?: string) {
    return command<HarnessCategoryLinkListing>("list_harness_category_links", { target: target ?? null }, () => ({
      links: [],
    }));
  },
  linkHarnessCategories(target: string, categories: string[]) {
    return command<Record<string, unknown>>("link_harness_categories", { target, categories }, () => {
      throw new Error("Harness category links are available in the desktop app");
    });
  },
  unlinkHarnessCategories(target: string, categories: string[]) {
    return command<Record<string, unknown>>("unlink_harness_categories", { target, categories }, () => {
      throw new Error("Harness category links are available in the desktop app");
    });
  },
  keepLibraryInstall(skill: string, target: string) {
    return command<Record<string, unknown>>("keep_library_install", { skill, target }, () => {
      throw new Error("Keeping an install is available in the desktop app");
    });
  },
  unkeepLibraryInstall(skill: string, target: string) {
    return command<Record<string, unknown>>("unkeep_library_install", { skill, target }, () => {
      throw new Error("Unkeeping an install is available in the desktop app");
    });
  },
  previewLinkDistribution(targets: string[]) {
    return command<LinkDistributionPreview>("preview_link_distribution", { targets }, () => {
      throw new Error("Link distribution preview is available in the desktop app");
    });
  },
  confirmLinkDistribution(targets: string[], previewId: string, select: string[], deselect: string[]) {
    return command<LinkDistributionPreview>(
      "confirm_link_distribution",
      { targets, previewId, select, deselect },
      () => {
        throw new Error("Link distribution confirmation is available in the desktop app");
      },
    );
  },
  // ── 内置维护 Skill ──
  listMaintenanceSkills() {
    return command<MaintenanceSkillList>("list_maintenance_skills", {}, () => ({ skills: [] }));
  },
  previewMaintenanceSkills(targets: string[], removes: string[]) {
    return command<MaintenanceSkillPreview>("preview_maintenance_skills", { targets, removes }, () => {
      throw new Error("Maintenance skill preview is available in the desktop app");
    });
  },
  confirmMaintenanceSkills(
    targets: string[],
    removes: string[],
    previewId: string,
    select: string[],
    deselect: string[],
  ) {
    return command<MaintenanceSkillPreview>(
      "confirm_maintenance_skills",
      { targets, removes, previewId, select, deselect },
      () => {
        throw new Error("Maintenance skill confirmation is available in the desktop app");
      },
    );
  },
  // ── AI 自动分类 API ──
  getAiClassifyConfig() {
    return command<AiClassifyConfigView>("get_ai_classify_config", {}, () => ({
      configured: false,
      endpoint: null,
      model: null,
      hasApiKey: false,
      reviewCount: 0,
    }));
  },
  saveAiClassifyConfig(options: {
    endpoint?: string | null;
    model?: string | null;
    apiKey?: string | null;
    clearApiKey?: boolean;
    clear?: boolean;
  }) {
    return command<AiClassifyConfigView>("save_ai_classify_config", options, () => {
      throw new Error("AI classification settings are available in the desktop app");
    });
  },
  listAiClassifyReviews() {
    return command<AiClassifyReviewListing>("list_ai_classify_reviews", {}, () => ({ items: [] }));
  },
  approveAiClassifyReview(skill: string) {
    return command<Record<string, unknown>>("approve_ai_classify_review", { skill }, () => {
      throw new Error("AI review approval is available in the desktop app");
    });
  },
  dismissAiClassifyReview(skill: string) {
    return command<Record<string, unknown>>("dismiss_ai_classify_review", { skill }, () => {
      throw new Error("AI review dismissal is available in the desktop app");
    });
  },
  runAiClassify(skills: string[]) {
    return command<AiClassifyReport>("run_ai_classify", { skills }, () => ({ results: [] }));
  },
  listLibraryTrash() {
    return command<LibraryTrashView>("list_library_trash", {}, () => {
      throw new Error("Library trash is available in the desktop app");
    });
  },
  deleteLibraryItem(skill: string, variant?: string, version?: string) {
    return command<Record<string, unknown>>("delete_library_item", { skill, variant, version }, () => {
      throw new Error("Deleting a library item is available in the desktop app");
    });
  },
  restoreLibraryTrashItem(id: string) {
    return command<TrashRestoreOutcome>("restore_library_trash_item", { id }, () => {
      throw new Error("Restoring a trash item is available in the desktop app");
    });
  },
  listLibraryStateHistory(skill?: string, mcp?: string) {
    return command<LibraryStateHistoryView>("list_library_state_history", { skill, mcp }, () => {
      throw new Error("Library state history is available in the desktop app");
    });
  },
  restoreLibraryState(entryId: string) {
    return command<StateRestoreOutcome>("restore_library_state", { entryId }, () => {
      throw new Error("Restoring library state is available in the desktop app");
    });
  },
  previewLibraryPurge() {
    return command<LibraryPurgePreview>("preview_library_purge", {}, () => {
      throw new Error("Purge preview is available in the desktop app");
    });
  },
  confirmLibraryPurge(previewId: string) {
    return command<LibraryPurgePreview>("confirm_library_purge", { previewId }, () => {
      throw new Error("Purge confirmation is available in the desktop app");
    });
  },
  listLibraryDevices() {
    return command<LibraryDevicesView>("list_library_devices", {}, () => {
      throw new Error("Library devices are available in the desktop app");
    });
  },
  retireLibraryDevice(deviceId: string) {
    return command<Record<string, unknown>>("retire_library_device", { deviceId }, () => {
      throw new Error("Retiring a device is available in the desktop app");
    });
  },
  listLocalEdits(skill?: string) {
    return command<LocalEditsListing>("list_local_edits", { skill: skill ?? null }, () => ({
      installs: [],
      revisions: [],
      backups: [],
    }));
  },
  keepLocalEdit(skill: string, target: string) {
    return command<KeepLocalEditOutcome>("keep_local_edit", { skill, target }, () => {
      throw new Error("Keeping a local edit is available in the desktop app");
    });
  },
  saveLocalEdit(skill: string, target: string) {
    return command<SaveLocalEditOutcome>("save_local_edit", { skill, target }, () => {
      throw new Error("Saving a local edit is available in the desktop app");
    });
  },
  importModifiedRevision(revision: string) {
    return command<RevisionImportOutcome>("import_modified_revision", { revision }, () => {
      throw new Error("Importing a modified revision is available in the desktop app");
    });
  },
  previewRevisionRestore(revision: string) {
    return command<RevisionRestorePreview>("preview_revision_restore", { revision }, () => {
      throw new Error("Revision restore preview is available in the desktop app");
    });
  },
  confirmRevisionRestore(revision: string, previewId: string) {
    return command<RevisionRestorePreview>("confirm_revision_restore", { revision, previewId }, () => {
      throw new Error("Revision restore confirmation is available in the desktop app");
    });
  },
};
