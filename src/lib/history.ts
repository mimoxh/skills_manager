/** 历史状态写成一行话。值由后端给出，结构见 library_history.rs。 */
import type { LibraryMcpServer } from "../types";
import { launchWords, names } from "./text.ts";

interface SkillState {
  categories?: { name: string; locked?: boolean }[];
  variants?: Record<string, { targets?: string[]; recommended?: { version: string } | null }>;
}

export function describeState(kind: "skill" | "mcp", value: unknown): string {
  if (!value || typeof value !== "object") return "已删除";
  if (kind === "mcp") return launchWords(value as LibraryMcpServer).join(" ") || "有内容";
  const { categories = [], variants = {} } = value as SkillState;
  const recommended = Object.entries(variants)
    .filter(([, variant]) => variant.recommended)
    .map(([name, variant]) => `${name === "general" ? "" : `${name} `}推荐 v${variant.recommended!.version}`);
  return [
    categories.length ? `分类 ${names(categories.map((category) => category.name))}${categories.some((category) => category.locked) ? "（已锁定）" : ""}` : "待分类",
    ...recommended,
  ].join("；");
}
