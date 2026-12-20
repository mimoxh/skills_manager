import type { AgentProfile } from "../types";

export interface VerificationTargetOption {
  value: string;
  label: string;
}

export const BASE_VERIFICATION_TARGET_OPTIONS: VerificationTargetOption[] = [
  { value: "codex", label: "Codex" },
  { value: "claudeCode", label: "Claude Code" },
  { value: "claude", label: "Claude" },
  { value: "claudeCowork", label: "Claude Desktop Cowork" },
  { value: "cursor", label: "Cursor" },
  { value: "trae", label: "Trae" },
  { value: "opencode", label: "OpenCode" },
  { value: "cherryStudio", label: "Cherry Studio" },
];

export function verificationTargetOptions(customAgents: AgentProfile[]): VerificationTargetOption[] {
  return [
    ...BASE_VERIFICATION_TARGET_OPTIONS,
    ...customAgents.map((agent) => ({ value: agent.id, label: agent.name })),
  ];
}
