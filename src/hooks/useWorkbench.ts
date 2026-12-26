import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api";
import {
  EMPTY_INTENTS,
  changesOf,
  distributionBatch,
  executeBatches,
  isIntentPlan,
  linkBatch,
  maintenanceBatch,
  mcpBatch,
  planRequests,
  pruneSelection,
  registerBatch,
  selectedIds,
  settleIntents,
  versionBatch,
  type Batch,
  type ExecutionOutcome,
  type Intents,
  type PlanRequest,
  type ResultItem,
  type Selection,
} from "../lib/changes";
import { errorText } from "../lib/text";
import type {
  AiClassifyReviewEntry,
  CategoryListing,
  ChangeRequest,
  CleanedDraft,
  DistributionItem,
  DraftListOutcome,
  HarnessCategoryLink,
  InstallListing,
  LibraryListing,
  LibraryMcpServer,
  LibrarySyncConflict,
  LibrarySyncStatusView,
  LocalEditsListing,
  MaintenanceSkillList,
  McpInstallView,
} from "../types";

export interface WorkbenchData {
  library: LibraryListing | null;
  installs: InstallListing | null;
  sync: LibrarySyncStatusView | null;
  conflicts: LibrarySyncConflict[];
  requests: ChangeRequest[];
  reviews: AiClassifyReviewEntry[];
  mcpServers: LibraryMcpServer[] | null;
  mcpInstalls: McpInstallView[];
  localEdits: LocalEditsListing | null;
  categories: CategoryListing | null;
  links: HarnessCategoryLink[];
  maintenance: MaintenanceSkillList["skills"];
  drafts: DraftListOutcome | null;
}

const EMPTY: WorkbenchData = {
  library: null,
  installs: null,
  sync: null,
  conflicts: [],
  requests: [],
  reviews: [],
  mcpServers: null,
  mcpInstalls: [],
  localEdits: null,
  categories: null,
  links: [],
  maintenance: [],
  drafts: null,
};

/** 多久看一次别的进程改动的内容；这么久以内刚整页读完过，切回窗口就不再读。 */
const POLL_MS = 5_000;

const PLAN_NAMES: Record<string, string> = { register: "接管登记", link: "分类关联变更", update: "版本更新", mcp: "MCP 变更", maintenance: "维护 Skill" };

const valueOr = <T>(result: PromiseSettledResult<T>, current: T): T => (result.status === "fulfilled" ? result.value : current);

async function previewPlan(request: PlanRequest): Promise<Batch> {
  switch (request.kind) {
    case "skill": {
      const { skill, targets, removes, choices } = request;
      return distributionBatch(skill, { targets, removes, choices }, await api.previewDistribution(skill, targets, removes, choices));
    }
    case "version": {
      const { operation, skill, target, version, revision } = request;
      const preview = await api.previewInstallVersions(operation, skill ? [skill] : [], target ? [target] : [], version, revision);
      return versionBatch(request.key, { operation, skill, target, version, revision }, preview);
    }
    case "register":
      return registerBatch(await api.previewTakeoverRegistration());
    case "link":
      return linkBatch(await api.previewLinkDistribution([]));
    case "mcp":
      return mcpBatch(request.key, request, await api.previewMcpDistribution(request.targets, request.removes));
    case "maintenance":
      return maintenanceBatch(request.key, request, await api.previewMaintenanceSkills(request.targets, request.removes));
  }
}

const libraryResult = (item: DistributionItem): ResultItem => ({ id: item.id, result: item.result, reason: item.reason, backup: item.backup?.path });

/** 用这一批自己的请求和预览编号确认；编号由后端核对，不符就不写入。 */
async function confirmPlan(batch: Batch, select: string[], deselect: string[]): Promise<ResultItem[]> {
  const { request, previewId } = batch;
  switch (request.kind) {
    case "skill":
      return (await api.confirmDistribution(request.skill, request.targets, request.removes, request.choices, previewId, select, deselect)).items.map(libraryResult);
    case "version":
      return (await api.confirmInstallVersions(
        request.operation, request.skill ? [request.skill] : [], request.target ? [request.target] : [],
        request.version, request.revision, previewId, select, deselect,
      )).items.map(libraryResult);
    case "register":
      return (await api.confirmTakeoverRegistration(previewId, select, deselect)).items.map(libraryResult);
    case "link":
      return (await api.confirmLinkDistribution([], previewId, select, deselect)).items.map(libraryResult);
    case "mcp":
      return (await api.confirmMcpDistribution(request.targets, request.removes, previewId, select, deselect)).items
        .map((item) => ({ id: item.id, result: item.result, reason: item.resultReason ?? item.reason }));
    case "maintenance":
      return (await api.confirmMaintenanceSkills(request.targets, request.removes, previewId, select, deselect)).items
        .map((item) => ({ id: item.id, result: item.result, reason: item.reason ?? undefined, backup: item.backup }));
  }
}

interface Plans {
  batches: Batch[];
  /** 键为请求的 key。 */
  errors: Record<string, string>;
}

/** 资源库、待办与统一变更队列。所有页面共用这一份，改动后调用 `reload`。 */
export function useWorkbench() {
  const [data, setData] = useState<WorkbenchData>(EMPTY);
  const [readErrors, setReadErrors] = useState<string[]>([]);
  const [plans, setPlansState] = useState<Plans>({ batches: [], errors: {} });
  const plansRef = useRef(plans);
  const [intents, setIntentsState] = useState<Intents>(EMPTY_INTENTS);
  const [selection, setSelection] = useState<Selection>({ touched: {}, choices: {} });
  const [loading, setLoading] = useState(true);
  const [planning, setPlanning] = useState(true);
  const [running, setRunning] = useState(false);
  const [cleanedDrafts, setCleanedDrafts] = useState<CleanedDraft[]>([]);
  const intentsRef = useRef(intents);
  const installsRef = useRef<McpInstallView[]>([]);
  const readRound = useRef(0);
  const planRound = useRef(0);
  /** 还没比对完就被新一轮取代的，由新一轮接着比对。 */
  const unplanned = useRef(new Set<string>());
  /** 还在进行的整页刷新有几次；上一次完整读完是什么时候。 */
  const reloading = useRef(0);
  const freshAt = useRef(-Infinity);
  const polling = useRef(false);

  const plan = useCallback(async (wanted: (key: string) => boolean) => {
    const round = ++planRound.current;
    setPlanning(true);
    const requests = planRequests(intentsRef.current, installsRef.current);
    for (const { key } of requests) if (wanted(key)) unplanned.current.add(key);
    const affected = new Set(unplanned.current);
    const results = await Promise.all(
      requests.map(async (request) => {
        if (!affected.has(request.key)) return { key: request.key };
        try {
          return { key: request.key, batch: await previewPlan(request) };
        } catch (error) {
          return { key: request.key, error: errorText(error) };
        }
      }),
    );
    if (round !== planRound.current) return;
    unplanned.current.clear();
    const before = plansRef.current;
    const errors: Record<string, string> = {};
    const batches = results.flatMap(({ key, batch, error }) => {
      const failed = error ?? (affected.has(key) ? undefined : before.errors[key]);
      if (failed) errors[key] = failed;
      const next = batch ?? (affected.has(key) ? undefined : before.batches.find((kept) => kept.key === key));
      return next ? [next] : [];
    });
    plansRef.current = { batches, errors };
    setPlansState(plansRef.current);
    setSelection((current) => pruneSelection(current, before.batches, batches));
    setPlanning(false);
  }, []);

  const reload = useCallback(async () => {
    reloading.current += 1;
    const round = ++readRound.current;
    setLoading(true);
    const errors: string[] = [];
    // 哪项先读到就先显示，读不到的写明原因，保留上一次的内容。
    const read = async <K extends keyof WorkbenchData>(what: string, key: K, task: Promise<WorkbenchData[K]>) => {
      try {
        const value = await task;
        if (round === readRound.current) setData((current) => ({ ...current, [key]: value }));
      } catch (error) {
        errors.push(`${what}读取失败：${errorText(error)}`);
      }
    };
    const mcpInstalls = api.listMcpInstalls().then((installs) => {
      installsRef.current = installs;
      return installs;
    });
    await Promise.all([
      read("资源库", "library", api.listLibrarySkills()),
      read("安装记录", "installs", api.listLibraryInstalls()),
      read("分类", "categories", api.listLibraryCategories()),
      read("分类关联", "links", api.listHarnessCategoryLinks().then((listing) => listing.links)),
      read("同步状态", "sync", api.getLibrarySyncStatus()),
      read("同步冲突", "conflicts", api.listLibrarySyncConflicts().then((listing) => listing.conflicts)),
      read("待批准申请", "requests", api.listChangeRequests().then((listing) => listing.requests)),
      read("AI 待审", "reviews", api.listAiClassifyReviews().then((listing) => listing.items)),
      read("MCP 资源库", "mcpServers", api.listLibraryMcpServers()),
      read("MCP 写入记录", "mcpInstalls", mcpInstalls),
      read("本机修改", "localEdits", api.listLocalEdits()),
      read("维护 Skill", "maintenance", api.listMaintenanceSkills().then((listing) => listing.skills)),
      read("草稿", "drafts", api.listDrafts().then((outcome) => {
        // 清理只在发生的那一次返回，留着让本人看到。
        if (outcome.cleaned.length > 0) setCleanedDrafts((current) => [...current, ...outcome.cleaned]);
        return outcome;
      })),
    ]);
    if (round === readRound.current) {
      setReadErrors(errors);
      setLoading(false);
      await plan(() => true);
      if (!errors.length) freshAt.current = performance.now();
    }
    reloading.current -= 1;
    return errors;
  }, [plan]);

  /**
   * 改分类只影响这 4 项和按分类安装的那份预览，不必整页重读。读到的一起换上，读不到的保留旧内容并报错。
   * 整页刷新还没完时，它可能带回改动之前的分类，这时改为再整页读一次。
   */
  const reloadCategories = useCallback(async () => {
    if (reloading.current) {
      const errors = await reload();
      if (errors.length) throw new Error(errors.join("；"));
      return;
    }
    const round = ++readRound.current;
    const results = await Promise.allSettled([
      api.listLibrarySkills(),
      api.listLibraryCategories(),
      api.listHarnessCategoryLinks().then((listing) => listing.links),
      api.listAiClassifyReviews().then((listing) => listing.items),
    ]);
    if (round !== readRound.current) return;
    const [library, categories, links, reviews] = results;
    setData((current) => ({
      ...current,
      library: valueOr(library, current.library),
      categories: valueOr(categories, current.categories),
      links: valueOr(links, current.links),
      reviews: valueOr(reviews, current.reviews),
    }));
    void plan((key) => key === "link");
    for (const result of results) if (result.status === "rejected") throw result.reason;
  }, [plan, reload]);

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
    const timer = window.setInterval(() => {
      // 上一轮还没回来就跳过，免得慢的时候越积越多。
      if (polling.current) return;
      polling.current = true;
      void reloadPending().finally(() => {
        polling.current = false;
      });
    }, POLL_MS);
    const onFocus = () => {
      if (!reloading.current && performance.now() - freshAt.current > POLL_MS) void reload();
    };
    window.addEventListener("focus", onFocus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
    };
  }, [reload, reloadPending]);

  /** 改目标意图：只记下来并重新预览，不写入。 */
  const want = useCallback((update: (current: Intents) => Intents) => {
    intentsRef.current = update(intentsRef.current);
    setIntentsState(intentsRef.current);
    // 意图改变也会改变「已写入的 MCP 条目」那一份的范围。
    void plan((key) => isIntentPlan(key) || key === "mcp");
  }, [plan]);

  const changes = useMemo(() => changesOf(plans.batches), [plans.batches]);

  /** 执行勾选项；给了 `only` 时只执行这几项。 */
  const execute = useCallback(async (only?: Set<string>): Promise<ExecutionOutcome> => {
    setRunning(true);
    try {
      const steps = plans.batches.map((batch) => ({
        batch,
        wanted: only
          ? new Set(changes.filter((change) => change.batch === batch.key && change.selectable && only.has(change.key)).map((change) => change.id))
          : selectedIds(batch, changes, selection),
      }));
      const outcome = await executeBatches(steps, { refresh: (batch) => previewPlan(batch.request), confirm: confirmPlan });
      intentsRef.current = settleIntents(intentsRef.current, outcome.done);
      setIntentsState(intentsRef.current);
      // 执行过的项内容变了，重新读取时会自动取消勾选；没碰到的保持原样。
      await reload();
      return outcome;
    } finally {
      setRunning(false);
    }
  }, [changes, plans.batches, reload, selection]);

  const planErrors = Object.entries(plans.errors).map(([key, error]) => ({ key, name: PLAN_NAMES[key] ?? key.slice(key.indexOf(":") + 1), error }));

  return {
    data, readErrors, loading, planning, running, reload, reloadCategories, reloadPending,
    intents, want, changes, batches: plans.batches, planErrors, selection, setSelection, execute,
    cleanedDrafts,
  };
}

export type Workbench = ReturnType<typeof useWorkbench>;
