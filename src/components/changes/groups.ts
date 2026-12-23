import type { WorkbenchChange } from "../../lib/changes";

export interface TargetGroup {
  target: string;
  name: string;
  changes: WorkbenchChange[];
}

export function groupByTarget(changes: WorkbenchChange[]): TargetGroup[] {
  const map = new Map<string, TargetGroup>();
  for (const change of changes) {
    const group = map.get(change.target) ?? { target: change.target, name: change.targetName, changes: [] };
    group.changes.push(change);
    map.set(change.target, group);
  }
  return [...map.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** 几个来源要写进同一个目录：可能跨工具，单独列出来让本人选。 */
export function clashesOf(changes: WorkbenchChange[]): { key: string; path: string; changes: WorkbenchChange[] }[] {
  const map = new Map<string, { key: string; path: string; changes: WorkbenchChange[] }>();
  for (const change of changes) {
    if (!change.conflictPath) continue;
    const key = `${change.batch}|${change.conflictPath}`;
    const clash = map.get(key) ?? { key, path: change.conflictPath, changes: [] };
    clash.changes.push(change);
    map.set(key, clash);
  }
  return [...map.values()];
}
