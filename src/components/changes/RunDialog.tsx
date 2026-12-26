import { useState } from "react";
import { KeyRound, ListChecks, TriangleAlert } from "lucide-react";
import { affectsMany, exposes, isSelected, unresolvedConflicts, type ExecutionOutcome, type WorkbenchChange } from "../../lib/changes";
import { toolIcon } from "../ui/toolIcon";
import { names } from "../../lib/text";
import { Button, Icon, Tag } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { useShell } from "../../shell";
import { ChangeRow, affectedName } from "./ChangeRow";
import { useVersionOf } from "./versions";

export function useRun() {
  const { wb, toast, state, openDrawer } = useShell();
  return async (changes: WorkbenchChange[]): Promise<ExecutionOutcome> => {
    const outcome = await wb.execute(new Set(changes.map((change) => change.key)));
    await state.refresh();
    if (outcome.succeeded > 0) toast([`已执行 ${outcome.succeeded} 项变更`, ...outcome.backups.map((path) => `原内容备份在 ${path}`)].join("\n"));
    if (outcome.failures.length > 0) {
      toast(outcome.failures.join("\n"), { bad: true, action: { label: "查看", run: () => openDrawer("change") } });
    } else if (outcome.succeeded === 0) {
      toast("没有写入：这些项已经不需要执行了");
    }
    return outcome;
  };
}

/** 当前勾选的变更，以及为什么还不能执行。 */
export function useSelectedChanges() {
  const { wb } = useShell();
  const selected = wb.changes.filter((change) => isSelected(change, wb.selection));
  const conflicts = wb.batches
    .filter((batch) => selected.some((change) => change.batch === batch.key))
    .flatMap((batch) => unresolvedConflicts(batch, wb.selection));
  return { selected, conflicts, skipped: wb.changes.filter((change) => change.selectable && change.action === "remove" && !isSelected(change, wb.selection)).length };
}

/** 执行所选：含移除、或改到共享目录时先再确认一次，其余直接执行（内容已在清单里列明）。 */
export function RunButton({ kind = "main", small }: { kind?: "main" | "tint"; small?: boolean }) {
  const { wb } = useShell();
  const run = useRun();
  const { selected, conflicts } = useSelectedChanges();
  const [confirming, setConfirming] = useState(false);
  const removing = selected.some((change) => change.action === "remove");
  const sharing = selected.some(affectsMany);
  const plaintext = selected.some(exposes);
  const waiting = wb.planning || wb.loading;
  return (
    <>
      <Button
        disabled={wb.running || waiting || selected.length === 0 || conflicts.length > 0}
        kind={kind}
        onClick={() => (removing || sharing || plaintext ? setConfirming(true) : void run(selected))}
        small={small}
        title={conflicts.length ? "同一个目录有多个来源，先选定一个" : undefined}
      >
        {wb.running ? "正在执行…" : waiting ? "正在比对…" : selected.length ? `执行所选 ${selected.length} 项` : "执行所选"}
      </Button>
      {confirming && removing && <RemoveDialog changes={selected} onClose={() => setConfirming(false)} />}
      {confirming && !removing && (sharing || plaintext) && <RunDialog changes={selected} onClose={() => setConfirming(false)} title={`执行 ${selected.length} 项变更`} />}
    </>
  );
}

/** 改共享目录前，逐个列出会受影响的工具；每个目录只写入一次。 */
function SharedImpact({ changes }: { changes: WorkbenchChange[] }) {
  const shared = changes.filter(affectsMany);
  if (!shared.length) return null;
  const tools = new Map(shared.flatMap((change) => change.affected.map((tool) => [tool.agentId, tool] as const)));
  return (
    <div className="sm-note sm-note-amber" data-affected="">
      <Icon icon={TriangleAlert} size={15} />
      <div className="sm-grow sm-brk">
        {names([...new Set(shared.map((change) => change.name))])} 改的是多个工具共用的目录 <span className="sm-mono">~/.agents/skills</span>，只写入一次，这 {tools.size} 个工具会同时变化：
        <ul className="sm-chips sm-gap">
          {[...tools.values()].map((tool) => <li key={tool.agentId}><Tag>{affectedName(tool)}</Tag></li>)}
        </ul>
      </div>
    </div>
  );
}

/** 按钮上写明有几项会明文写入密钥；没有时什么都不加。 */
function plainCount(changes: WorkbenchChange[]) {
  const count = changes.filter(exposes).length;
  return count ? `，含 ${count} 项明文写入` : "";
}

/** 会把密钥明文写进配置文件的几项：逐个列出，值永远不出现。 */
function PlaintextImpact({ changes }: { changes: WorkbenchChange[] }) {
  const plaintext = changes.filter(exposes);
  if (!plaintext.length) return null;
  return (
    <div className="sm-note sm-note-amber" data-plaintext="">
      <Icon icon={KeyRound} size={15} />
      <div className="sm-grow sm-brk">
        这 {plaintext.length} 项会把密钥明文写进配置文件：
        <ul className="sm-chips sm-gap">
          {plaintext.map((change) => <li key={change.key}><Tag>{change.name} → {change.targetName}</Tag></li>)}
        </ul>
      </div>
    </div>
  );
}

function RemoveDialog({ changes, onClose }: { changes: WorkbenchChange[]; onClose: () => void }) {
  const run = useRun();
  const versionOf = useVersionOf();
  const { wb } = useShell();
  // 重新比对期间内容可能变，等它结束再让点。
  const busy = wb.running || wb.planning || wb.loading;
  const removes = changes.filter((change) => change.action === "remove");
  const rest = changes.filter((change) => change.action !== "remove");
  const start = (list: WorkbenchChange[]) => void run(list).then(onClose);
  /** 选了「只执行其余」就是这次不移除：取消勾选，免得下次又带上。 */
  const skipRemoves = () => {
    const skipped = new Set(removes.map((change) => change.key));
    wb.setSelection((current) => ({ ...current, touched: Object.fromEntries(Object.entries(current.touched).filter(([key]) => !skipped.has(key))) }));
    start(rest);
  };
  return (
    <Dialog
      footer={
        <>
          <Button data-autofocus="" disabled={wb.running} onClick={onClose}>取消</Button>
          {rest.length > 0 && <Button disabled={busy} onClick={skipRemoves}>{`只执行其余 ${rest.length} 项${plainCount(rest)}`}</Button>}
          <Button disabled={busy} kind="red" onClick={() => start(changes)}>{wb.running ? "正在执行…" : `移除并执行 ${changes.length} 项${plainCount(changes)}`}</Button>
        </>
      }
      icon={TriangleAlert}
      onClose={wb.running ? () => undefined : onClose}
      sub={rest.length ? `另外 ${rest.length} 项会一起执行。` : "只移除工具里的安装，资源库里的内容不变。"}
      title={`要移除 ${removes.length} 项`}
      tone="red"
    >
      <SharedImpact changes={changes} />
      <PlaintextImpact changes={changes} />
      <ul className="sm-targets">
        {removes.map((change) => {
          const version = change.fromVersion ?? versionOf(change.fromRevision);
          return (
            <li key={change.key}>
              <Icon icon={toolIcon(change.target)} size={17} />
              <span className="sm-grow">
                <strong>{change.name}</strong>
                <span className="sm-t3 sm-block sm-brk">从{affectsMany(change) ? "共享目录" : ` ${change.targetName} `}移除{change.source === "mcp" ? " MCP 条目" : version ? ` v${version}` : ""}{change.path ? ` · ${change.path}` : ""}</span>
              </span>
            </li>
          );
        })}
      </ul>
    </Dialog>
  );
}

/** 只执行指定的几项：先列出差异，确认后写入。 */
export function RunDialog({ title, changes, onClose }: { title: string; changes: WorkbenchChange[]; onClose: () => void }) {
  const { wb } = useShell();
  const run = useRun();
  const ready = changes.filter((change) => change.selectable && !change.conflictPath);
  return (
    <Dialog
      footer={
        <>
          <Button disabled={wb.running} onClick={onClose}>取消</Button>
          <Button data-autofocus="" disabled={wb.running || wb.planning || ready.length === 0} kind="main" onClick={() => void run(ready).then(onClose)}>
            {wb.running ? "正在执行…" : `确认执行 ${ready.length} 项${plainCount(ready)}`}
          </Button>
        </>
      }
      icon={ListChecks}
      onClose={wb.running ? () => undefined : onClose}
      sub="确认前不会写入；内容在预览之后变过就不执行。"
      title={title}
      wide
    >
      <SharedImpact changes={ready} />
      <PlaintextImpact changes={ready} />
      <div className="sm-req">{changes.map((change) => <ChangeRow change={change} key={change.key} readOnly showTarget />)}</div>
    </Dialog>
  );
}
