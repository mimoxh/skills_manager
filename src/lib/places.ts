/**
 * 一个 Skill 在每个工具里的真实状态：有安装记录、只在磁盘上、读不出来，还是真的没有。
 * 只有纯函数，规则由 tests/ui 覆盖。
 */
import type { InstallHarness, InstallListing, InstallRecordView, LocalCopyView } from "../types";
import type { WorkbenchChange } from "./changes";

export type PlaceState = "managed" | LocalCopyView["state"] | "broken" | "absent";

export interface Place {
  harness: InstallHarness;
  state: PlaceState;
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

/** 同一工具里有多份时，先看最接近能直接管理的。 */
const RANK: LocalCopyView["state"][] = ["registrable", "linked", "renamed", "modified", "unreadable"];

export function placesOf(skill: string, wb: PlaceSource, broken: Map<string, string>): Place[] {
  const { installs } = wb.data;
  if (!installs) return [];
  const changes = wb.changes.filter((change) => change.name === skill && change.source !== "mcp" && change.source !== "maintenance");
  return installs.harnesses.map((harness): Place => {
    const here = (item: { skill: string; target: string; agentId: string }) => item.skill === skill && item.target === harness.target && item.agentId === harness.agentId;
    const record = installs.installs.find(here);
    const copy = record ? undefined : installs.localCopies.filter(here).sort((a, b) => RANK.indexOf(a.state) - RANK.indexOf(b.state))[0];
    const failed = broken.get(harness.target) ?? harness.readError;
    return {
      harness,
      state: failed ? "broken" : record ? "managed" : copy?.state ?? "absent",
      record,
      copy,
      change: changes.find((change) => change.target === harness.target && change.action !== "register"),
      register: copy && changes.find((change) => change.action === "register" && change.path === copy.path),
      broken: failed,
    };
  });
}

const TEXT: Record<PlaceState, string> = {
  managed: "已管理",
  registrable: "已安装，未登记",
  linked: "已安装（链接）",
  renamed: "已安装（异名）",
  modified: "已安装（内容不同）",
  unreadable: "目录里有，但读不出来",
  broken: "读取失败",
  absent: "未安装",
};

export const placeText = (place: Place): string =>
  place.state === "linked" && place.copy?.sameContent === false ? "已安装（链接，内容不同）" : TEXT[place.state];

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

/** 某个工具里没有登记的 Skill；已有安装记录的不重复算。 */
export function copiesOf(installs: InstallListing | null, agentId: string): string[] {
  if (!installs) return [];
  const managed = new Set(installs.installs.filter((install) => install.agentId === agentId).map((install) => install.skill));
  return [...new Set(installs.localCopies.filter((copy) => copy.agentId === agentId && !managed.has(copy.skill)).map((copy) => copy.skill))];
}
