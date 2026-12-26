import {
  Asterisk, Bot, Box, Boxes, Braces, Cherry, CircleDot, Code, Compass, Cpu, Feather, FolderSymlink, Hexagon, Orbit, Rabbit, Send, Shell, Sparkles, SquareTerminal,
  Workflow, type LucideIcon,
} from "lucide-react";

const ICONS: Record<string, LucideIcon> = {
  claudeCode: Asterisk,
  codex: Hexagon,
  trae: Braces,
  cursor: Box,
  claude: Sparkles,
  claudeCowork: Boxes,
  opencode: Code,
  cherryStudio: Cherry,
  antigravity: Orbit,
  devin: Workflow,
  mimocode: Rabbit,
  xiaomiMimo: Cpu,
  alma: Feather,
  qoder: CircleDot,
  qoderCn: CircleDot,
  dsh: Shell,
  orcaBots: Bot,
  hermes: Send,
  kiro: Compass,
  shared: FolderSymlink,
};

/** 工具图标；自定义工具（`custom:…`）用终端。 */
export function toolIcon(target: string): LucideIcon {
  return ICONS[target] ?? SquareTerminal;
}

/** 位置窄时用的短名。 */
export const briefName = (name: string) => (name === "Claude Desktop Cowork" ? "Cowork" : name);
