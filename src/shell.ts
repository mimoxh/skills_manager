import { createContext, useContext } from "react";
import type { AppState } from "./hooks/useAppState";
import type { ShowToast } from "./hooks/useToasts";
import type { Updates } from "./hooks/useUpdates";
import type { Theme } from "./hooks/useTheme";
import type { Workbench } from "./hooks/useWorkbench";

export type View = "workbench" | "skills" | "mcp" | "agents" | "settings";
export type DrawerTab = "approve" | "change" | "conflict" | "log";
/** 占用 Skills 详情区的单项任务。 */
export type SkillTask = "import" | "adopt" | "upstream" | "drafts" | "review" | "edits" | "trash";
export type CategoryFilter = { kind: "all" } | { kind: "uncategorized" } | { kind: "category"; name: string };

export interface SkillsPlace {
  filter: CategoryFilter;
  skill: string | null;
  task: SkillTask | null;
  /** 草稿页要展开的那一份。 */
  draft: string | null;
}

/** 跳过去后要定位并闪一下的卡片。 */
export interface Flash {
  id: string;
}

export interface Shell {
  state: AppState;
  wb: Workbench;
  theme: Theme;
  updates: Updates;
  toast: ShowToast;
  view: View;
  go: (view: View, flash?: string) => void;
  flash: Flash | null;
  skills: SkillsPlace;
  setSkills: (update: Partial<SkillsPlace> | ((current: SkillsPlace) => Partial<SkillsPlace>)) => void;
  openSkill: (name: string) => void;
  openTask: (task: SkillTask) => void;
  openDrawer: (tab: DrawerTab) => void;
  manageCategories: () => void;
  sync: { busy: boolean; run: () => Promise<void> };
  /** 资源库与本机工具都重新读取。 */
  refreshAll: () => Promise<void>;
  /** 改分类之后用：在后台重读和分类有关的几项，不要等它。读不到会提示；返回是否读到。 */
  refreshCategories: () => Promise<boolean>;
  /** 执行一段操作：出错弹提示，返回是否成功。 */
  attempt: (task: () => Promise<unknown>, done?: string) => Promise<boolean>;
}

export const ShellContext = createContext<Shell | null>(null);

export function useShell(): Shell {
  const shell = useContext(ShellContext);
  if (!shell) throw new Error("useShell 只能在 App 内使用");
  return shell;
}
