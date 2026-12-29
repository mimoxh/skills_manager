import { FileText, FolderInput, GitBranch, PencilLine, Trash2, WandSparkles } from "lucide-react";

/** 展开侧栏和「更多」菜单共用入口，紧凑时仍能从菜单打开。 */
export const TASK_LINKS = [
  { task: "adopt", icon: FolderInput, label: "接管已有 Skill" },
  { task: "upstream", icon: GitBranch, label: "上游更新" },
  { task: "drafts", icon: FileText, label: "草稿" },
  { task: "review", icon: WandSparkles, label: "AI 分类待审" },
  { task: "edits", icon: PencilLine, label: "本机修改" },
  { task: "trash", icon: Trash2, label: "回收站与历史" },
] as const;
