import { useState } from "react";
import { Braces, FolderLock, KeyRound, Lock, Trash2 } from "lucide-react";
import { api } from "../../api";
import { ACTIONS, mcpSlots, names, readable, type McpSlot } from "../../lib/text";
import { wantMcp } from "../../lib/changes";
import { cx } from "../../lib/utils";
import { useShell } from "../../shell";
import type { LibraryMcpServer } from "../../types";
import { Icon, Note, Pick, Tag, Tile } from "../ui/kit";
import { DangerDialog } from "../ui/Layer";
import { Menu } from "../ui/Menu";
import { useFlash } from "../ui/useFlash";
import { FillForm } from "./FillForm";
import { JsonDialog, RefillDialog } from "./McpDialogs";
import { ORIGINS, TRANSPORTS } from "./transport";

export interface McpTarget {
  target: string;
  name: string;
  problem?: string;
}

export function Slot({ slot }: { slot: McpSlot }) {
  return (
    <span className={cx("sm-cap", slot.missing && "sm-cap-miss")}>
      <Icon icon={slot.secret ? Lock : FolderLock} size={12} />
      {`<${slot.secret ? "secret" : "local"}:${slot.field}>`}
    </span>
  );
}

/** 启动命令或地址；密钥和本机路径用占位显示。 */
export function LaunchLine({ server }: { server: LibraryMcpServer }) {
  const slots = new Map(mcpSlots(server).map((slot) => [`<${slot.secret ? "secret" : "local"}:${slot.field}>`, slot]));
  const words = server.url ? [server.url] : [server.command ?? "", ...server.args];
  return (
    <div className="sm-line">
      {words.map((word, index) => {
        const slot = slots.get(word);
        return <span key={index}>{index > 0 && " "}{slot ? <Slot slot={slot} /> : word}</span>;
      })}
    </div>
  );
}

export function McpCard({ server, targets }: { server: LibraryMcpServer; targets: McpTarget[] }) {
  const { wb, attempt, refreshAll, toast } = useShell();
  const [dialog, setDialog] = useState<"json" | "refill" | "delete" | null>(null);
  const [busy, setBusy] = useState(false);
  const { ref, className } = useFlash(server.name);
  const slots = mcpSlots(server);
  const filled = slots.filter((slot) => !slot.missing);
  const missing = slots.filter((slot) => slot.missing);
  const written = new Set(wb.data.mcpInstalls.filter((install) => install.server === server.name).map((install) => install.target));
  const changes = wb.changes.filter((change) => change.source === "mcp" && change.name === server.name);
  const transport = TRANSPORTS[server.transport];

  async function remove() {
    setBusy(true);
    const done = await attempt(async () => {
      await api.removeLibraryMcpServer(server.name);
      await refreshAll();
    });
    setBusy(false);
    if (!done) return;
    setDialog(null);
    toast(`${server.name} 已移入回收站，30 天内可以恢复`);
  }

  return (
    <article className={cx("sm-c", className)} data-mcp={server.name} ref={ref}>
      <div className="sm-row sm-card-head">
        <Tile icon={transport.icon} large />
        <div className="sm-grow"><h2 className="sm-cut"><button className="sm-card-link sm-cut" onClick={() => setDialog("json")} title={server.name} type="button">{server.name}</button></h2><p className="sm-t3">{transport.label} · {ORIGINS[server.origin] ?? server.origin}</p></div>
        {missing.length > 0 && <Tag tone="main">{missing.some((slot) => slot.secret) ? "缺密钥" : "缺本机路径"}</Tag>}
        <Menu
          items={[
            { icon: Braces, label: "查看 JSON", onSelect: () => setDialog("json") },
            filled.length > 0 && { icon: KeyRound, label: "重填密钥或路径…", onSelect: () => setDialog("refill") },
            { icon: Trash2, label: "从资源库删除…", danger: true, onSelect: () => setDialog("delete") },
          ]}
          label={`${server.name} 的操作`}
        />
      </div>
      <LaunchLine server={server} />
      {changes.map((change) => change.warning && (
        <Note icon={KeyRound} key={change.key} tone="amber">{change.warning}</Note>
      ))}
      {filled.map((slot) => (
        <p className="sm-t3 sm-row sm-slot" key={slot.field}><Slot slot={slot} /><span>{slot.secret ? "已存进本机钥匙串" : slot.value ?? "已在本机填写"}</span></p>
      ))}
      {missing.length > 0 && <FillForm onDone={() => toast(`${server.name} 已补填，可以写入工具了`)} server={server} slots={missing} />}
      <span className="sm-grow" />
      <div className="sm-to">
        <span className="sm-t3">{missing.length ? "补填后可以写入" : "写入到"}</span>
        <div className="sm-chips">
          {targets.map((target) => {
            const pair = `${server.name}=${target.target}`;
            const intent = wb.intents.mcp[pair];
            const on = written.has(target.target);
            const change = changes.find((entry) => entry.target === target.target);
            const blocked = change && !change.selectable;
            return (
              <Pick
                checked={intent ?? on}
                data-place={pair}
                disabled={Boolean(target.problem) || wb.running || (missing.length > 0 && !on)}
                fresh={intent !== undefined}
                key={target.target}
                label={target.name}
                note={target.problem ?? (blocked ? "暂停" : change && !change.intent ? `待${ACTIONS[change.action] ?? change.action}` : undefined)}
                onToggle={() => wb.want((intents) => wantMcp(intents, pair, !(intent ?? on), on))}
                title={change ? readable(change.reason ?? change.cause) : undefined}
              />
            );
          })}
        </div>
        {changes.filter((change) => !change.selectable && change.reason).map((change) => (
          <span className="sm-t3 sm-t-amber sm-brk" key={change.key}>{change.targetName}：{readable(change.reason!)}</span>
        ))}
      </div>
      {dialog === "json" && <JsonDialog onClose={() => setDialog(null)} server={server} />}
      {dialog === "refill" && <RefillDialog onClose={() => setDialog(null)} server={server} />}
      {dialog === "delete" && (
        <DangerDialog busy={busy} confirmLabel="移入回收站" icon={Trash2} onClose={() => setDialog(null)} onConfirm={() => void remove()} title={`从资源库删除 ${server.name}？`}>
          <p>可以在 Skills 页的回收站恢复。这一步不会改动任何工具的配置。</p>
          {written.size > 0 && <p className="sm-t2">{names(targets.filter((target) => written.has(target.target)).map((target) => target.name))} 里的条目还在，之后可以在变更中心移除。</p>}
        </DangerDialog>
      )}
    </article>
  );
}
