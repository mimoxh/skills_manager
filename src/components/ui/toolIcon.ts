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

/** 工具图标；自定义工具（`custom:…`）用终端。一份工具的几份配置（`qoder.cli`）用工具自己的图标。 */
export function toolIcon(target: string): LucideIcon {
  if (!target.startsWith("custom:")) {
    const tool = target.split(".")[0];
    if (tool in ICONS) return ICONS[tool];
  }
  return ICONS[target] ?? SquareTerminal;
}

/** 位置窄时用的短名。 */
export const briefName = (name: string) => (name === "Claude Desktop Cowork" ? "Cowork" : name);
