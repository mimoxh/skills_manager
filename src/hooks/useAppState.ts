import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { AgentProfile, GroupedSkill, HarnessPreset } from "../types";
import { useToast } from "./useToast";
import { useUpdates } from "./useUpdates";

/** 应用级数据：本机 Harness 与其中已装的 Skill。各页自己的数据由各页读取。 */
export function useAppState() {
  const { toast, showToast, dismissToast } = useToast();
  // 引用计数：嵌套或并发操作不会提前归零
  const busyCountRef = useRef(0);
  const [busy, setBusyState] = useState(false);
  const [skills, setSkills] = useState<GroupedSkill[]>([]);
  const [agents, setAgents] = useState<AgentProfile[]>([]);
  const [harnessPresets, setHarnessPresets] = useState<HarnessPreset[]>([]);
  const [isInitialLoading, setIsInitialLoading] = useState(true);
  const updates = useUpdates({ showToast });

  const run = useCallback(async <T,>(task: () => Promise<T>, fallback: T): Promise<T> => {
    busyCountRef.current += 1;
    setBusyState(true);
    try {
      return await task();
    } catch (error) {
      showToast(String(error), "error");
      return fallback;
    } finally {
      busyCountRef.current -= 1;
      setBusyState(busyCountRef.current > 0);
    }
  }, [showToast]);

  const load = useCallback(async () => {
    const [data, presets] = await Promise.all([api.getInitialData(), api.listHarnessPresets()]);
    setSkills(data.skills);
    setAgents(data.agents);
    setHarnessPresets(presets);
  }, []);

  const refreshAll = useCallback(() => run(load, undefined), [run, load]);

  useEffect(() => {
    void refreshAll().finally(() => setIsInitialLoading(false));
  }, [refreshAll]);

  async function saveAgent(source: AgentProfile): Promise<boolean> {
    const custom = source.type === "custom";
    const agent = {
      ...source,
      id: source.id || (custom ? crypto.randomUUID() : ""),
      name: source.name.trim(),
      skillsPath: source.skillsPath.trim(),
      userTags: source.userTags ?? [],
    };
    if (custom && (!agent.name || !agent.skillsPath)) {
      showToast("自定义 Harness 需要填写名称和 Skills 安装目录。", "error");
      return false;
    }
    const filled = (key: string) => String((agent.adapterConfig as Record<string, unknown> | null)?.[key] ?? "").trim() !== "";
    if (custom && filled("mcpFormat") !== filled("mcpConfigPath")) {
      showToast("MCP 配置文件和格式要么都填，要么都不填。", "error");
      return false;
    }
    return run(async () => {
      const saved = await api.addAgent(agent);
      const before = agents.find((item) => item.id === source.id)?.userTags ?? [];
      if (agent.userTags.join("\n") !== before.join("\n")) await api.setAgentTags(saved.id, agent.userTags);
      await load();
      showToast(`已保存 ${saved.name || agent.name}。`, "success");
      return true;
    }, false);
  }

  const addPreset = (preset: HarnessPreset) =>
    run(async () => {
      const saved = await api.addAgent({
        id: "",
        name: "",
        type: preset.type,
        skillsPath: "",
        adapterConfig: null,
        userTags: [],
      });
      await load();
      showToast(`已添加 ${saved.name}。`, "success");
    }, undefined);

  const deleteAgent = (agentId: string) =>
    run(async () => {
      await api.removeAgent(agentId);
      await load();
      showToast("已从列表删除，目录和文件没有改动。", "success");
    }, undefined);

  const repairClaudeCoworkManifest = (agentId: string) =>
    run(async () => {
      const result = await api.repairClaudeCoworkManifest(agentId);
      await load();
      showToast(result.message, "success");
    }, undefined);

  return {
    skills,
    agents,
    harnessPresets,
    toast,
    showToast,
    dismissToast,
    busy,
    isInitialLoading,
    refreshAll,
    saveAgent,
    addPreset,
    deleteAgent,
    repairClaudeCoworkManifest,
    updates,
  };
}
