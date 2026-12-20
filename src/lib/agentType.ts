import type { AgentType } from "../types";

/** 兼容 Rust 端 OpenCode 的旧序列化值；state.json 与后端格式保持不变。 */
export function normalizeAgentType(type: string): AgentType {
  return (type === "openCode" ? "opencode" : type) as AgentType;
}
