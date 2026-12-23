/** 同步冲突怎么说给人听。选项由后端的 `resolutions` 决定，这里只负责文字。 */
import type { LibrarySyncConflict, LibrarySyncConflictSide } from "../types";
import { names, shortRevision, since } from "./text";

const KINDS: Record<string, string> = {
  recommended: "推荐版本",
  skillCategories: "分类",
  variantTargets: "变体的适用工具",
  verification: "验证结果",
  mcpServer: "MCP 服务",
  category: "分类清单",
  skillTombstone: "保留还是删除",
  sameName: "同名内容",
};

const WHY: Record<string, string> = {
  modify: "两台设备各自改过，内容不同",
  deleteModify: "一台设备删除了它，另一台又改过",
  sameName: "另一台设备有同名、内容不同的 Skill",
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** 冲突针对的 Skill：后端没单独给出时从 skill/<名称>/… 或 variant/<名称>/… 取。 */
export function conflictSubject(conflict: LibrarySyncConflict): string | null {
  if (conflict.skill) return conflict.skill;
  const [scope, name] = (conflict.key ?? "").split("/");
  return name && ["skill", "variant", "mcp"].includes(scope) ? decodeURIComponent(name) : null;
}

export function conflictTitle(conflict: LibrarySyncConflict): string {
  const subject = conflictSubject(conflict) ?? (conflict.key ? decodeURIComponent(conflict.key) : "");
  return `${subject} · ${KINDS[conflict.kind] ?? conflict.kind}`.replace(/^ · /, "");
}

export const conflictWhy = (conflict: LibrarySyncConflict) => WHY[conflict.category] ?? "两台设备的内容不同";

export const deviceLabel = (device: string) => `设备 ${device.length > 8 ? device.slice(0, 8) : device}`;

export function sideValue(conflict: LibrarySyncConflict, side: LibrarySyncConflictSide): string {
  const { value } = side;
  const { kind } = conflict;
  if (value === null) return kind === "skillCategories" ? "没有分类" : "已删除";
  if (!isRecord(value)) return String(value);
  const list = (key: string) => (Array.isArray(value[key]) ? (value[key] as unknown[]) : null);
  if (kind === "recommended") {
    const version = typeof value.version === "string" ? value.version : "";
    const revision = typeof value.revision === "string" ? shortRevision(value.revision) : "";
    return [version && `v${version}`, revision].filter(Boolean).join(" · ") || "有推荐版本";
  }
  if (kind === "skillTombstone") {
    const modified = isRecord(value.modifiedKeys) ? Object.keys(value.modifiedKeys).length : 0;
    const parts = [`${list("entries")?.length ?? 0} 个修订`];
    if (list("addedEntries")?.length) parts.push(`新增 ${list("addedEntries")!.length} 个`);
    if (modified) parts.push(`改过 ${modified} 处`);
    return parts.join("，");
  }
  if (list("revisions")) return `${list("revisions")!.length} 个修订`;
  if (list("categories")) return list("categories")!.length ? names(list("categories")!.map(String)) : "没有分类";
  if (list("targets")) return names(list("targets")!.map(String)) || "没有指定工具";
  if (typeof value.name === "string") return value.name;
  return "有内容";
}

export const sideWhen = (side: LibrarySyncConflictSide) => (side.stampAt ? since(side.stampAt) : "");
