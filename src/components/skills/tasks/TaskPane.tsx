import type { ReactNode } from "react";
import { X } from "lucide-react";
import { useShell, type SkillTask } from "../../../shell";
import { IconButton } from "../../ui/kit";
import { AdoptTask } from "./AdoptTask";
import { DraftsTask } from "./DraftsTask";
import { ImportTask } from "./ImportTask";
import { LocalEditsTask } from "./LocalEditsTask";
import { ReviewTask } from "./ReviewTask";
import { TrashTask } from "./TrashTask";
import { UpstreamTask } from "./UpstreamTask";

const TASKS: Record<SkillTask, { title: string; text: string; body: () => ReactNode }> = {
  import: { title: "导入 Skill", text: "从文件夹、ZIP 或 Git 仓库读取，确认后才写入资源库。", body: () => <ImportTask /> },
  adopt: { title: "接管已有 Skill", text: "工具目录里有、资源库里还没有的 Skill。接管会存一份到资源库，原件不动。", body: () => <AdoptTask /> },
  upstream: { title: "上游更新", text: "只有点检查时才会访问来源；确认前不会写入资源库，也不会改动任何工具。", body: () => <UpstreamTask /> },
  drafts: { title: "草稿", text: "草稿只在本机保留 7 天，通过验证后才能入库。原版不会被改动。", body: () => <DraftsTask /> },
  review: { title: "AI 分类待审", text: "批准会写入分类并锁定，之后不再自动改动。", body: () => <ReviewTask /> },
  edits: { title: "本机修改", text: "有人在工具目录或资源库里直接改了内容，相关的分发已暂停，选一种处理方式。", body: () => <LocalEditsTask /> },
  trash: { title: "回收站与历史", text: "删掉的内容保留 30 天，期间可以恢复；恢复不会直接改动工具。", body: () => <TrashTask /> },
};

/** 从详情进入的任务可回到原详情。 */
export function TaskPane({ task }: { task: SkillTask }) {
  const { setSkills, skills } = useShell();
  const { title, text, body } = TASKS[task];
  return (
    <section aria-label={title} data-task={task}>
      <div className="sm-row sm-task-head">
        <div className="sm-grow"><h2 className="sm-name">{title}</h2><p className="sm-t2">{text}</p></div>
        <IconButton icon={X} label={skills.skill ? "返回详情" : "关闭任务"} onClick={() => setSkills({ task: null })} />
      </div>
      <div className="sm-task">{body()}</div>
    </section>
  );
}
