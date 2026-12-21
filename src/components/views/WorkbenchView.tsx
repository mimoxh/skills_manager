import { useMemo, useState, type ReactNode } from "react";
import { api } from "../../api";
import { formatTime } from "../../lib/utils";
import { changesOf, useWorkbench, type WorkbenchChange } from "../../hooks/useWorkbench";
import type { AgentProfile, HarnessPreset, LibrarySyncStatusView } from "../../types";
import type { Navigate } from "../../App";
import { ChangeRequestsPanel, LaunchChange } from "./ChangeRequestsPanel";
import { LibrarySyncConflictsPanel } from "./LibrarySyncConflictsPanel";

const ACTION_LABELS: Record<string, string> = { install: "安装", update: "更新", remove: "移除", keep: "暂停" };

function syncSummary(sync: LibrarySyncStatusView | null, conflictCount: number, loading: boolean): { tone: string; label: string; detail: string } {
  if (!sync) return loading ? { tone: "muted", label: "正在读取…", detail: "" } : { tone: "muted", label: "状态未知", detail: "没有读到同步状态" };
  if (!sync.configured) return { tone: "muted", label: "未配置", detail: "资源库只保存在本机" };
  const last = sync.lastRunAt ? `上次同步 ${formatTime(sync.lastRunAt)}` : "还没有同步过";
  if (sync.lastError) return { tone: "danger", label: "同步失败", detail: `${sync.lastError}。${last}` };
  if (conflictCount > 0) return { tone: "warning", label: `${conflictCount} 项冲突待处理`, detail: `冲突项已暂停，其他内容照常同步。${last}` };
  if (sync.pendingUploadCount > 0) return { tone: "warning", label: `${sync.pendingUploadCount} 项等待上传`, detail: last };
  return { tone: sync.lastRunAt ? "success" : "muted", label: sync.lastRunAt ? "已同步" : "尚未同步", detail: last };
}

function DiffText({ change }: { change: WorkbenchChange }) {
  const { diff } = change;
  if (!diff) return null;
  const groups = ([["新增", diff.added], ["修改", diff.modified], ["删除", diff.removed]] as const).filter(([, files]) => files.length > 0);
  if (groups.length === 0) return null;
  return (
    <details className="wb-diff">
      <summary>{groups.map(([label, files]) => `${label} ${files.length}`).join(" · ")} 个文件</summary>
      <ul>
        {groups.flatMap(([label, files]) => files.map((file) => <li key={`${label}-${file}`}>{label} <code>{file}</code></li>))}
      </ul>
    </details>
  );
}

/** 原因里的完整修订号太长，界面只显示前 12 位。 */
function readable(text: string) {
  return text.replace(/sha256:([0-9a-f]{12})[0-9a-f]{52}/g, "$1…");
}

function Todo({ label, count, action, onClick }: { label: string; count: number; action: string; onClick: () => void }) {
  return (
    <button className="wb-todo" onClick={onClick} type="button">
      <span className="wb-todo-count">{count}</span>
      <span className="wb-todo-label">{label}</span>
      <span className="wb-todo-action">{action}</span>
    </button>
  );
}

function Section({ title, extra, label, children }: { title: string; extra?: ReactNode; label?: string; children: ReactNode }) {
  return (
    <section aria-label={label ?? title} className="wb-section">
      <header className="wb-section-head">
        <h2>{title}</h2>
        {extra}
      </header>
      {children}
    </section>
  );
}

export function WorkbenchView({
  agents,
  presets,
  onNavigate,
  onChanged,
}: {
  agents: AgentProfile[];
  presets: HarnessPreset[];
  onNavigate: Navigate;
  onChanged: () => Promise<void> | void;
}) {
  const { data, loading, reload, execute } = useWorkbench();
  const [touched, setTouched] = useState<Record<string, boolean>>({});
  const [choices, setChoices] = useState<Record<string, string>>({});
  const [running, setRunning] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [failures, setFailures] = useState<string[]>([]);

  const changes = useMemo(() => changesOf(data), [data]);
  const isSelected = (change: WorkbenchChange) => {
    if (!change.selectable) return false;
    if (change.conflictPath) return choices[change.conflictPath] === change.key;
    return touched[change.key] ?? change.defaultSelected;
  };
  const selected = changes.filter(isSelected);
  const unresolved =
    selected.some((change) => change.source === "link") &&
    (data.link?.conflicts ?? []).some((conflict) => !choices[conflict.path]);
  const groups = useMemo(() => {
    const map = new Map<string, { name: string; items: WorkbenchChange[] }>();
    for (const change of changes) {
      const group = map.get(change.target) ?? { name: change.targetName, items: [] };
      group.items.push(change);
      map.set(change.target, group);
    }
    return [...map.entries()].sort(([, a], [, b]) => a.name.localeCompare(b.name));
  }, [changes]);
  const actionable = changes.filter((change) => change.selectable).length;

  const pending = data.requests.filter((request) => request.status === "pending").length;
  const edited =
    (data.localEdits?.installs ?? []).filter((install) => install.state === "localModified").length +
    (data.localEdits?.revisions.length ?? 0);
  const unfilled = data.mcpServers.filter((server) => !server.writable).length;
  const review = data.sync?.pendingReview.length ?? 0;
  const jump = (id: string) => () => document.getElementById(id)?.scrollIntoView({ block: "start", behavior: "smooth" });
  const todos = [
    { label: "待你批准的变更", count: pending, action: "查看并决定", onClick: jump("workbench-requests") },
    { label: "同步冲突", count: data.conflicts.length, action: "选择保留哪份", onClick: jump("workbench-conflicts") },
    { label: "疑似敏感、等你决定是否同步", count: review, action: "去同步设置", onClick: () => onNavigate("settings", "sync") },
    { label: "AI 分类待审", count: data.reviewCount, action: "去审核", onClick: () => onNavigate("skills", "ai") },
    { label: "MCP 密钥或路径待补填", count: unfilled, action: "去补填", onClick: () => onNavigate("mcp") },
    { label: "本机修改未处理", count: edited, action: "去处理", onClick: () => onNavigate("skills", "edits") },
  ].filter((todo) => todo.count > 0);
  const total = todos.reduce((sum, todo) => sum + todo.count, 0);

  const connected = agents.filter((agent) => agent.type !== "universal");
  const unreadable = presets.filter((preset) => preset.status === "unreadable");
  const sync = syncSummary(data.sync, data.conflicts.length, loading);

  async function run() {
    setRunning(true);
    setMessage(null);
    setFailures([]);
    const outcome = await execute(selected);
    setTouched({});
    setChoices({});
    setMessage(outcome.succeeded > 0 ? `已执行 ${outcome.succeeded} 项` : null);
    setFailures(outcome.failures);
    setRunning(false);
    await onChanged();
  }

  async function syncNow() {
    setSyncing(true);
    setFailures([]);
    try {
      await api.runLibrarySync();
    } catch (error) {
      setFailures([`同步失败：${String(error)}`]);
    } finally {
      setSyncing(false);
      await reload();
    }
  }

  const refresh = async () => {
    setMessage(null);
    await Promise.all([reload(), onChanged()]);
  };

  return (
    <div className="wb">
      <header className="wb-head">
        <div>
          <h1>本机工作台</h1>
          <p>只处理这台电脑。任何写入都先列在这里，由你勾选后执行。</p>
        </div>
        <button className="btn btn-secondary btn-sm" disabled={loading || running} onClick={() => void refresh()} type="button">刷新</button>
      </header>

      {data.errors.map((error) => <div className="wb-note danger" key={error} role="alert">{error}</div>)}

      <div className="wb-top">
        <Section
          title="同步状态"
          extra={data.sync?.configured
            ? <button className="btn btn-ghost btn-sm" disabled={syncing} onClick={() => void syncNow()} type="button">{syncing ? "同步中…" : "立即同步"}</button>
            : <button className="btn btn-ghost btn-sm" onClick={() => onNavigate("settings", "sync")} type="button">配置同步</button>}
        >
          <div className="wb-sync">
            <span className={`wb-dot ${sync.tone}`} />
            <strong>{sync.label}</strong>
            <span className="wb-muted">{sync.detail}</span>
          </div>
        </Section>
        <Section title="已接入工具" extra={<button className="btn btn-ghost btn-sm" onClick={() => onNavigate("agents")} type="button">管理</button>}>
          {connected.length === 0 && unreadable.length === 0 ? (
            <p className="wb-muted">没有检测到 Harness。装好工具后点刷新，或到 Harness 页手动添加。</p>
          ) : (
            <ul className="wb-tools">
              {connected.map((agent) => {
                const installed = (data.installs?.installs ?? []).filter((install) => install.agentId === agent.id).length;
                return <li key={agent.id} title={agent.skillsPath}>{agent.name}<span>{data.installs ? `${installed} 个 Skill` : loading ? "…" : "安装数未知"}</span></li>;
              })}
              {unreadable.map((preset) => <li className="danger" key={preset.type} title={preset.message ?? undefined}>{preset.name}<span>目录不可读</span></li>)}
            </ul>
          )}
        </Section>
      </div>

      <Section title={total > 0 ? `待处理事项（${total}）` : "待处理事项"} label="待处理事项">
        {todos.length > 0
          ? <div className="wb-todos">{todos.map((todo) => <Todo key={todo.label} {...todo} />)}</div>
          : <p className="wb-muted">{loading ? "正在读取…" : data.errors.length > 0 ? "有内容没读到，这里可能不全" : "没有待处理事项"}</p>}
      </Section>

      <div id="workbench-requests">
        <ChangeRequestsPanel requests={data.requests} onDecided={async (approved) => { await reload(); if (approved) await onChanged(); }} />
      </div>
      <div id="workbench-conflicts">
        {data.conflicts.length > 0 && <LibrarySyncConflictsPanel conflicts={data.conflicts} onResolved={() => void reload()} />}
      </div>

      <Section
        title="按 Harness 的变更"
        extra={actionable > 0 && (
          <button className="btn btn-primary btn-sm" disabled={running || loading || selected.length === 0 || unresolved} onClick={() => void run()} type="button">
            {running ? "执行中…" : `执行所选（${selected.length} 项）`}
          </button>
        )}
      >
        {message && <div className="wb-note success" role="status">{message}</div>}
        {failures.map((failure) => <div className="wb-note danger" key={failure} role="alert">{readable(failure)}</div>)}
        {unresolved && <div className="wb-note warning">同一个目录有多个来源，先选定一个才能执行。</div>}
        {actionable === 0 && (
          data.library?.skills.length === 0
            ? <div className="wb-empty"><p>资源库还是空的。</p><button className="btn btn-primary btn-sm" onClick={() => onNavigate("skills", "add")} type="button">添加第一个 Skill</button></div>
            : <p className="wb-muted">{loading && changes.length === 0 ? "正在比对资源库与本机安装…" : !data.link || !data.versions ? "没能比对出变更，见上方原因" : "没有需要执行的变更"}</p>
        )}
        {groups.map(([target, group]) => (
          <div className="wb-group" data-target={target} key={target}>
            <h3>{group.name}</h3>
            {group.items.map((change) => (
              <div className={`wb-change${change.selectable ? "" : " blocked"}`} data-item={change.key} key={change.key}>
                <label className="wb-change-main">
                  {change.selectable && (
                    <input
                      aria-label={`${ACTION_LABELS[change.action] ?? change.action} ${change.name}`}
                      checked={isSelected(change)}
                      data-change={change.key}
                      disabled={running}
                      name={change.conflictPath}
                      onChange={(event) => change.conflictPath
                        ? setChoices((current) => ({ ...current, [change.conflictPath!]: change.key }))
                        : setTouched((current) => ({ ...current, [change.key]: event.target.checked }))}
                      type={change.conflictPath ? "radio" : "checkbox"}
                    />
                  )}
                  <span className={`wb-action ${change.selectable ? change.action : "blocked"}`}>{change.selectable ? ACTION_LABELS[change.action] ?? change.action : "暂停"}</span>
                  <strong>{change.name}</strong>
                  {change.source === "mcp" && <span className="wb-tag">MCP</span>}
                  {change.version && change.action !== "remove" && <span className="wb-muted">{change.version}</span>}
                </label>
                <div className="wb-change-detail">
                  <div>{readable(change.cause)}</div>
                  {change.reason && <div className="wb-reason">{readable(change.reason)}</div>}
                  <DiffText change={change} />
                  {change.launch && <LaunchChange {...change.launch} />}
                </div>
              </div>
            ))}
          </div>
        ))}
      </Section>
    </div>
  );
}
