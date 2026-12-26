import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { errorText } from "../lib/text";
import type { AgentProfile, GroupedSkill, HarnessPreset } from "../types";
import type { ShowToast } from "./useToasts";

/** 本机的工具与其中已装的 Skill。资源库与变更由 useWorkbench 读取。 */
export function useAppState(showToast: ShowToast) {
  // 引用计数：嵌套或并发操作不会提前归零
  const busyCountRef = useRef(0);
  const [busy, setBusy] = useState(false);
  const [skills, setSkills] = useState<GroupedSkill[]>([]);
  const [agents, setAgents] = useState<AgentProfile[]>([]);
  const [presets, setPresets] = useState<HarnessPreset[]>([]);
  // 隐藏的工具单独存放：其他页面只读上面两份，自然看不到它们。
  const [hiddenAgents, setHiddenAgents] = useState<AgentProfile[]>([]);
  const [hiddenPresets, setHiddenPresets] = useState<HarnessPreset[]>([]);
  const [isInitialLoading, setIsInitialLoading] = useState(true);

  const run = useCallback(async <T,>(task: () => Promise<T>, fallback: T): Promise<T> => {
    busyCountRef.current += 1;
    setBusy(true);
    try {
      return await task();
    } catch (error) {
      showToast(errorText(error), { bad: true });
      return fallback;
    } finally {
      busyCountRef.current -= 1;
      setBusy(busyCountRef.current > 0);
    }
  }, [showToast]);

  const load = useCallback(async () => {
    const [data, nextPresets] = await Promise.all([api.getInitialData(), api.listHarnessPresets(true)]);
    setSkills(data.skills);
    setAgents(data.agents);
    setHiddenAgents(data.hiddenAgents);
    setPresets(nextPresets.filter((preset) => !preset.hidden));
    setHiddenPresets(nextPresets.filter((preset) => preset.hidden));
  }, []);

  const refresh = useCallback(() => run(load, undefined), [run, load]);

  useEffect(() => {
    void refresh().finally(() => setIsInitialLoading(false));
  }, [refresh]);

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
      showToast("自定义工具需要填写名称和技能目录。", { bad: true });
      return false;
    }
    const filled = (key: string) => String(agent.adapterConfig?.[key] ?? "").trim() !== "";
    if (custom && filled("mcpFormat") !== filled("mcpConfigPath")) {
      showToast("MCP 配置文件和格式要么都填，要么都不填。", { bad: true });
      return false;
    }
    return run(async () => {
      const saved = await api.addAgent(agent);
      const before = agents.find((item) => item.id === source.id)?.userTags ?? [];
      if (agent.userTags.join("\n") !== before.join("\n")) await api.setAgentTags(saved.id, agent.userTags);
      await load();
      showToast(`已保存 ${saved.name || agent.name}`);
      return true;
    }, false);
  }

  const addPreset = (preset: HarnessPreset) =>
    run(async () => {
      const saved = await api.addAgent({ id: "", name: "", type: preset.type, skillsPath: "", adapterConfig: null, userTags: [] });
      await load();
      showToast(`已添加 ${saved.name}，勾选分类后就能安装`);
      return true;
    }, false);

  /** `reload` 重新读取资源库与变更队列：隐藏的工具也要从那里退出或回来。 */
  const unhideAgent = (agentId: string, reload: () => Promise<unknown>) =>
    run(async () => {
      await api.unhideAgent(agentId);
      await load();
      await reload();
    }, undefined);

  const hideAgent = (agentId: string, reload: () => Promise<unknown>) =>
    run(async () => {
      await api.hideAgent(agentId);
      await load();
      showToast("已隐藏，文件与配置已保留", { action: { label: "撤销", run: () => void unhideAgent(agentId, reload) } });
      await reload();
    }, undefined);

  const repairCowork = (agentId: string) =>
    run(async () => {
      const result = await api.repairClaudeCoworkManifest(agentId);
      await load();
      showToast(result.message);
    }, undefined);

  return { skills, agents, presets, hiddenAgents, hiddenPresets, busy, isInitialLoading, refresh, saveAgent, addPreset, hideAgent, unhideAgent, repairCowork };
}

export type AppState = ReturnType<typeof useAppState>;
