/**
 * 一个 Skill 在每个工具里的真实状态：有安装记录、只在磁盘上、读不出来，还是真的没有。
 * 工具按顺序读多个目录（自己的、共享的、别家的），卡片、工作台和 Skills 页都从这里取同一份数据。
 * 只有纯函数，规则由 tests/ui 覆盖。
 */
import type { InstallHarness, InstallListing, InstallRecordView, LocalCopyView } from "../types";
import { touches, type WorkbenchChange } from "./changes.ts";

export type PlaceState = "managed" | LocalCopyView["state"] | "broken" | "absent";
type From = "own" | "shared" | "foreign";

export interface Place {
  harness: InstallHarness;
  state: PlaceState;
  /** 内容在哪种目录里；没有内容时不给出。 */
  from?: From;
  record?: InstallRecordView;
  /** 目录里已有、但没有安装记录的那一份。 */
  copy?: LocalCopyView;
  change?: WorkbenchChange;
  /** 这一份的登记项；能不能登记看它的 `selectable`。 */
  register?: WorkbenchChange;
  /** 工具目录读不出来的原因。 */
  broken?: string;
}

/** 这里只用到工作台的一部分。 */
export interface PlaceSource {
  data: { installs: InstallListing | null };
  changes: WorkbenchChange[];
}

/** 同一目录里有多份时，先看最接近能直接管理的。 */
const RANK: LocalCopyView["state"][] = ["registrable", "linked", "renamed", "modified", "unmanaged", "unreadable"];

/** 可以往里装 Skill 的工具；应用内置引擎和彼此隔离的 Bot 只供查看。 */
export const usableHarnesses = (installs: InstallListing | null): InstallHarness[] => installs?.harnesses.filter((harness) => harness.writable) ?? [];

export function placesOf(skill: string, wb: PlaceSource, broken: Map<string, string>): Place[] {
  const { installs } = wb.data;
  if (!installs) return [];
  const changes = wb.changes.filter((change) => change.name === skill && change.source !== "mcp" && change.source !== "maintenance");
  const inRoot = (rootId: string) => ({
    record: installs.installs.find((item) => item.skill === skill && item.rootId === rootId),
    copy: installs.localCopies.filter((item) => item.skill === skill && item.rootId === rootId).sort((a, b) => RANK.indexOf(a.state) - RANK.indexOf(b.state))[0],
  });
  return usableHarnesses(installs).map((harness): Place => {
    const roots = [...harness.readRoots].sort((a, b) => a.priority - b.priority);
    const found = (kinds: string[]) => roots.filter((root) => kinds.includes(root.kind)).map((root) => ({ kind: root.kind as From, ...inRoot(root.rootId) })).find((hit) => hit.record || hit.copy);
    const mine = found(["own", "shared"]);
    const hit = mine ?? found(["foreign"]);
    const record = mine?.record;
    const copy = record ? undefined : mine?.copy;
    const failed = broken.get(harness.target) ?? harness.readError;
    const own = changes.filter((change) => change.action !== "register");
    return {
      harness,
      state: failed ? "broken" : record ? "managed" : copy?.state ?? (hit ? "foreign" : "absent"),
      from: hit?.kind,
      record,
      copy,
      change: own.find((change) => change.target === harness.target)
        // 自己目录里有单独一份时用的是那一份，共享目录怎么变都不影响它。
        ?? (mine?.kind === "own" ? undefined : own.find((change) => touches(change, harness.target) || (change.target === "shared" && mine))),
      register: copy && changes.find((change) => change.action === "register" && change.path === copy.path),
      broken: failed,
    };
  });
}

export const STATE_TEXT: Record<PlaceState, string> = {
  managed: "已管理",
  registrable: "已安装，未登记",
  linked: "外部链接，只读",
  renamed: "已安装（异名）",
  modified: "已安装（内容不同）",
  unmanaged: "未接管",
  unreadable: "目录里有，但读不出来",
  system: "系统自带，只读",
  builtin: "应用内置，只读",
  isolated: "Bot 私有，只读",
  foreign: "可用（来自其他工具的目录）",
  broken: "读取失败",
  absent: "未安装",
};

export const placeText = (place: Pick<Place, "state" | "from" | "copy">): string => {
  if (place.state === "linked" && place.copy?.sameContent === false) return "外部链接，内容不同";
  return place.state === "managed" && place.from === "shared" ? "已管理（共享目录）" : STATE_TEXT[place.state];
};

export type InstallsStatus = { state: "ready" | "loading" } | { state: "failed"; reason?: string };

/** 安装记录读到了没有；没读到之前什么都不能断定。 */
export function installsStatus(wb: { data: { installs: InstallListing | null }; loading: boolean; readErrors: string[] }): InstallsStatus {
  if (wb.data.installs) return { state: "ready" };
  if (wb.loading) return { state: "loading" };
  const reason = wb.readErrors.find((error) => error.startsWith("安装记录"));
  return reason ? { state: "failed", reason } : { state: "failed" };
}

/** 列表里的一句话；有已管理的就只看图标，不再写字。 */
export function whereText(places: Place[], status: InstallsStatus): string {
  if (status.state === "loading") return "正在读取…";
  if (status.state === "failed") return "读取失败";
  if (places.some((place) => place.record)) return "";
  const labels = [...new Set(places.filter((place) => place.copy).map(placeText))];
  if (labels.length) return labels.length === 1 ? labels[0] : "已安装，未登记";
  const broken = places.filter((place) => place.broken).length;
  if (!broken) return "未安装";
  return broken === places.length ? "读取失败" : "部分工具读取失败";
}

// —— 一个工具里有什么 ——

export interface SkillAt {
  skill: string;
  path: string;
  state: PlaceState;
  from: From;
  record?: InstallRecordView;
  copy?: LocalCopyView;
}

const pathKey = (path: string) => (/^[a-z]:|\\/i.test(path) ? path.replace(/\\/g, "/").toLowerCase() : path);

/** 某个工具实际能用到的 Skill，和 `counts.total` 数的是同一批。 */
export function skillsIn(installs: InstallListing | null, harness: InstallHarness | undefined): SkillAt[] {
  if (!installs || !harness) return [];
  const kinds = new Map(harness.readRoots.map((root) => [root.rootId, root.kind]));
  const records = new Map(installs.installs.map((item) => [pathKey(item.path), item]));
  const copies = new Map([...installs.readonlyCopies, ...installs.localCopies].map((item) => [pathKey(item.path), item]));
  return harness.skills.map((path) => {
    const record = records.get(pathKey(path));
    const copy = record ? undefined : copies.get(pathKey(path));
    const kind = kinds.get((record ?? copy)?.rootId ?? "");
    return {
      skill: record?.skill ?? copy?.skill ?? path.split(/[\\/]/).pop() ?? path,
      path,
      // 数到了却对不上任何一条时，至少能确定它没有登记。
      state: record ? "managed" : copy?.state ?? "registrable",
      from: kind === "shared" || kind === "foreign" ? kind : "own",
      record,
      copy,
    };
  });
}

/** 工具卡底部的一句话。只有全部由资源库管理时才说一致。 */
export function cardText(installs: InstallListing | null, harness: InstallHarness | undefined): { text: string; act?: "adopt" } {
  const here = skillsIn(installs, harness);
  const count = (...states: PlaceState[]) => here.filter((item) => states.includes(item.state)).length;
  const unmanaged = count("unmanaged");
  const loose = count("registrable", "renamed", "modified", "unreadable");
  const readonly = count("linked");
  const foreign = count("foreign", "system", "builtin", "isolated");
  if (unmanaged) return { text: `${unmanaged} 个 Skill 未接管`, act: "adopt" };
  if (loose) return { text: `${loose} 个 Skill 没有登记，不由资源库管理`, act: "adopt" };
  if (readonly) return { text: `${readonly} 个是外部链接，只读显示` };
  if (foreign) return { text: `${foreign} 个来自其他工具的目录，只读显示` };
  return { text: here.length ? "和资源库一致" : "这里还没有 Skill" };
}

// —— 不由资源库管理的 ——

export interface UnmanagedSkill {
  skill: string;
  where: string[];
  copies: LocalCopyView[];
}

/** 本机有、资源库里没有的 Skill；同名的合成一行，写明在哪些目录。 */
export function unmanagedSkills(installs: InstallListing | null): UnmanagedSkill[] {
  const rows = new Map<string, UnmanagedSkill>();
  for (const copy of installs?.localCopies ?? []) {
    if (copy.state !== "unmanaged") continue;
    const row = rows.get(copy.skill) ?? { skill: copy.skill, where: [], copies: [] };
    if (!row.where.includes(copy.targetName)) row.where.push(copy.targetName);
    row.copies.push(copy);
    rows.set(copy.skill, row);
  }
  return [...rows.values()];
}

export interface ReadonlyGroup {
  key: string;
  target: string;
  name: string;
  kind: "system" | "builtin" | "isolated";
  copies: LocalCopyView[];
}

/** 系统自带、应用内置和 Bot 私有的：只供查看，不进任何主计数。 */
export function readonlyGroups(installs: InstallListing | null): ReadonlyGroup[] {
  const groups = new Map<string, ReadonlyGroup>();
  for (const copy of installs?.readonlyCopies ?? []) {
    if (copy.state !== "system" && copy.state !== "builtin" && copy.state !== "isolated") continue;
    const key = `${copy.agentId}|${copy.state}`;
    const group = groups.get(key) ?? { key, target: copy.target, name: copy.targetName, kind: copy.state, copies: [] };
    group.copies.push(copy);
    groups.set(key, group);
  }
  return [...groups.values()];
}

/** 本机有哪些内容不由资源库管理；全都一致时为空。 */
export function outsideText(installs: InstallListing | null): string {
  const names = (...states: LocalCopyView["state"][]) => new Set(installs?.localCopies.filter((copy) => states.includes(copy.state)).map((copy) => copy.skill)).size;
  const unmanaged = names("unmanaged");
  const loose = names("registrable", "renamed", "modified", "unreadable");
  const linked = names("linked");
  const parts = [unmanaged && `${unmanaged} 个 Skill 未接管`, loose && `${loose} 个没有登记`, linked && `${linked} 个是外部链接，只读显示`].filter(Boolean);
  return parts.length ? `${parts.join("，")}；在 Skills 页可以看到原因。` : "";
}
