import { useEffect, useState } from "react";
import { History, Undo2 } from "lucide-react";
import { api } from "../../api";
import { errorText } from "../../lib/text";
import { formatTime } from "../../lib/utils";
import type { MigrationRollbackPlan, MigrationStatus } from "../../types";
import { Button, Note } from "../ui/kit";
import { DangerDialog } from "../ui/Layer";
import { SettingCard } from "./SettingsView";

/** 只有从旧版迁移来的数据才有回退入口。 */
export function LegacyCard() {
  const [status, setStatus] = useState<MigrationStatus | null>(null);
  const [plan, setPlan] = useState<MigrationRollbackPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.getMigrationStatus().then(setStatus).catch((cause) => setError(errorText(cause)));
  }, []);

  async function run(task: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await task();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  const library = status?.libraryInitialized ? status.library : null;
  if (!library?.backup && !error) return null;
  return (
    <SettingCard icon={History} id="legacy" title="旧版数据">
      {library?.backup && (
        <div className="sm-row">
          <span className="sm-grow sm-t2 sm-brk">
            {library.createdAt ? `${formatTime(library.createdAt)} 已从旧版迁移，` : "已从旧版迁移，"}原数据的备份还在本机。
            <span className="sm-t3 sm-mono sm-block">{library.backup}</span>
          </span>
          <Button disabled={busy} onClick={() => void run(async () => setPlan(await api.getMigrationRollbackPlan()))}>回退…</Button>
        </div>
      )}
      {error && !plan && <Note tone="red">{error}</Note>}
      {plan && (
        <DangerDialog busy={busy} confirmLabel="回退并重启" icon={Undo2} onClose={() => setPlan(null)} onConfirm={() => void run(() => api.requestMigrationRollback())} title="回退到旧版数据？">
          {error && <Note tone="red">{error}</Note>}
          <p>将用迁移前的备份恢复旧版数据和旧中枢；新版资源库会移到回退存档，应用会重启。回退不会改动任何工具。</p>
          <LeftBehind plan={plan} />
        </DangerDialog>
      )}
    </SettingCard>
  );
}

/** 回退带不走的内容：仍留在工具里的新版安装与 MCP 写入，提醒先卸载。 */
function LeftBehind({ plan }: { plan: MigrationRollbackPlan }) {
  if (!plan.harnessInstalls.length && !plan.mcpWrites.length && !plan.unreadableRecords.length) return null;
  return (
    <Note tone="amber">
      下面这些由新版装到工具里，建议取消后先卸载；回退后安装记录会随资源库移走，只能手动清理。
      <ul className="sm-plain">
        {plan.harnessInstalls.map((install) => <li className="sm-brk" key={`${install.skill}@${install.path}`}>Skill {install.skill} → {install.targetName}（{install.path}）{install.linked ? "，链接安装，回退后失效" : ""}</li>)}
        {plan.mcpWrites.map((write) => <li className="sm-brk" key={`${write.server}@${write.target}`}>MCP {write.server} → {write.target}（{write.configPath}）</li>)}
        {plan.unreadableRecords.map((record) => <li className="sm-brk" key={record}>读不出 {record}，可能还有没列出的安装，请自行检查各工具</li>)}
      </ul>
    </Note>
  );
}
