import { useCallback, useEffect, useRef, useState } from "react";
import { useCatalog } from "./useCatalog";
import { useMcpServers } from "./useMcpServers";
import { useSkillsData } from "./useSkillsData";
import { useSync } from "./useSync";
import { useToast } from "./useToast";
import { useUpdates } from "./useUpdates";

export function useAppState() {
  const { toast, showToast, dismissToast } = useToast();
  // busy 提升到组合层，跨 skills/mcp 域共享引用计数加载状态，避免嵌套或并发操作提前归零
  const busyCountRef = useRef(0);
  const [busy, setBusyState] = useState(false);
  const setBusy = useCallback((next: boolean) => {
    if (next) {
      busyCountRef.current += 1;
      setBusyState(true);
    } else {
      busyCountRef.current = Math.max(0, busyCountRef.current - 1);
      setBusyState(busyCountRef.current > 0);
    }
  }, []);

  const sync = useSync({
    showToast,
    onSynced: async () => {
      await skillsData.refreshAll();
    },
  });

  const mcp = useMcpServers({ showToast, setBusy });
  const skillsData = useSkillsData({
    showToast,
    setBusy,
    setMcpServers: mcp.setMcpServers,
    setNoFullCoverageMcpTitles: mcp.setNoFullCoverageMcpTitles,
    onSkillsChanged: async () => {
      await sync.refreshPendingHubSkills(false);
    },
  });
  const updates = useUpdates({ showToast, refreshAll: skillsData.refreshAll });
  const catalog = useCatalog({
    showToast,
    refreshAll: skillsData.refreshAll,
    defaultSourceId: skillsData.defaultCatalogSourceId,
  });

  // 启动初始化：全量刷新 skills/agents + MCP，随后拉取两种安全模式的刷新状态
  useEffect(() => {
    void (async () => {
      await skillsData.refreshAll();
      await Promise.all([
        catalog.refreshCatalogStatus("all"),
        catalog.refreshCatalogStatus("nonSuspicious"),
      ]);
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return {
    skills: skillsData.skills,
    catalogSources: catalog.catalogSources,
    catalogSkills: catalog.catalogSkills,
    catalogTotal: catalog.catalogTotal,
    catalogPage: catalog.catalogPage,
    catalogPageSize: catalog.catalogPageSize,
    catalogHasMore: catalog.catalogHasMore,
    catalogQuery: catalog.catalogQuery,
    catalogSort: catalog.catalogSort,
    catalogFilters: catalog.catalogFilters,
    catalogRefreshStatuses: catalog.catalogRefreshStatuses,
    refreshCatalogStatus: catalog.refreshCatalogStatus,
    startCatalogRefresh: catalog.startCatalogRefresh,
    cancelCatalogRefresh: catalog.cancelCatalogRefresh,
    agents: skillsData.agents,
    customAgent: skillsData.customAgent,
    setCustomAgent: skillsData.setCustomAgent,
    saveCustomAgent: skillsData.saveCustomAgent,
    harnessPresets: skillsData.harnessPresets,
    addPreset: skillsData.addPreset,
    saveAgent: skillsData.saveCustomAgent,
    toast,
    showToast,
    dismissToast,
    busy,
    catalogBusy: catalog.catalogBusy,
    catalogStartupRefreshing: catalog.catalogStartupRefreshing,
    setCatalogQuery: catalog.setCatalogQuery,
    setCatalogSort: catalog.setCatalogSort,
    setCatalogFilters: catalog.setCatalogFilters,
    isInitialLoading: skillsData.isInitialLoading,
    pendingImport: skillsData.pendingImport,
    executeImport: skillsData.executeImport,
    cancelImport: skillsData.cancelImport,
    refreshAll: skillsData.refreshAll,
    loadSkillReadme: skillsData.loadSkillReadme,
    syncSkillToAgents: skillsData.syncSkillToAgents,
    setHubSkillTargets: skillsData.setHubSkillTargets,
    deleteAgent: skillsData.deleteAgent,
    uninstallSkill: skillsData.uninstallSkill,
    uninstallSkillFromAgents: skillsData.uninstallSkillFromAgents,
    repairClaudeCoworkManifest: skillsData.repairClaudeCoworkManifest,
    searchCatalog: catalog.searchCatalog,
    changeCatalogPage: catalog.changeCatalogPage,
    refreshCatalogSource: catalog.refreshCatalogSource,
    ensureCatalogLoaded: catalog.ensureCatalogLoaded,
    saveCatalogSource: catalog.saveCatalogSource,
    installCatalogSkill: catalog.installCatalogSkill,
    handleSkillDrop: skillsData.handleSkillDrop,
    importFiles: skillsData.importFiles,
    fileToUpload: skillsData.fileToUpload,
    noFullCoverageTitles: skillsData.noFullCoverageTitles,
    toggleNoFullCoverage: skillsData.toggleNoFullCoverage,
    setSkillTags: skillsData.setSkillTags,
    setAgentTags: skillsData.setAgentTags,
    defaultCatalogSourceId: skillsData.defaultCatalogSourceId,
    mcpServers: mcp.mcpServers,
    refreshMcpServers: mcp.refreshMcpServers,
    addMcpServer: mcp.addMcpServer,
    updateMcpServer: mcp.updateMcpServer,
    removeMcpServer: mcp.removeMcpServer,
    toggleMcpServer: mcp.toggleMcpServer,
    syncMcpServerToAgents: mcp.syncMcpServerToAgents,
    removeMcpServerFromAgents: mcp.removeMcpServerFromAgents,
    noFullCoverageMcpTitles: mcp.noFullCoverageMcpTitles,
    toggleMcpNoFullCoverage: mcp.toggleMcpNoFullCoverage,
    // 同步
    syncConfig: sync.syncConfig,
    syncStatus: sync.syncStatus,
    syncConflicts: sync.syncConflicts,
    syncBusy: sync.syncBusy,
    saveSyncConfig: sync.saveSyncConfig,
    testSyncConnection: sync.testSyncConnection,
    syncNow: sync.syncNow,
    resolveSyncConflict: sync.resolveSyncConflict,
    runSyncGc: sync.runSyncGc,
    pendingHubSkills: sync.pendingHubSkills,
    refreshPendingHubSkills: sync.refreshPendingHubSkills,
    // 更新
    skillUpdates: updates.skillUpdates,
    skillUpdatesChecking: updates.skillUpdatesChecking,
    skillUpdating: updates.skillUpdating,
    checkSkillUpdates: updates.checkSkillUpdates,
    updateSkills: updates.updateSkills,
    appUpdate: updates.appUpdate,
    appUpdateChecking: updates.appUpdateChecking,
    appUpdateInstalling: updates.appUpdateInstalling,
    appUpdateInstalled: updates.appUpdateInstalled,
    checkAppUpdate: updates.checkAppUpdate,
    installAppUpdate: updates.installAppUpdate,
    restartApp: updates.restartApp,
  };
}
