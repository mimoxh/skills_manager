import { useEffect, useMemo, useState } from "react";
import {
  ArrowRight, ArrowUp, ChevronLeft, ChevronRight, CircleCheck, ClipboardCheck, GitPullRequestArrow, KeyRound, LoaderCircle, Minus, PackageOpen, PencilLine,
  Plus, RefreshCw, ShieldAlert, WandSparkles, type LucideIcon,
} from "lucide-react";
import { isReadonlyTool } from "../../lib/agentType";
import { isParked, isSelected, touches } from "../../lib/changes";
import { installsStatus, outsideText, skillsIn } from "../../lib/places";
import { ACTIONS, readable, requestLead, targetOf } from "../../lib/text";
import { requestDelta } from "../../lib/requests";
import { headline, pendingRequests, todosOf, type TodoId } from "../../lib/todos";
import { useShell } from "../../shell";
import type { ChangeRequest } from "../../types";
import { clashesOf, groupByTarget } from "../changes/groups";
import { ApproveDialog, requestSource, useReject } from "../changes/requests";
import { RunButton, useSelectedChanges } from "../changes/RunDialog";
import { Button, Empty, Icon, IconButton, Note, Pick, Tag, Tile } from "../ui/kit";
import { toolIcon } from "../ui/toolIcon";
import { FlowMap } from "./FlowMap";

const TODO_ICONS: Record<TodoId, LucideIcon> = {
  conflict: GitPullRequestArrow,
  secret: ShieldAlert,
  review: WandSparkles,
  fill: KeyRound,
  edits: PencilLine,
};

const ACTION_ICONS: Record<string, LucideIcon> = { install: Plus, update: ArrowUp, remove: Minus, register: ClipboardCheck };

export function WorkbenchView() {
  const { wb, state, go, openTask, openDrawer, refreshAll } = useShell();
  const { data, loading } = wb;
  const changes = useMemo(() => wb.changes.filter((change) => !isParked(change)), [wb.changes]);
  const status = installsStatus(wb).state;
  const outside = outsideText(data.installs);
  const pending = pendingRequests(data);
  const todos = todosOf(data);
  const { skipped } = useSelectedChanges();
  const listed = changes.filter((change) => !change.conflictPath && change.selectable);
  const clashes = clashesOf(changes);
  const blocked = changes.filter((change) => !change.selectable).length;
  const libraryEmpty = data.library?.skills.length === 0;
  const errors = [...wb.readErrors, ...wb.planErrors.map((plan) => `${plan.name}没能比对：${plan.error}`)];

  const act: Record<TodoId, () => void> = {
    conflict: () => openDrawer("conflict"),
    secret: () => go("settings", "sync"),
    review: () => openTask("review"),
    fill: () => go("mcp", (data.mcpServers ?? []).find((server) => !server.writable)?.name),
    edits: () => openTask("edits"),
  };

  const flow = useMemo(() => {
    const unreadable = new Map(state.presets.filter((preset) => preset.status === "unreadable").flatMap((preset) => preset.agentIds.map((id) => [id, preset] as const)));
    const rows = state.agents.filter((agent) => agent.type !== "universal" && !isReadonlyTool(agent.type)).map((agent) => {
      const harness = data.installs?.harnesses.find((entry) => entry.agentId === agent.id);
      const here = skillsIn(data.installs, harness);
      return {
        id: agent.id,
        name: agent.name,
        count: harness?.counts.total ?? 0,
        unmanaged: here.filter((item) => item.state === "unmanaged").length,
        loose: here.filter((item) => item.state !== "managed" && item.state !== "unmanaged").length,
        waiting: changes.filter((change) => touches(change, targetOf(agent)) && change.source !== "mcp" && change.selectable && change.action !== "remove" && change.action !== "register").length,
        broken: unreadable.has(agent.id) || status === "failed" || Boolean(harness?.readError),
        loading: status === "loading",
      };
    });
    for (const preset of state.presets) {
      if (preset.status === "unreadable" && !preset.agentIds.length) rows.push({ id: preset.type, name: preset.name, count: 0, unmanaged: 0, loose: 0, waiting: 0, broken: true, loading: false });
    }
    return rows;
  }, [changes, data.installs, state.agents, state.presets, status]);

  return (
    <div className="sm-page sm-bench">
      <div>
        <div className="sm-row sm-bench-head">
          <h1 className="sm-title sm-grow">{headline(data, changes, loading || wb.planning)}</h1>
          <IconButton disabled={loading || wb.running} icon={RefreshCw} label="重新读取" onClick={() => void refreshAll()} spin={loading} />
        </div>
        {errors.map((error) => <div className="sm-gap" key={error}><Note tone="red">{readable(error)}</Note></div>)}
        {pending.length > 0 && <Ask requests={pending} />}
        {todos.length > 0 && (
          <ul aria-label="待处理事项" className="sm-list">
            {todos.map((todo) => (
              <li data-todo={todo.id} key={todo.id}>
                <Tile icon={TODO_ICONS[todo.id]} />
                <span className="sm-grow sm-todo">
                  <strong className="sm-cut">{todo.count} {todo.label}</strong>
                  <span className="sm-t3 sm-cut" title={todo.detail}>{todo.detail}</span>
                </span>
                <Button onClick={act[todo.id]} small>{todo.verb}</Button>
              </li>
            ))}
          </ul>
        )}
        {changes.length > 0 && (
          <section aria-label="可执行的变更">
            <div className="sm-sect">
              <h2>可执行的变更</h2>
              {skipped > 0 && <span className="sm-t3 sm-cut">{skipped} 项移除默认不勾选</span>}
              <span className="sm-grow" />
              <Button kind="bare" onClick={() => openDrawer("change")} small>查看差异</Button>
              <RunButton kind={pending.length ? "tint" : "main"} small />
            </div>
            {(clashes.length > 0 || blocked > 0) && (
              <div className="sm-gap">
                <Note tone={clashes.length ? "amber" : undefined}>
                  <span className="sm-row">
                    <span className="sm-grow">
                      {[clashes.length && `${clashes.length} 个目录有多个来源，要先选一个`, blocked && `${blocked} 项暂停，原因在变更中心`].filter(Boolean).join("；")}
                    </span>
                    <Button onClick={() => openDrawer("change")} small>{clashes.length ? "去选择" : "查看"}</Button>
                  </span>
                </Note>
              </div>
            )}
            {listed.length > 0 && (
              <ul className="sm-list">
                {groupByTarget(listed).map((group) => (
                  <li data-target={group.target} key={group.target}>
                    <Icon icon={toolIcon(group.target)} />
                    <span className="sm-rowname sm-cut" title={group.name}>{group.name}</span>
                    <span className="sm-chips sm-grow">
                      {group.changes.map((change) => (
                        <Pick
                          checked={isSelected(change, wb.selection)}
                          data-change={change.key}
                          disabled={wb.running}
                          icon={wb.running && isSelected(change, wb.selection) ? LoaderCircle : ACTION_ICONS[change.action]}
                          key={change.key}
                          label={`${ACTIONS[change.action] ?? change.action} ${change.name}`}
                          note={change.source === "mcp" ? "MCP" : undefined}
                          onToggle={() => wb.setSelection((current) => ({
                            ...current, touched: { ...current.touched, [change.key]: !isSelected(change, current) },
                          }))}
                          red={change.action === "remove"}
                          spin={wb.running && isSelected(change, wb.selection)}
                          title={readable(change.cause)}
                        />
                      ))}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )}
        {libraryEmpty && (
          <div className="sm-list">
            <Empty icon={PackageOpen} title="资源库还是空的">
              从文件夹、ZIP 或 Git 导入，或接管工具里已有的 Skill。
              <div className="sm-empty-act"><Button icon={Plus} kind="main" onClick={() => openTask("import")}>导入第一个 Skill</Button><Button onClick={() => openTask("adopt")}>接管已有的</Button></div>
            </Empty>
          </div>
        )}
        {!libraryEmpty && !changes.length && !errors.length && !wb.planning && !loading && (
          todos.length || pending.length
            ? <p className="sm-t2 sm-row sm-calm"><Icon className="sm-t-ok" icon={CircleCheck} />{outside || "每个工具装的内容都和资源库一致。"}</p>
            : <div className="sm-list"><Empty icon={CircleCheck} title="没有等你处理的事">{outside || "每个工具都和资源库一致。"}有新的变更会出现在这里。</Empty></div>
        )}
        {wb.planning && !changes.length && !libraryEmpty && (
          <p className="sm-t2 sm-row sm-calm"><Icon className="sm-spin" icon={LoaderCircle} />正在比对资源库与本机安装…</p>
        )}
      </div>
      <aside>
        <section className="sm-box">
          <h2>资源库装到了哪里</h2>
          {flow.length
            ? <FlowMap onOpen={(id) => go("agents", id)} rows={flow} total={data.library?.skills.length ?? 0} />
            : <p className="sm-t3 sm-calm">没有检测到工具。装好后重新读取，或到 Harness 页手动添加。</p>}
          {flow.length > 0 && (
            <p className="sm-t3 sm-flow-note">
              线越粗，装的 Skill 越多{flow.some((row) => row.waiting) && <>；<span className="sm-t-amber">琥珀色</span>是待更新或待安装</>}。
            </p>
          )}
        </section>
      </aside>
    </div>
  );
}

/** 待批准的申请放在第一屏；批准要进确认框再点一次。 */
function Ask({ requests }: { requests: ChangeRequest[] }) {
  const { openDrawer } = useShell();
  const { busy, reject } = useReject();
  // 新申请会插到最前面：正在看的这条要钉住，不能在点下去之前换成别的。
  const [id, setId] = useState(requests[0].id);
  const [approving, setApproving] = useState<ChangeRequest | null>(null);
  const at = Math.max(0, requests.findIndex((request) => request.id === id));
  const request = requests[at];
  useEffect(() => setId(request.id), [request.id]);
  const delta = requestDelta(request);
  const move = (step: number) => setId(requests[(at + step + requests.length) % requests.length].id);
  const LIMIT = 6;
  return (
    <article aria-label="待你批准的变更" className="sm-ask">
      <div className="sm-row">
        <Tag icon={ShieldAlert} tone="amber">需要批准</Tag>
        <span className="sm-t3 sm-cut">{requestSource(request)}</span>
        <span className="sm-grow" />
        {requests.length > 1 && (
          <>
            <IconButton icon={ChevronLeft} label="上一项" onClick={() => move(-1)} />
            <span className="sm-t3 sm-num">{at + 1} / {requests.length}</span>
            <IconButton icon={ChevronRight} label="下一项" onClick={() => move(1)} />
          </>
        )}
      </div>
      <h2 className="sm-brk">{requestLead(request)}</h2>
      <p className="sm-t3 sm-brk">{request.reasons.map(readable).join("；")}</p>
      {delta.removed.length + delta.added.length > 0 && (
        <div className="sm-delta">
          {delta.removed.slice(0, LIMIT).map((text, index) => <mark className="sm-is-red" key={`-${index}`}>{text}</mark>)}
          {delta.removed.length > 0 && delta.added.length > 0 && <Icon icon={ArrowRight} size={14} />}
          {delta.added.slice(0, LIMIT).map((text, index) => <mark className="sm-is-gold" key={`+${index}`}>{text}</mark>)}
          {Math.max(delta.removed.length, delta.added.length) > LIMIT && <span className="sm-t3">还有更多，见完整内容</span>}
        </div>
      )}
      <div className="sm-row sm-ask-foot">
        <Button disabled={busy} kind="main" onClick={() => setApproving(request)}>批准…</Button>
        <Button disabled={busy} onClick={() => void reject(request)}>拒绝</Button>
        <span className="sm-grow" />
        <Button kind="bare" onClick={() => openDrawer("approve")}>查看完整内容</Button>
      </div>
      {approving && <ApproveDialog onClose={() => setApproving(null)} request={approving} />}
    </article>
  );
}
