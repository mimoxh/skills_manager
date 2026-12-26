/** 界面上反复用到的短文字。只有纯函数，tests/ui 直接引用。 */
import type {
  AgentProfile,
  ChangeRequest,
  ChangeRequestMcpDefinition,
  DependencyDir,
  HarnessPreset,
  LibraryMcpServer,
  LibraryOrigin,
} from "../types";

export const names = (list: string[]) => list.join("、");

/** 大依赖目录的文件总数和位置；没有就不提示。 */
export function dependencyText(list?: DependencyDir[]): string | null {
  if (!list?.length) return null;
  const files = list.reduce((total, item) => total + item.files, 0);
  return `含 ${files.toLocaleString("zh-CN")} 个依赖文件（${names(list.map((item) => item.path))}）`;
}

export function shortRevision(revision?: string | null): string {
  return revision ? revision.replace(/^sha256:/, "").slice(0, 12) : "—";
}

/** 原因里的完整修订号太长，界面只显示前 12 位。 */
export function readable(text: string): string {
  return text.replace(/sha256:([0-9a-f]{12})[0-9a-f]{52}/g, "$1…");
}

export function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function since(value: string | null | undefined, now = Date.now()): string {
  if (!value) return "从未";
  const minutes = Math.floor((now - new Date(value).getTime()) / 60_000);
  if (Number.isNaN(minutes)) return value;
  if (minutes < 1) return "刚刚";
  if (minutes < 60) return `${minutes} 分钟前`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)} 小时前`;
  return `${Math.floor(minutes / 1440)} 天前`;
}

export function fileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} 字节`;
  return bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(1)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

export const ACTIONS: Record<string, string> = {
  install: "安装",
  update: "更新",
  remove: "移除",
  register: "接管登记",
  replace: "替换",
  keepLocal: "保留本机内容",
  keep: "保持",
  pin: "固定",
  unpin: "取消固定",
  rollback: "回退",
};

export const ENTRIES: Record<string, string> = { cli: "命令行", mcp: "AI 工具（MCP）" };

export const REQUEST_STATUS: Record<string, { tone: "ok" | "mute" | "red" | "amber"; label: string }> = {
  pending: { tone: "amber", label: "待批准" },
  approved: { tone: "ok", label: "已批准并执行" },
  rejected: { tone: "mute", label: "已拒绝" },
  invalid: { tone: "mute", label: "已失效" },
  failed: { tone: "red", label: "执行失败" },
};

/** 后端给的一句话摘要；旧申请没有就用标题。 */
export const requestLead = (request: ChangeRequest) => request.summary?.trim() || request.title;

/** 一个 MCP 服务实际会运行或连接的内容，拆成词，方便对照前后差异。 */
export function launchWords(definition: ChangeRequestMcpDefinition | null | undefined): string[] {
  if (!definition) return [];
  const env = Object.entries(definition.env ?? {}).map(([name, value]) => `${name}=${value}`);
  const headers = Object.entries(definition.headers ?? {}).map(([name, value]) => `${name}: ${value}`);
  return [definition.command, ...(definition.args ?? []), definition.url, ...env, ...headers].filter(
    (word): word is string => Boolean(word),
  );
}

export interface Word {
  text: string;
  changed: boolean;
}

/** 逐词对照：只在一边出现的词标出来。 */
export function compareWords(before: string[], after: string[]): { before: Word[]; after: Word[] } {
  const mark = (own: string[], other: string[]): Word[] => {
    const left = [...other];
    return own.map((text) => {
      const at = left.indexOf(text);
      if (at >= 0) left.splice(at, 1);
      return { text, changed: at < 0 };
    });
  };
  return { before: mark(before, after), after: mark(after, before) };
}

/** 权限声明写成「键: 值」一行一条；没有声明时为空。 */
export function permissionLines(value: Record<string, unknown> | null | undefined): string[] {
  return Object.entries(value ?? {}).map(([key, item]) => `${key}: ${typeof item === "string" ? item : JSON.stringify(item)}`);
}

export function originLabel(origin: LibraryOrigin): string {
  const parts: string[] = [];
  if (origin.legacyDir) parts.push(`旧版目录 ${origin.legacyDir}`);
  if (origin.folder) parts.push(`文件夹 ${origin.folder}`);
  if (origin.source) {
    const { sourceUrl, relativePath, ref, commit } = origin.source;
    const at = ref || commit ? `（${ref ?? "默认分支"} @ ${commit?.slice(0, 12) ?? "未知提交"}）` : "";
    parts.push(`Git ${sourceUrl} · ${relativePath ?? "."}${at}`);
  }
  if (origin.archive) parts.push(`ZIP ${origin.archive.path} · ${origin.archive.entry ?? "."}`);
  if (origin.derivedFrom) parts.push(`改自修订 ${shortRevision(origin.derivedFrom)}`);
  return parts.length ? names(parts) : "来源未知";
}

export const targetOf = (agent: AgentProfile) => (agent.type === "custom" ? `custom:${agent.id}` : agent.type);

/** 写入目标属于哪个工具：`qoder.cli` 是 Qoder 的一份配置；自定义工具（`custom:…`）整体就是。 */
export const toolOf = (target: string) => (target.startsWith("custom:") ? target : target.split(".")[0]);

export type McpAccessState = "writable" | "readonly" | "unverified" | "unsupported";

/** MCP 写入状态就是后端给的四种；自定义工具看有没有填全配置格式与文件。 */
export function mcpAccess(agent: AgentProfile, preset?: HarnessPreset): McpAccessState {
  if (agent.type === "custom") {
    const filled = (key: string) => Boolean(String(agent.adapterConfig?.[key] ?? "").trim());
    return filled("mcpFormat") && filled("mcpConfigPath") ? "writable" : "unsupported";
  }
  return preset?.mcp.state ?? "unsupported";
}

/** 一个工具的 MCP 写入位置：内置工具按预设逐份列出（Qoder 的 IDE 与命令行版各一份），自定义工具填全了才有一份。 */
export function mcpPlaces(agent: AgentProfile, preset?: HarnessPreset): { target: string; name: string; path: string | null; writable: boolean; reason: string | null }[] {
  if (agent.type === "custom") {
    if (mcpAccess(agent, preset) !== "writable") return [];
    const path = String(agent.adapterConfig?.mcpConfigPath ?? "").trim();
    return [{ target: targetOf(agent), name: agent.name, path, writable: true, reason: null }];
  }
  return (preset?.mcp.entries ?? []).map((entry) => ({
    target: entry.target,
    name: agent.name + (entry.label ? ` ${entry.label}` : ""),
    path: entry.configPath,
    writable: entry.writable,
    reason: entry.reason,
  }));
}

export interface McpSlot {
  field: string;
  secret: boolean;
  missing: boolean;
  /** 只有本机路径有值；密钥从不回显。 */
  value?: string;
}

export function mcpSlots(server: LibraryMcpServer): McpSlot[] {
  return [
    ...server.secrets.map((field) => ({ field, secret: true, missing: server.missingSecrets.includes(field) })),
    ...server.localPaths.map((field) => ({
      field,
      secret: false,
      missing: server.missingLocalPaths.includes(field),
      value: server.localPathValues?.[field],
    })),
  ];
}
