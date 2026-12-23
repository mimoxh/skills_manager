/** 待办的统计与说明：工作台、导航数字和标题共用。 */
import type { WorkbenchData } from "../hooks/useWorkbench";
import type { WorkbenchChange } from "./changes";
import { conflictSubject } from "./conflicts";
import { names, since } from "./text";

export type TodoId = "conflict" | "secret" | "review" | "fill" | "edits";

export interface Todo {
  id: TodoId;
  count: number;
  label: string;
  detail: string;
  verb: string;
}

export function editedCount(data: WorkbenchData): number {
  return (data.localEdits?.installs ?? []).filter((install) => install.state === "localModified").length + (data.localEdits?.revisions.length ?? 0);
}

export function todosOf(data: WorkbenchData): Todo[] {
  const review = data.sync?.pendingReview ?? [];
  const unfilled = (data.mcpServers ?? []).filter((server) => !server.writable);
  const edited = (data.localEdits?.installs ?? []).filter((install) => install.state === "localModified");
  const revisions = data.localEdits?.revisions ?? [];
  const todos: Todo[] = [
    {
      id: "conflict",
      count: data.conflicts.length,
      label: "处同步冲突",
      detail: names([...new Set(data.conflicts.map((conflict) => conflictSubject(conflict) ?? conflict.kind))]),
      verb: "选择保留",
    },
    { id: "secret", count: review.length, label: "处疑似敏感内容", detail: `已先拦下：${names(review.map((item) => item.skill))}`, verb: "决定" },
    { id: "review", count: data.reviews.length, label: "条 AI 分类建议", detail: names(data.reviews.map((item) => item.skill)), verb: "审核" },
    {
      id: "fill",
      count: unfilled.length,
      label: "个 MCP 待补填",
      detail: names(unfilled.map((server) => `${server.name} 缺${server.missingSecrets.length ? "密钥" : "本机路径"}`)),
      verb: "补填",
    },
    {
      id: "edits",
      count: edited.length + revisions.length,
      label: "处本机修改",
      detail: names([
        ...edited.map((install) => `${install.targetName} 里的 ${install.skill}`),
        ...revisions.map((entry) => `资源库里的 ${entry.skill}`),
      ]),
      verb: "处理",
    },
  ];
  return todos.filter((todo) => todo.count > 0);
}

export function headline(data: WorkbenchData, changes: WorkbenchChange[], loading: boolean): string {
  const pending = pendingRequests(data).length;
  const ready = changes.filter((change) => change.selectable && change.action !== "remove").length;
  const removes = changes.filter((change) => change.selectable && change.action === "remove").length;
  const rest = todosOf(data).reduce((sum, todo) => sum + todo.count, 0);
  if (pending) return `${pending} 项变更等你批准`;
  if (data.conflicts.length) return `${data.conflicts.length} 处同步冲突要你选`;
  if (ready) return `${ready} 项变更可以执行`;
  if (rest) return `还有 ${rest} 件事`;
  if (removes) return `还有 ${removes} 项移除由你决定`;
  if (data.library?.skills.length === 0) return "从导入第一个 Skill 开始";
  return loading ? "正在读取…" : "都处理完了";
}

export interface SyncSummary {
  tone: "ok" | "red" | "amber" | "mute";
  label: string;
  detail: string;
}

export function syncSummary(data: WorkbenchData, loading: boolean): SyncSummary {
  const { sync, conflicts } = data;
  if (!sync) return { tone: "mute", label: loading ? "正在读取…" : "状态未知", detail: loading ? "" : "没有读到同步状态" };
  if (!sync.configured) return { tone: "mute", label: "未配置同步", detail: "资源库只存在本机" };
  const last = sync.lastRunAt ? since(sync.lastRunAt) : "还没有同步过";
  if (sync.lastError) return { tone: "red", label: "同步失败", detail: sync.lastError };
  if (conflicts.length) return { tone: "amber", label: sync.lastRunAt ? "已同步" : "尚未同步", detail: `${conflicts.length} 处冲突待选` };
  if (sync.pendingUploadCount) return { tone: "amber", label: "等待上传", detail: `${sync.pendingUploadCount} 项，${last}` };
  return { tone: sync.lastRunAt ? "ok" : "mute", label: sync.lastRunAt ? "已同步" : "尚未同步", detail: last };
}

export const pendingRequests = (data: WorkbenchData) => data.requests.filter((request) => request.status === "pending");

/** 导航上的数字：待批准的申请加全部待办。 */
export const waitingCount = (data: WorkbenchData) => pendingRequests(data).length + todosOf(data).reduce((sum, todo) => sum + todo.count, 0);
