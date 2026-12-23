/** 把待批准申请的预览整理成「现在 / 批准后」的对照。批准前要让本人看到完整命令，不省略。 */
import type { ChangeRequest, ChangeRequestContent, ChangeRequestMcpDefinition } from "../types";
import { compareWords, launchWords, permissionLines, type Word } from "./text.ts";

export interface Comparison {
  /** 这一段针对什么，例如「Codex 中的 MCP 服务」；只有一段时可以不显示。 */
  label: string;
  before: Word[];
  after: Word[];
  where?: string;
}

function compare(label: string, before: string[], after: string[], where?: string): Comparison {
  return { label, where, ...compareWords(before, after) };
}

function launchComparison(label: string, launch: { before: ChangeRequestMcpDefinition | null; after: ChangeRequestMcpDefinition | null }, where?: string) {
  return compare(label, launchWords(launch.before), launchWords(launch.after), where);
}

/** 只看将要执行的项；没有勾选记录的旧申请全部列出。 */
export function requestItems(request: ChangeRequest) {
  const selected = new Set(request.preview.selected ?? []);
  return (request.preview.items ?? []).filter((item) => selected.size === 0 || selected.has(item.id));
}

export function requestComparisons(request: ChangeRequest): Comparison[] {
  const { preview } = request;
  const list: Comparison[] = requestItems(request)
    .filter((item) => item.launch)
    .map((item) => launchComparison(item.cause ?? item.id, item.launch!, item.configPath));
  if (preview.command) list.push(compare("启动命令", [], launchWords({ command: preview.command, args: preview.args })));
  for (const server of preview.mcpServers ?? []) list.push(launchComparison(`MCP 服务「${server.name}」`, server));
  for (const content of preview.contentChanges ?? []) {
    const before = permissionLines(content.permissions.before);
    const after = permissionLines(content.permissions.after);
    if (before.length || after.length) list.push(compare(`${content.skill} ${content.version} 的权限声明`, before, after));
  }
  return list;
}

/** 工作台卡片上的一行差异：去掉的、新增的，以及变化的脚本。 */
export function requestDelta(request: ChangeRequest): { removed: string[]; added: string[] } {
  const comparisons = requestComparisons(request);
  const changed = (side: "before" | "after") => comparisons.flatMap((item) => item[side].filter((word) => word.changed).map((word) => word.text));
  const scripts = (request.preview.contentChanges ?? []).flatMap((content) =>
    content.files.filter((file) => file.executable && file.change !== "unchanged").map((file) => file.path));
  return { removed: changed("before"), added: [...changed("after"), ...scripts] };
}

const MARKS = { added: "+", removed: "-", modified: "~", unchanged: " " } as const;
const ORDER = { added: 0, modified: 1, removed: 2, unchanged: 3 } as const;

/** 有变化的排前面，脚本再往前。 */
export function contentFiles(content: ChangeRequestContent) {
  return [...content.files]
    .sort((a, b) => ORDER[a.change] - ORDER[b.change] || Number(b.executable) - Number(a.executable) || a.path.localeCompare(b.path))
    .map((file) => ({ ...file, mark: MARKS[file.change] }));
}
