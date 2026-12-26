import type { AgentProfile } from "../../types";

export function adapterText(agent: AgentProfile, key: string): string {
  const value = agent.adapterConfig?.[key];
  return typeof value === "string" ? value : "";
}

export type McpFormat = "generic" | "claude" | "opencode" | "codex" | "trae";

export const MCP_FORMATS: { value: McpFormat | ""; label: string }[] = [
  { value: "", label: "不使用 MCP" },
  { value: "generic", label: "通用 JSON" },
  { value: "claude", label: "Claude（JSON）" },
  { value: "opencode", label: "OpenCode（JSON）" },
  { value: "codex", label: "Codex（TOML）" },
  { value: "trae", label: "Trae（JSON）" },
];

/** 配置文件的扩展名：内置工具看默认位置，自定义工具按格式（codex 是 TOML）。 */
export function mcpExtension(format: string, defaultPath?: string): string {
  if (defaultPath) {
    const extension = defaultPath.split(".").pop();
    if (extension && extension !== defaultPath) return extension;
  }
  return format === "codex" ? "toml" : "json";
}
