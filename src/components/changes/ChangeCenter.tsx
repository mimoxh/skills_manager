import { CircleCheck, TriangleAlert, X } from "lucide-react";
import { clashesOf, groupByTarget } from "./groups";
import { isParked } from "../../lib/changes";
import { installsStatus } from "../../lib/places";
import { REQUEST_STATUS, requestLead } from "../../lib/text";
import { pendingRequests } from "../../lib/todos";
import { methodText } from "../../lib/utils";
import { useShell, type DrawerTab } from "../../shell";
import { Button, Empty, Icon, IconButton, Note, Tabs, Tag } from "../ui/kit";
import { Layer } from "../ui/Layer";
import { toolIcon } from "../ui/toolIcon";
import { ChangeRow } from "./ChangeRow";
import { ConflictCard } from "./ConflictCard";
import { RegisterPanel } from "./RegisterPanel";
import { RequestCard, requestSource } from "./requests";
import { RunButton, useSelectedChanges } from "./RunDialog";

/** 从右侧滑出：待批准、待执行的变更、同步冲突和最近处理记录都在这里。 */
export function ChangeCenter({ tab, onTab, onClose }: { tab: DrawerTab; onTab: (tab: DrawerTab) => void; onClose: () => void }) {
  const { wb } = useShell();
  const { skipped } = useSelectedChanges();
  const pending = pendingRequests(wb.data);
  const count = wb.changes.filter((change) => !isParked(change)).length;
  return (
    <Layer onClose={onClose} soft>
      <section aria-label="变更中心" aria-modal="true" className="sm-drawer" role="dialog">
        <header className="sm-row"><h2 className="sm-grow">变更中心</h2><IconButton icon={X} label="关闭" onClick={onClose} /></header>
        <Tabs
          label="变更中心"
          onChange={onTab}
          tabs={[
            { value: "approve", label: "待批准", count: pending.length, amber: true },
            { value: "change", label: "变更", count },
            { value: "conflict", label: "冲突", count: wb.data.conflicts.length },
            { value: "log", label: "记录" },
          ]}
          value={tab}
        />
        <div className="sm-drawer-body">
          {tab === "approve" && (pending.length
            ? pending.map((request) => <RequestCard key={request.id} request={request} />)
            : <Empty icon={CircleCheck} title="没有等你批准的变更">命令行或 AI 工具要改启动命令、权限和脚本时，会先停在这里。</Empty>)}
          {tab === "change" && <Changes />}
          {tab === "conflict" && (wb.data.conflicts.length
            ? <>{wb.data.conflicts.map((conflict) => <ConflictCard conflict={conflict} key={conflict.id} />)}<p className="sm-t3">冲突项已暂停同步，其他内容照常。选好后写进资源库，下次同步会带到其他设备。</p></>
            : <Empty icon={CircleCheck} title="没有同步冲突">两台设备改了同一处时，会在这里让你选。</Empty>)}
          {tab === "log" && <Log />}
        </div>
        {tab === "change" && count > 0 && (
          <footer>
            <span className="sm-grow sm-t3">{skipped ? `${skipped} 项移除默认不勾选` : "执行前会再核对一遍内容有没有变"}</span>
            <RunButton />
          </footer>
        )}
      </section>
    </Layer>
  );
}

function Changes() {
  const { wb, state } = useShell();
  const { conflicts } = useSelectedChanges();
  const groups = groupByTarget(wb.changes.filter((change) => !change.conflictPath && change.action !== "register"));
  const loose = wb.data.installs?.localCopies.length ?? 0;
  const broken = state.presets.filter((preset) => preset.status === "unreadable");
  return (
    <>
      {conflicts.length > 0 && <Note icon={TriangleAlert} tone="amber">同一个目录有多个来源，先选定一个才能执行：{conflicts.join("、")}</Note>}
      {wb.planErrors.map((plan) => <PlanError key={plan.key} plan={plan} />)}
      {broken.map((preset) => <Note icon={TriangleAlert} key={preset.type} tone="red">{preset.name} 读取失败，暂不计算它的变更：{preset.message ?? "目录不可读"}</Note>)}
      {clashesOf(wb.changes).map((clash) => (
        <section aria-label={`${clash.path} 用哪个来源`} className="sm-req sm-req-tight" key={clash.key} role="radiogroup">
          <div>
            <h3>同一个目录有多个来源，选一个</h3>
            <p className="sm-t3 sm-mono sm-brk">{clash.path}</p>
          </div>
          <div>{clash.changes.map((change) => <ChangeRow change={change} key={change.key} showTarget />)}</div>
        </section>
      ))}
      <RegisterPanel />
      {groups.map((group) => {
        const methods = [...new Set(group.changes.map((change) => change.method).filter((method): method is string => Boolean(method)))];
        return (
          <section className="sm-req sm-req-tight" data-target={group.target} key={group.target}>
            <div className="sm-row">
              <Icon icon={toolIcon(group.target)} size={17} />
              <h3 className="sm-grow">{group.name}</h3>
              {methods.length === 1 && <span className="sm-t3">按{methodText(methods[0])}安装</span>}
            </div>
            <div>{group.changes.map((change) => <ChangeRow change={change} key={change.key} />)}</div>
          </section>
        );
      })}
      {!wb.changes.length && !wb.planErrors.length && (
        <Empty icon={CircleCheck} title={wb.planning ? "正在比对资源库与本机安装…" : "没有要执行的变更"}>{!wb.planning && (installsStatus(wb).state === "failed"
          ? "安装记录读取失败，没法和资源库比对。"
          : loose ? `另有 ${loose} 个本地副本没有登记，不由资源库管理；在 Skills 页可以看到原因。` : "每个工具装的内容都和资源库一致。")}</Empty>
      )}
    </>
  );
}

function PlanError({ plan }: { plan: { key: string; name: string; error: string } }) {
  const { wb } = useShell();
  const intent = plan.key.includes(":");
  return (
    <Note icon={TriangleAlert} tone="red">
      {intent ? `${plan.name} 的变更没能预览` : `${plan.name}没能比对`}：{plan.error}
      {intent && (
        <div>
          <Button
            kind="bare"
            onClick={() => wb.want((intents) => {
              const [kind, name] = [plan.key.slice(0, plan.key.indexOf(":")), plan.key.slice(plan.key.indexOf(":") + 1)];
              if (kind === "skill") return { ...intents, skills: Object.fromEntries(Object.entries(intents.skills).filter(([key]) => key !== name)) };
              if (kind === "version") return { ...intents, versions: Object.fromEntries(Object.entries(intents.versions).filter(([key]) => key !== name)) };
              return kind === "mcp" ? { ...intents, mcp: {} } : { ...intents, maintenance: {} };
            })}
            small
          >
            撤回这些改动
          </Button>
        </div>
      )}
    </Note>
  );
}

function Log() {
  const { wb } = useShell();
  const decided = wb.data.requests.filter((request) => request.status !== "pending").slice(0, 10);
  if (!decided.length) return <Empty icon={CircleCheck} title="还没有处理过的申请">批准或拒绝过的申请会记在这里。</Empty>;
  return (
    <>
      <ul className="sm-list">
        {decided.map((request) => {
          const status = REQUEST_STATUS[request.status] ?? { tone: "mute" as const, label: request.status };
          return (
            <li key={request.id}>
              <span className="sm-grow">
                <strong className="sm-brk">{requestLead(request)}</strong>
                <span className="sm-t3 sm-block">{requestSource(request)}</span>
                {request.error && <span className="sm-t-red sm-block sm-brk">{request.error}</span>}
              </span>
              <Tag tone={status.tone}>{status.label}</Tag>
            </li>
          );
        })}
      </ul>
      <p className="sm-t3">只显示最近 10 条处理过的申请。</p>
    </>
  );
}
