import { useEffect, useState } from "react";
import { api } from "../../api";
import { errorText } from "../../lib/text";
import { formatTime } from "../../lib/utils";
import type { AgentProfile, GroupedSkill, HarnessVerification } from "../../types";
import { Button, Field, Note, Select, Tag } from "../ui/kit";

/** 自定义工具没法自动验证：按步骤打开看一眼，再把结果记下来。 */
export function ToolAcceptance({ agent, installed }: { agent: AgentProfile; installed: GroupedSkill[] }) {
  const [skill, setSkill] = useState("");
  const [note, setNote] = useState("");
  const [view, setView] = useState<HarnessVerification | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    setError(null);
    api.getHarnessVerification(agent.id, skill || null)
      .then((next) => current && setView(next))
      .catch((cause) => current && setError(errorText(cause)));
    return () => {
      current = false;
    };
  }, [agent.id, skill]);

  async function record(result: "passed" | "failed") {
    setBusy(true);
    setError(null);
    try {
      setView(await api.recordHarnessVerification(agent.id, skill || null, result, note.trim() || null));
      setNote("");
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-label="人工验收" className="sm-req">
      <div><h3>人工验收</h3><p className="sm-t3">自定义工具不能自动验证，按下面的步骤确认后记录结果。</p></div>
      <ol className="sm-numbered">{view?.steps.map((step) => <li key={step}>{step}</li>)}</ol>
      <div className="sm-form">
        <Select disabled={busy} label="验收哪个 Skill" onChange={setSkill} options={[{ value: "", label: "全部，不指定" }, ...installed.map((item) => ({ value: item.title, label: item.title }))]} value={skill} />
        <Field disabled={busy} label="备注（可以不填）" onChange={(event) => setNote(event.target.value)} value={note} />
      </div>
      {error && <Note tone="red">{error}</Note>}
      <div className="sm-row">
        <Button disabled={busy || !view} kind="main" onClick={() => void record("passed")} small>记录通过</Button>
        <Button disabled={busy || !view} onClick={() => void record("failed")} small>记录没有通过</Button>
      </div>
      {view && (view.records.length
        ? (
          <ul className="sm-plain">
            {view.records.map((entry) => (
              <li className="sm-row sm-wrap" key={`${entry.recordedAt}/${entry.skill}/${entry.result}`}>
                <Tag tone={entry.result === "passed" ? "ok" : "red"}>{entry.result === "passed" ? "通过" : "没有通过"}</Tag>
                <span>{entry.skill ?? "全部 Skill"}</span>
                <span className="sm-t3">{formatTime(entry.recordedAt)}{entry.note ? ` · ${entry.note}` : ""}</span>
              </li>
            ))}
          </ul>
        )
        : <p className="sm-t3">还没有验收记录。</p>)}
    </section>
  );
}
