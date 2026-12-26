import { useState } from "react";
import { ClipboardCheck } from "lucide-react";
import { names, readable } from "../../lib/text";
import { useShell } from "../../shell";
import { toolIcon } from "../ui/toolIcon";
import { Button, Icon } from "../ui/kit";
import { ChangeRow } from "./ChangeRow";
import { RunDialog } from "./RunDialog";

/** 已接管、还没登记的副本：能登记的一次登记完，不能登记的逐个写明原因。 */
export function RegisterPanel({ brief }: { brief?: boolean }) {
  const { wb } = useShell();
  const [running, setRunning] = useState(false);
  const all = wb.changes.filter((change) => change.action === "register");
  const ready = all.filter((change) => change.selectable);
  const blocked = all.filter((change) => !change.selectable);
  if (!all.length) return null;
  return (
    <section aria-label="接管登记" className="sm-req sm-req-tight" data-register="">
      <div className="sm-row">
        <Icon icon={ClipboardCheck} size={17} />
        <h3 className="sm-grow">接管登记</h3>
        {ready.length > 0 && <Button disabled={wb.running || wb.planning} kind="tint" onClick={() => setRunning(true)} small>{`全部登记 ${ready.length} 项`}</Button>}
      </div>
      <p className="sm-t3">
        {ready.length
          ? "这些 Skill 已经在工具目录里。登记后由资源库管理更新和卸载，登记本身不改动文件。"
          : "这些 Skill 已经在工具目录里，可以照常使用，只是不能由资源库更新和卸载。"}
      </p>
      {ready.length > 0 && (brief
        ? <p className="sm-t2 sm-brk">{names(ready.map((change) => `${change.targetName} 里的 ${change.name}`))}</p>
        : <div>{ready.map((change) => <ChangeRow change={change} key={change.key} />)}</div>)}
      {blocked.length > 0 && (
        <details open={!ready.length && blocked.length <= 3}>
          <summary>{blocked.length} 项不能登记，查看原因</summary>
          <ul className="sm-targets">
            {blocked.map((change) => (
              <li data-parked={change.name} key={change.key}>
                <Icon icon={toolIcon(change.target)} size={17} />
                <span className="sm-grow">
                  <span className="sm-row"><strong className="sm-cut">{change.name}</strong><span className="sm-t3 sm-cut">{change.targetName}</span></span>
                  <span className="sm-t3 sm-block sm-brk">{readable(change.reason ?? change.cause)}</span>
                </span>
              </li>
            ))}
          </ul>
        </details>
      )}
      {running && <RunDialog changes={ready} onClose={() => setRunning(false)} title={`登记 ${ready.length} 个已接管的 Skill`} />}
    </section>
  );
}
