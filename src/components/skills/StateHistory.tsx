import { useCallback, useEffect, useState } from "react";
import { History } from "lucide-react";
import { api } from "../../api";
import { deviceLabel } from "../../lib/conflicts";
import { describeState } from "../../lib/history";
import { errorText } from "../../lib/text";
import { formatTime } from "../../lib/utils";
import { useShell } from "../../shell";
import type { HarnessImpactEntry, LibraryStateHistoryView } from "../../types";
import { Button, Note, Tag, Tile } from "../ui/kit";
import { Impact } from "./Impact";

/** 分类、推荐版本或 MCP 配置的每次改动；恢复只改资源库，工具里的内容要另外确认。 */
export function StateHistory({ kind, name }: { kind: "skill" | "mcp"; name: string }) {
  const { refreshAll, toast } = useShell();
  const [view, setView] = useState<LibraryStateHistoryView | null>(null);
  const [impact, setImpact] = useState<HarnessImpactEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      setView(await (kind === "skill" ? api.listLibraryStateHistory(name) : api.listLibraryStateHistory(undefined, name)));
      setError(null);
    } catch (cause) {
      setView(null);
      setError(errorText(cause));
    }
  }, [kind, name]);

  useEffect(() => {
    void load();
  }, [load]);

  async function restore(id: string) {
    setBusy(true);
    try {
      const outcome = await api.restoreLibraryState(id);
      setImpact(outcome.harnessImpact ?? []);
      toast(outcome.changed === false ? "和现在的状态一样，没有改动" : "已恢复到这个状态");
      await Promise.all([load(), refreshAll()]);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      {error && <Note tone="red">{error}</Note>}
      <Impact entries={impact} />
      <ul className="sm-targets">
        {(view?.entries ?? []).map((entry) => (
          <li key={entry.id}>
            <Tile icon={History} />
            <span className="sm-grow sm-li-body">
              <strong className="sm-brk">{describeState(kind, entry.value)}</strong>
              <span className="sm-t3 sm-block">{entry.thisDevice === false && entry.device ? deviceLabel(entry.device) : "本机"} · {formatTime(entry.at)}</span>
            </span>
            {entry.current ? <Tag tone="main">当前</Tag> : <Button disabled={busy} onClick={() => void restore(entry.id)} small>恢复到这里</Button>}
          </li>
        ))}
      </ul>
      {view && !view.entries.length && <p className="sm-t3 sm-gap-top">最近 30 天没有改动。</p>}
    </>
  );
}
