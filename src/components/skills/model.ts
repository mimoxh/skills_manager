/** Skills 页用到的派生数据。 */
import { targetOf } from "../../lib/text";
import type { Workbench } from "../../hooks/useWorkbench";
import type { WorkbenchChange } from "../../lib/changes";
import type { CategoryFilter } from "../../shell";
import type { AgentProfile, InstallHarness, InstallRecordView, LibraryRevisionEntry, LibrarySkillEntry, LibraryVariantEntry } from "../../types";

export const revisionsOf = (skill: LibrarySkillEntry): LibraryRevisionEntry[] =>
  skill.variants.flatMap((variant) => variant.versions.flatMap((version) => version.revisions));

export const generalVariant = (skill: LibrarySkillEntry): LibraryVariantEntry | undefined =>
  skill.variants.find((variant) => variant.name === "general") ?? skill.variants[0];

export const recommendedVersion = (skill: LibrarySkillEntry) => generalVariant(skill)?.recommended?.version ?? null;

/** 推荐修订本身出问题时整个 Skill 停止分发；其他修订有问题只在版本页提示。 */
export function integrityFlag(skill: LibrarySkillEntry): { label: string; blocking: boolean } | null {
  const recommended = new Set(skill.variants.map((variant) => variant.recommended?.revision));
  const broken = revisionsOf(skill).filter((revision) => revision.integrity !== "ok");
  if (!broken.length) return null;
  const blocking = broken.some((revision) => recommended.has(revision.revision));
  return { label: broken.some((revision) => revision.integrity === "mismatch") ? "指纹不符" : "修订缺失", blocking };
}

export function filterSkills(skills: LibrarySkillEntry[], filter: CategoryFilter, query: string): LibrarySkillEntry[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const wanted = filter.kind === "category" ? filter.name.trim().toLowerCase() : null;
  return skills.filter((skill) => {
    if (filter.kind === "uncategorized" && skill.categories.length) return false;
    if (wanted !== null && !skill.categories.some((category) => category.name.trim().toLowerCase() === wanted)) return false;
    const text = `${skill.name} ${skill.description ?? ""}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
}

export const filterLabel = (filter: CategoryFilter) => (filter.kind === "all" ? "全部" : filter.kind === "uncategorized" ? "待分类" : filter.name);

export interface Place {
  harness: InstallHarness;
  record?: InstallRecordView;
  change?: WorkbenchChange;
  /** 预设报告读取失败的原因。 */
  broken?: string;
}

/** 这个 Skill 在每个工具里的状态：装了哪个版本、有没有待执行的变更。 */
export function placesOf(skill: string, wb: Workbench, broken: Map<string, string>): Place[] {
  const { installs } = wb.data;
  return (installs?.harnesses ?? []).map((harness) => ({
    harness,
    record: installs!.installs.find((install) => install.skill === skill && install.target === harness.target && install.agentId === harness.agentId),
    change: wb.changes.find((change) => change.name === skill && change.target === harness.target && change.source !== "mcp" && change.source !== "maintenance"),
    broken: broken.get(harness.target),
  }));
}

/** 读取失败的工具：键为目标。 */
export function brokenTargets(presets: { status: string; agentIds: string[]; type: string; message: string | null }[], agents: AgentProfile[]): Map<string, string> {
  const map = new Map<string, string>();
  for (const preset of presets) {
    if (preset.status !== "unreadable") continue;
    map.set(preset.type, preset.message ?? "目录不可读");
    for (const agent of agents) if (preset.agentIds.includes(agent.id)) map.set(targetOf(agent), preset.message ?? "目录不可读");
  }
  return map;
}
