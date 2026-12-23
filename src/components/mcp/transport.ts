import { Globe, RadioTower, SquareTerminal, type LucideIcon } from "lucide-react";
import type { McpTransport } from "../../types";

export const TRANSPORTS: Record<McpTransport, { label: string; icon: LucideIcon }> = {
  stdio: { label: "本机命令", icon: SquareTerminal },
  http: { label: "HTTP", icon: Globe },
  sse: { label: "SSE", icon: RadioTower },
};

export const ORIGINS: Record<string, string> = { scan: "从工具导入", manual: "粘贴 JSON", sync: "由同步带来" };
