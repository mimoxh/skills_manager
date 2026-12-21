import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type {
  ChangeRequest,
  DistributionItem,
  InstallListing,
  LibraryListing,
  LibraryMcpServer,
  LibrarySyncConflict,
  LibrarySyncStatusView,
  LinkDistributionPreview,
  LocalEditsListing,
  McpDistributionItem,
  McpDistributionOutput,
  VersionPreview,
} from "../types";

/** 三种来源的变更统一成一行：分类关联、版本更新、MCP 写入。 */
export interface WorkbenchChange {
  key: string;
  source: "link" | "version" | "mcp";
  id: string;
  target: string;
  targetName: string;
  name: string;
  action: string;
  cause: string;
  reason?: string;
  version?: string;
  diff?: DistributionItem["diff"];
  launch?: McpDistributionItem["launch"];
  selectable: boolean;
  defaultSelected: boolean;
  conflictPath?: string;
}

interface McpPairs {
  targets: string[];
  removes: string[];
}

interface WorkbenchData {
  library: LibraryListing | null;
  installs: InstallListing | null;
  sync: LibrarySyncStatusView | null;
  conflicts: LibrarySyncConflict[];
  requests: ChangeRequest[];
  reviewCount: number;
  mcpServers: LibraryMcpServer[];
  localEdits: LocalEditsListing | null;
  link: LinkDistributionPreview | null;
  versions: VersionPreview | null;
  mcp: McpDistributionOutput | null;
  mcpPairs: McpPairs;
  errors: string[];
}

const EMPTY: WorkbenchData = {
  library: null,
  installs: null,
  sync: null,
  conflicts: [],
  requests: [],
  reviewCount: 0,
  mcpServers: [],
  localEdits: null,
  link: null,
  versions: null,
  mcp: null,
  mcpPairs: { targets: [], removes: [] },
  errors: [],
};

/** 「一键接入」写入 Harness 的本程序条目名。 */
export const SELF_MCP_NAME = "skills-manager";

const SETTLED = new Set(["alreadyInstalled", "unchanged", "kept"]);

/** 没有动作、也没被拦下的项不显示；被拦下的要写明原因。 */
function worthShowing(item: { action: string; status: string }) {
  if (item.status === "blocked" || item.status === "pendingFill") return true;
  return item.action !== "keep" && !SETTLED.has(item.status);
}

export function changesOf(data: WorkbenchData): WorkbenchChange[] {
  const conflictPath = new Map<string, string>();
  for (const conflict of data.link?.conflicts ?? []) {
    for (const id of conflict.items) conflictPath.set(id, conflict.path);
  }
  const skillChange = (source: "link" | "version", item: DistributionItem, name: string): WorkbenchChange => ({
    key: item.id,
    source,
    id: item.id,
    target: item.target,
    targetName: item.targetName,
    name,
    action: item.action,
    cause: item.cause,
    reason: item.reason,
    version: item.version,
    diff: item.diff,
    selectable: item.selectable,
    defaultSelected: item.defaultSelected,
    conflictPath: source === "link" ? conflictPath.get(item.id) : undefined,
  });
  const link = (data.link?.items ?? []).filter(worthShowing).map((item) => skillChange("link", item, item.skill));
  const shown = new Set(link.map((change) => change.id));
  const versions = (data.versions?.items ?? [])
    .filter((item) => worthShowing(item) && !shown.has(item.id))
    .map((item) => skillChange("version", item, item.id.slice(0, item.id.lastIndexOf(`@${item.target}`))));
  const mcp = (data.mcp?.items ?? []).filter(worthShowing).map((item): WorkbenchChange => ({
    key: `mcp:${item.id}`,
    source: "mcp",
    id: item.id,
    target: item.target,
    targetName: item.targetName,
    name: item.server,
    action: item.action,
    cause: item.cause,
    reason: item.reason,
    launch: item.launch,
    selectable: item.selectable,
    defaultSelected: item.defaultSelected,
  }));
  return [...link, ...versions, ...mcp];
}

function adjustments(items: Array<{ id: string; selectable: boolean; defaultSelected: boolean }>, wanted: Set<string>) {
  return {
    select: items.filter((item) => item.selectable && wanted.has(item.id) && !item.defaultSelected).map((item) => item.id),
    deselect: items.filter((item) => item.selectable && !wanted.has(item.id) && item.defaultSelected).map((item) => item.id),
  };
}

export interface ExecutionOutcome {
  succeeded: number;
  failures: string[];
}

export function useWorkbench() {
  const [data, setData] = useState<WorkbenchData>(EMPTY);
  const [loading, setLoading] = useState(true);
  const generation = useRef(0);

  const reload = useCallback(async () => {
    const current = ++generation.current;
    setLoading(true);
    const errors: string[] = [];
    const read = async <T,>(what: string, task: Promise<T>, fallback: T): Promise<T> => {
      try {
        return await task;
      } catch (error) {
        errors.push(`${what}读取失败：${String(error)}`);
        return fallback;
      }
    };
    const mcp = async (): Promise<[McpDistributionOutput | null, McpPairs]> => {
      const pairs: McpPairs = { targets: [], removes: [] };
      for (const install of await api.listMcpInstalls()) {
        const pair = `${install.server}=${install.target}`;
        if (install.inLibrary) pairs.targets.push(pair);
        // 资源库里已删除的服务建议移除；本程序自己的接入条目本来就不在资源库里。
        else if (install.server !== SELF_MCP_NAME) pairs.removes.push(pair);
      }
      if (pairs.targets.length + pairs.removes.length === 0) return [null, pairs];
      return [await api.previewMcpDistribution(pairs.targets, pairs.removes), pairs];
    };
    const [library, installs, sync, conflicts, requests, reviews, mcpServers, localEdits, link, versions, [mcpPreview, mcpPairs]] =
      await Promise.all([
        read("资源库", api.listLibrarySkills(), null),
        read("安装记录", api.listLibraryInstalls(), null),
        read("同步状态", api.getLibrarySyncStatus(), null),
        read("同步冲突", api.listLibrarySyncConflicts(), { conflictCount: 0, conflicts: [] }),
        read("待批准申请", api.listChangeRequests(), { requests: [] }),
        read("AI 待审", api.listAiClassifyReviews(), { items: [] }),
        read("MCP 资源库", api.listLibraryMcpServers(), []),
        read("本机修改", api.listLocalEdits(), null),
        read("分类关联变更", api.previewLinkDistribution([]), null),
        read("版本更新", api.previewInstallVersions("update", [], []), null),
        read<[McpDistributionOutput | null, McpPairs]>("MCP 变更", mcp(), [null, { targets: [], removes: [] }]),
      ]);
    if (current !== generation.current) return;
    setData({
      library,
      installs,
      sync,
      conflicts: conflicts.conflicts,
      requests: requests.requests,
      reviewCount: reviews.items.length,
      mcpServers,
      localEdits,
      link,
      versions,
      mcp: mcpPreview,
      mcpPairs,
      errors,
    });
    setLoading(false);
  }, []);

  /** 只刷新会被别的进程随时改动、读取又便宜的部分。 */
  const reloadPending = useCallback(async () => {
    const [requests, conflicts, sync] = await Promise.allSettled([
      api.listChangeRequests(),
      api.listLibrarySyncConflicts(),
      api.getLibrarySyncStatus(),
    ]);
    setData((current) => ({
      ...current,
      requests: requests.status === "fulfilled" ? requests.value.requests : current.requests,
      conflicts: conflicts.status === "fulfilled" ? conflicts.value.conflicts : current.conflicts,
      sync: sync.status === "fulfilled" ? sync.value : current.sync,
    }));
  }, []);

  useEffect(() => {
    void reload();
    const timer = window.setInterval(() => void reloadPending(), 5_000);
    const onFocus = () => void reload();
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  }, [reload, reloadPending]);

  /**
   * 只执行勾选项。三份预览各自带编号，由后端核对后才写入；
   * 任何一份失效就停在那里，把已经完成的如实报出来。
   */
  const execute = useCallback(
    async (selected: WorkbenchChange[]): Promise<ExecutionOutcome> => {
      const outcome: ExecutionOutcome = { succeeded: 0, failures: [] };
      const idsOf = (source: WorkbenchChange["source"]) =>
        new Set(selected.filter((change) => change.source === source).map((change) => change.id));
      const collect = (items: Array<{ id: string; result?: string; reason?: string; resultReason?: string }>) => {
        for (const item of items) {
          if (item.result === "succeeded") outcome.succeeded += 1;
          if (item.result === "failed") outcome.failures.push(`${item.id}：${item.resultReason ?? item.reason ?? "执行失败"}`);
        }
      };
      try {
        const versionIds = idsOf("version");
        if (data.versions && versionIds.size > 0) {
          const { select, deselect } = adjustments(data.versions.items, versionIds);
          collect((await api.confirmInstallVersions("update", [], [], undefined, undefined, data.versions.previewId, select, deselect)).items);
        }
        const linkIds = idsOf("link");
        if (data.link && linkIds.size > 0) {
          const { select, deselect } = adjustments(data.link.items, linkIds);
          collect((await api.confirmLinkDistribution([], data.link.previewId, select, deselect)).items);
        }
        const mcpIds = idsOf("mcp");
        if (data.mcp && mcpIds.size > 0) {
          const { select, deselect } = adjustments(data.mcp.items, mcpIds);
          collect((await api.confirmMcpDistribution(data.mcpPairs.targets, data.mcpPairs.removes, data.mcp.previewId, select, deselect)).items);
        }
      } catch (error) {
        const reason = String(error);
        outcome.failures.push(
          reason.includes("已失效") ? "执行前资源库或目标目录又变了，剩下的没有写入。清单已刷新，请重新勾选。" : reason,
        );
      }
      await reload();
      return outcome;
    },
    [data, reload],
  );

  return { data, loading, reload, reloadPending, execute };
}
