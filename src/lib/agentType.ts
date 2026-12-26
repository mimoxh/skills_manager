import type { AgentType } from "../types";

/** 兼容 Rust 端 OpenCode 的旧序列化值；state.json 与后端格式保持不变。 */
export function normalizeAgentType(type: string): AgentType {
  return (type === "openCode" ? "opencode" : type) as AgentType;
}

/** 应用内置引擎和彼此隔离的 Bot 目录：只供查看，不进工具列表，也不写入。 */
export const isReadonlyTool = (type: AgentType) => type === "xiaomiMimo" || type === "orcaBots";
