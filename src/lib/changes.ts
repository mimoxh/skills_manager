/**
 * 统一变更队列：每个来源各有一份带编号的预览（批次），执行时各自核对。
 *
 * 界面上的开关只记下「想要什么」（意图），不直接写入；预览按意图生成，
 * 确认时必须带着同一份请求和它自己的预览编号。这里全是纯函数，规则由 tests/ui 覆盖。
 */
import type {
  AffectedHarness,
  DistributionItem,
  DistributionPreview,
  InstallHint,
  LinkDistributionPreview,
  LocalEditView,
  MaintenanceSkillPreview,
  McpDistributionItem,
  McpDistributionOutput,
  McpInstallView,
  RegistrationPreview,
  RevisionDiff,
  VersionOperation,
  VersionPreview,
} from "../types";
import { toolOf } from "./text.ts";

/** 「一键接入」写入 Harness 的本程序条目名。 */
export const SELF_MCP_NAME = "skills-manager";

export type ChangeSource = "skill" | "version" | "register" | "link" | "mcp" | "maintenance";

// ── 意图 ──────────────────────────────────────────────────────────────

export interface SkillIntent {
  targets: string[];
  removes: string[];
  choices: Record<string, string>;
}

export interface VersionIntent {
  operation: VersionOperation;
  skill: string;
  target: string;
  version?: string;
  revision?: string;
}

/** 本人在各页拨过、还没执行的目标状态。 */
export interface Intents {
  skills: Record<string, SkillIntent>;
  /** 键为 `Skill@目标`。 */
  versions: Record<string, VersionIntent>;
  /** 键为 `服务=目标`，值为要不要写入。 */
  mcp: Record<string, boolean>;
  /** 键为 `维护 Skill=目标`，值为要不要安装。 */
  maintenance: Record<string, boolean>;
}

export const EMPTY_INTENTS: Intents = { skills: {}, versions: {}, mcp: {}, maintenance: {} };

function without<T>(map: Record<string, T>, key: string): Record<string, T> {
  const { [key]: _removed, ...rest } = map;
  return rest;
}

/** 记下某个 Skill 在一个目标上要安装还是移除；`null` 撤销。 */
export function wantSkill(
  intents: Intents,
  skill: string,
  target: string,
  want: "install" | "remove" | null,
  variant?: string,
): Intents {
  const old = intents.skills[skill] ?? { targets: [], removes: [], choices: {} };
  const next: SkillIntent = {
    targets: old.targets.filter((item) => item !== target),
    removes: old.removes.filter((item) => item !== target),
    choices: without(old.choices, target),
  };
  if (want === "install") next.targets.push(target);
  if (want === "remove") next.removes.push(target);
  if (want === "install" && variant) next.choices[target] = variant;
  const empty = next.targets.length + next.removes.length === 0;
  const skills = without(intents.skills, skill);
  return {
    ...intents,
    versions: want ? without(intents.versions, `${skill}@${target}`) : intents.versions,
    skills: empty ? skills : { ...skills, [skill]: next },
  };
}

/** 固定、取消固定或回退；同一处只保留最后一次的选择。 */
export function wantVersion(intents: Intents, intent: VersionIntent): Intents {
  const cleared = wantSkill(intents, intent.skill, intent.target, null);
  return { ...cleared, versions: { ...cleared.versions, [`${intent.skill}@${intent.target}`]: intent } };
}

export function dropVersion(intents: Intents, id: string): Intents {
  return { ...intents, versions: without(intents.versions, id) };
}

export function wantMcp(intents: Intents, pair: string, want: boolean, written: boolean): Intents {
  const mcp = without(intents.mcp, pair);
  return { ...intents, mcp: want === written ? mcp : { ...mcp, [pair]: want } };
}

/** `force` 用于「换成自带内容」：已经装着也要重写。 */
export function wantMaintenance(intents: Intents, pair: string, want: boolean, installed: boolean, force = false): Intents {
  const maintenance = without(intents.maintenance, pair);
  return { ...intents, maintenance: want === installed && !force ? maintenance : { ...maintenance, [pair]: want } };
}

// ── 预览请求 ──────────────────────────────────────────────────────────

interface Pairs {
  targets: string[];
  removes: string[];
}

export type PlanRequest =
  | ({ key: string; kind: "skill"; skill: string } & SkillIntent)
  | ({ key: string; kind: "version" } & VersionRequest)
  | { key: "register"; kind: "register" }
  | { key: "link"; kind: "link" }
  | ({ key: string; kind: "mcp" } & Pairs)
  | ({ key: string; kind: "maintenance" } & Pairs);

export interface VersionRequest {
  operation: VersionOperation;
  skill?: string;
  target?: string;
  version?: string;
  revision?: string;
}

/** 意图和自动建议分开预览：意图写错只影响它自己那一份。顺序就是执行顺序和去重时的优先级。 */
export function planRequests(
  intents: Intents,
  installed: Pick<McpInstallView, "server" | "target" | "inLibrary">[],
): PlanRequest[] {
  const pick = (map: Record<string, boolean>): Pairs => ({
    targets: Object.keys(map).filter((pair) => map[pair]),
    removes: Object.keys(map).filter((pair) => !map[pair]),
  });
  const written: Pairs = { targets: [], removes: [] };
  for (const install of installed) {
    const pair = `${install.server}=${install.target}`;
    if (pair in intents.mcp) continue;
    if (install.inLibrary) written.targets.push(pair);
    // 资源库里已删除的服务建议移除；本程序自己的接入条目本来就不在资源库里。
    else if (install.server !== SELF_MCP_NAME) written.removes.push(pair);
  }
  const some = (pairs: Pairs) => pairs.targets.length + pairs.removes.length > 0;
  const mcp = pick(intents.mcp);
  const maintenance = pick(intents.maintenance);
  return [
    ...Object.entries(intents.versions).map(([id, intent]): PlanRequest => ({ key: `version:${id}`, kind: "version", ...intent })),
    ...Object.entries(intents.skills).map(([skill, intent]): PlanRequest => ({ key: `skill:${skill}`, kind: "skill", skill, ...intent })),
    // 接管过、还没登记的副本：不用本人先做什么就要列出来。
    { key: "register", kind: "register" },
    { key: "link", kind: "link" },
    { key: "update", kind: "version", operation: "update" },
    ...(some(mcp) ? [{ key: "mcp:wanted", kind: "mcp", ...mcp } as const] : []),
    ...(some(written) ? [{ key: "mcp", kind: "mcp", ...written } as const] : []),
    ...(some(maintenance) ? [{ key: "maintenance:wanted", kind: "maintenance", ...maintenance } as const] : []),
    // 空请求就是「全部可升级的」。
    { key: "maintenance", kind: "maintenance", targets: [], removes: [] },
  ];
}

export const isIntentPlan = (key: string) => key.includes(":");

// ── 批次 ──────────────────────────────────────────────────────────────

export interface BatchItem {
  id: string;
  name: string;
  target: string;
  targetName: string;
  action: string;
  status: string;
  cause: string;
  reason?: string;
  variant?: string;
  version?: string;
  fromVersion?: string;
  revision?: string;
  fromRevision?: string;
  path?: string;
  configPath?: string;
  method?: string;
  diff?: RevisionDiff;
  launch?: McpDistributionItem["launch"];
  localEdit?: LocalEditView;
  hints: InstallHint[];
  outsideLinks: { path: string; target: string }[];
  candidates: string[];
  linkedBy: string[];
  kept: boolean;
  /** 改的是共享目录；`affected` 是会读到它的全部工具。 */
  sharedRoot: boolean;
  affected: AffectedHarness[];
  backup?: string;
  observed?: string;
  selectable: boolean;
  defaultSelected: boolean;
  /** 后端给的默认值；换算「多勾 / 少勾」时用它，不用界面上改过的。 */
  backendSelected: boolean;
  /** 会明文写入密钥时的警告；只有字段名与变量名，永远不含值。 */
  warning?: string;
}

/** 这项变更会不会把密钥明文写进配置文件。 */
export const exposes = (change: Pick<BatchItem, "warning">) => Boolean(change.warning);

export interface Batch {
  key: string;
  source: ChangeSource;
  request: PlanRequest;
  previewId: string;
  items: BatchItem[];
  conflicts: { path: string; items: string[] }[];
}

const skillOf = (item: { id: string; target: string }) => {
  const end = item.id.lastIndexOf(`@${item.target}`);
  return end > 0 ? item.id.slice(0, end) : item.id;
};

function skillItem(item: DistributionItem, name: string): BatchItem {
  return {
    id: item.id,
    name,
    target: item.target,
    targetName: item.targetName,
    action: item.action,
    status: item.status,
    cause: item.cause,
    reason: item.reason,
    variant: item.variant,
    version: item.version,
    revision: item.revision,
    fromRevision: item.fromRevision,
    path: item.path,
    method: item.method,
    diff: item.diff,
    localEdit: item.localEdit,
    hints: item.hints ?? [],
    outsideLinks: item.outsideLinks ?? [],
    candidates: item.candidates ?? [],
    linkedBy: [],
    kept: false,
    sharedRoot: item.sharedRoot ?? false,
    affected: item.affected ?? [],
    backup: item.backup?.path,
    observed: item.observed,
    selectable: item.selectable,
    // 移除一律要本人勾选，不跟随后端默认值。
    defaultSelected: item.defaultSelected && item.action !== "remove",
    backendSelected: item.defaultSelected,
  };
}

export function distributionBatch(skill: string, intent: SkillIntent, preview: DistributionPreview): Batch {
  return {
    key: `skill:${skill}`,
    source: "skill",
    request: { key: `skill:${skill}`, kind: "skill", skill, ...intent },
    previewId: preview.previewId,
    items: preview.items.map((item) => skillItem(item, skillOf(item))),
    conflicts: preview.conflicts,
  };
}

export function registerBatch(preview: Pick<RegistrationPreview, "previewId" | "items">): Batch {
  return {
    key: "register",
    source: "register",
    request: { key: "register", kind: "register" },
    previewId: preview.previewId,
    items: preview.items.map((item) => skillItem(item, item.skill)),
    conflicts: [],
  };
}

export function linkBatch(preview: LinkDistributionPreview): Batch {
  return {
    key: "link",
    source: "link",
    request: { key: "link", kind: "link" },
    previewId: preview.previewId,
    items: preview.items.map((item) => ({
      ...skillItem(item, item.skill),
      linkedBy: item.linkedBy ?? [],
      kept: item.kept || item.status === "kept",
    })),
    conflicts: preview.conflicts,
  };
}

export function versionBatch(key: string, request: VersionRequest, preview: VersionPreview): Batch {
  return {
    key,
    source: "version",
    request: { key, kind: "version", ...request },
    previewId: preview.previewId,
    items: preview.items.map((item) => skillItem(item, skillOf(item))),
    conflicts: [],
  };
}

export function mcpBatch(key: string, pairs: Pairs, preview: McpDistributionOutput): Batch {
  return {
    key,
    source: "mcp",
    request: { key, kind: "mcp", targets: pairs.targets, removes: pairs.removes },
    previewId: preview.previewId,
    items: preview.items.map((item) => ({
      id: item.id,
      name: item.server,
      target: item.target,
      targetName: item.targetName,
      action: item.action,
      status: item.status,
      cause: item.cause,
      reason: item.reason,
      configPath: item.configPath,
      launch: item.launch,
      hints: (item.notes ?? []).map((message) => ({ kind: "note", variants: [], message })),
      outsideLinks: [],
      candidates: [],
      linkedBy: [],
      kept: false,
      sharedRoot: false,
      affected: [],
      observed: item.observed,
      selectable: item.selectable,
      defaultSelected: item.defaultSelected && item.action !== "remove",
      backendSelected: item.defaultSelected,
      warning: item.warning,
    })),
    conflicts: [],
  };
}

export function maintenanceBatch(key: string, pairs: Pairs, preview: MaintenanceSkillPreview): Batch {
  return {
    key,
    source: "maintenance",
    request: { key, kind: "maintenance", targets: pairs.targets, removes: pairs.removes },
    previewId: preview.previewId,
    items: preview.items.map((item) => ({
      id: item.id,
      name: item.skill,
      target: item.target,
      targetName: item.targetName,
      action: item.action,
      status: item.selectable ? "ready" : item.action === "keep" ? "unchanged" : "blocked",
      cause: item.cause,
      reason: item.reason ?? undefined,
      version: item.toVersion ?? undefined,
      fromVersion: item.fromVersion ?? undefined,
      path: item.path,
      diff: item.diff ?? undefined,
      hints: [],
      outsideLinks: [],
      candidates: [],
      linkedBy: [],
      kept: false,
      sharedRoot: item.sharedRoot ?? false,
      affected: item.affected ?? [],
      selectable: item.selectable,
      defaultSelected: item.defaultSelected && item.action !== "remove",
      backendSelected: item.defaultSelected,
    })),
    conflicts: [],
  };
}

// ── 展示 ──────────────────────────────────────────────────────────────

/** 界面上的一行变更。 */
export interface WorkbenchChange extends BatchItem {
  key: string;
  batch: string;
  source: ChangeSource;
  /** 本人在某页拨出来的，可以撤回。 */
  intent: boolean;
  conflictPath?: string;
}

const SETTLED = new Set(["alreadyInstalled", "unchanged", "kept"]);
const WAITING = new Set(["blocked", "pendingFill", "needsChoice", "noMatch"]);

/** 几个工具共用一处时，后端只留第一项执行，其余随它一起变更。 */
const isMerged = (item: BatchItem) => item.sharedRoot && item.status === "skipped" && !item.selectable;

/** 执行前要让本人看到会影响哪些工具。 */
export const affectsMany = (item: Pick<BatchItem, "sharedRoot" | "affected">) => item.sharedRoot && item.affected.length > 1;

/** 这项变更会不会改到某个工具用的内容。一份工具的几份配置（`qoder.cli`）都算这个工具。 */
export const touches = (change: Pick<BatchItem, "target" | "sharedRoot" | "affected">, target: string) =>
  toolOf(change.target) === toolOf(target) || (change.sharedRoot && change.affected.some((tool) => toolOf(tool.target) === toolOf(target)));

/** 没有动作、也没被拦下的项不显示；被拦下或要先选变体的要写明原因。 */
function worthShowing(item: BatchItem) {
  if (isMerged(item)) return false;
  if (WAITING.has(item.status)) return true;
  return item.action !== "keep" && !SETTLED.has(item.status);
}

/** 接管过但不能登记的副本：只说明原因，不算待执行的变更。 */
export const isParked = (change: Pick<WorkbenchChange, "action" | "selectable">) => change.action === "register" && !change.selectable;

export function changesOf(batches: Batch[]): WorkbenchChange[] {
  const seen = new Set<string>();
  // 单个 Skill 的预览会附带它的登记项；登记不是本人拨出来的，统一归到登记那一份。
  const registers = new Set(batches.filter((batch) => batch.source === "register").flatMap((batch) => batch.items.map((item) => item.id)));
  return batches.flatMap((batch) => {
    const conflictPath = new Map(batch.conflicts.flatMap((conflict) => conflict.items.map((id) => [id, conflict.path] as const)));
    // MCP、维护 Skill 与资源库 Skill 可能同名，不能互相盖住。
    const scope = batch.source === "mcp" || batch.source === "maintenance" ? batch.source : "library";
    return batch.items.filter((item) => {
      const place = `${scope}|${item.id}`;
      if (!worthShowing(item) || seen.has(place)) return false;
      if (item.action === "register" && batch.source !== "register" && registers.has(item.id)) return false;
      seen.add(place);
      return true;
    }).map((item): WorkbenchChange => ({
      ...item,
      key: `${batch.key}|${item.id}`,
      batch: batch.key,
      source: batch.source,
      intent: isIntentPlan(batch.key),
      conflictPath: conflictPath.get(item.id),
    }));
  });
}

export interface Selection {
  /** 键为变更的 `key`。 */
  touched: Record<string, boolean>;
  /** 键为 `批次|目录`，值为选中的项。 */
  choices: Record<string, string>;
}

export function isSelected(change: WorkbenchChange, selection: Selection): boolean {
  if (!change.selectable) return false;
  if (change.conflictPath) return selection.choices[`${change.batch}|${change.conflictPath}`] === change.id;
  return selection.touched[change.key] ?? change.defaultSelected;
}

/** 这一批要执行的项；没显示出来的一律不执行。 */
export function selectedIds(batch: Batch, changes: WorkbenchChange[], selection: Selection): Set<string> {
  return new Set(changes.filter((change) => change.batch === batch.key && isSelected(change, selection)).map((change) => change.id));
}

/** 后端要求同一目录的多个来源必须选一个；这里给出还没选的目录。 */
export function unresolvedConflicts(batch: Batch, selection: Selection): string[] {
  return batch.conflicts.map((conflict) => conflict.path).filter((path) => !selection.choices[`${batch.key}|${path}`]);
}

const contentKey = (batch: Batch) => new Map(batch.items.map((item) => [`${batch.key}|${item.id}`, JSON.stringify(item)]));

/** 重新预览后，勾选只对没变的内容继续有效；内容变了、项没了或目录冲突变了，都要本人重新看过再选。 */
export function pruneSelection(selection: Selection, before: Batch[], after: Batch[]): Selection {
  const [old, now] = [before, after].map((batches) => new Map(batches.flatMap((batch) => [...contentKey(batch)])));
  const clashes = new Set(after.flatMap((batch) => batch.conflicts.map((conflict) => `${batch.key}|${conflict.path}`)));
  return {
    touched: Object.fromEntries(Object.entries(selection.touched).filter(([key]) => now.has(key) && old.get(key) === now.get(key))),
    choices: Object.fromEntries(Object.entries(selection.choices).filter(([key, id]) => {
      const item = `${key.slice(0, key.indexOf("|"))}|${id}`;
      return clashes.has(key) && old.get(item) === now.get(item);
    })),
  };
}

// ── 执行 ──────────────────────────────────────────────────────────────

export interface ExecutionStep {
  batch: Batch;
  wanted: Set<string>;
}

export interface ResultItem {
  id: string;
  result?: string;
  reason?: string;
  /** 被换掉或移走的本机内容备份在哪里。 */
  backup?: string;
}

export interface ExecutionOutcome {
  succeeded: number;
  failures: string[];
  backups: string[];
  /** 已经写入的 [批次, 名称, 目标]。 */
  done: [string, string, string][];
}

function adjustments(items: BatchItem[], wanted: Set<string>) {
  return {
    select: items.filter((item) => item.selectable && wanted.has(item.id) && !item.backendSelected).map((item) => item.id),
    deselect: items.filter((item) => item.selectable && !wanted.has(item.id) && item.backendSelected).map((item) => item.id),
  };
}

/** 勾选的每一项是否还是用户看到的那个内容。 */
function sameContent(shown: Batch, current: Batch, wanted: Set<string>): boolean {
  const content = (batch: Batch) =>
    JSON.stringify([
      batch.items.filter((item) => wanted.has(item.id)).sort((a, b) => a.id.localeCompare(b.id)),
      batch.conflicts.filter((conflict) => conflict.items.some((id) => wanted.has(id))),
    ]);
  return content(shown) === content(current);
}

/**
 * 逐批执行。前面的批次写入后，后面批次的编号可能因此失效：重新预览一次，
 * 勾选项与用户看到的完全一致才用新编号继续，否则不写入并说明。
 */
export async function executeBatches(
  steps: ExecutionStep[],
  io: {
    refresh: (batch: Batch) => Promise<Batch>;
    confirm: (batch: Batch, select: string[], deselect: string[]) => Promise<ResultItem[]>;
  },
): Promise<ExecutionOutcome> {
  const outcome: ExecutionOutcome = { succeeded: 0, failures: [], backups: [], done: [] };
  let written = false;
  for (const { batch, wanted } of steps) {
    if (wanted.size === 0) continue;
    const names = [...new Set(batch.items.filter((item) => wanted.has(item.id)).map((item) => item.name))].join("、");
    try {
      let current = batch;
      if (written) {
        current = await io.refresh(batch);
        if (!sameContent(batch, current, wanted)) {
          outcome.failures.push(`${names}：内容和刚才看到的不一样了，没有写入。清单已刷新，请重新勾选。`);
          continue;
        }
      }
      const { select, deselect } = adjustments(current.items, wanted);
      written = true;
      for (const item of await io.confirm(current, select, deselect)) {
        if (item.backup) outcome.backups.push(item.backup);
        if (item.result === "succeeded") {
          outcome.succeeded += 1;
          const shown = batch.items.find((entry) => entry.id === item.id);
          if (shown) outcome.done.push([batch.key, shown.name, shown.target]);
          const along = batch.items.filter((entry) => shown?.sharedRoot && isMerged(entry) && entry.path === shown.path && entry.name === shown.name && entry.action === shown.action);
          outcome.done.push(...along.map((entry): [string, string, string] => [batch.key, entry.name, entry.target]));
        }
        if (item.result === "failed") outcome.failures.push(`${item.id}：${item.reason ?? "执行失败"}`);
      }
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      outcome.failures.push(
        reason.includes("失效") ? `${names}：执行前资源库或目标目录又变了，没有写入。清单已刷新，请重新勾选。` : `${names}：${reason}`,
      );
    }
  }
  return outcome;
}

/** 写入成功的意图已经实现，清掉；失败和没勾选的继续留在变更中心。 */
export function settleIntents(intents: Intents, done: ExecutionOutcome["done"]): Intents {
  let next = intents;
  for (const [batch, name, target] of done) {
    if (batch.startsWith("version:")) next = dropVersion(next, batch.slice("version:".length));
    else if (batch.startsWith("skill:")) next = wantSkill(next, batch.slice("skill:".length), target, null);
    else if (batch === "mcp:wanted") next = { ...next, mcp: without(next.mcp, `${name}=${target}`) };
    else if (batch === "maintenance:wanted") next = { ...next, maintenance: without(next.maintenance, `${name}=${target}`) };
  }
  return next;
}
