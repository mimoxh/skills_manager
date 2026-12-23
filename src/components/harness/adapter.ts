import type { AgentProfile, AgentType } from "../../types";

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

/** 内置工具里能改 MCP 配置位置的几种，以及不填时用的默认位置。 */
export const MCP_DEFAULTS: Partial<Record<AgentType, string>> = {
  opencode: "~/.opencode.json",
  codex: "~/.codex/config.toml",
  claudeCode: "~/.claude.json",
  trae: "~/.trae/mcp.json",
};

export function mcpExtension(type: AgentType, format: string): string {
  return type === "codex" || format === "codex" ? "toml" : "json";
}
