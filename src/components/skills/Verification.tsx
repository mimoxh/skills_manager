import { useMemo, useState } from "react";
import { ClipboardCheck, ShieldCheck } from "lucide-react";
import { errorText, names } from "../../lib/text";
import { formatTime } from "../../lib/utils";
import { verificationTargetOptions } from "../../lib/verificationTargets";
import { useShell } from "../../shell";
import type { LibraryVerificationOutcome, LibraryVerificationRecord } from "../../types";
import { Button, Field, Icon, Note, Select, Tag, type Tone } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { toolIcon } from "../ui/toolIcon";

const VERDICTS: Record<string, { tone: Tone; label: string }> = {
  passed: { tone: "ok", label: "已通过" },
  failed: { tone: "red", label: "没有通过" },
  pending: { tone: "amber", label: "待人工验收" },
};
const FLAGS: Record<string, string> = { sensitive: "敏感文件", outsideLink: "越界符号链接" };

export function Verdict({ status }: { status: string }) {
  const verdict = VERDICTS[status] ?? { tone: "mute" as const, label: "未验证" };
  return <Tag tone={verdict.tone}>{verdict.label}</Tag>;
}

function loadText(record: LibraryVerificationRecord): string | null {
  if (record.load.reason) return record.load.reason;
  if (record.load.status === "recognized") return `已识别 ${names(record.load.skills) || record.targetName}`;
  return record.load.status === "notRecognized" ? "没有识别到" : null;
}

type Verify = (target: string, manual?: "passed" | "failed", note?: string) => Promise<LibraryVerificationOutcome>;

/** 逐个工具的验证结果：能自动验证的直接跑，不能的给出步骤由本人验收。修订和草稿共用。 */
export function Verification({ records, verify, onChanged }: {
  records: (LibraryVerificationRecord & { targetConfigured?: boolean; stale?: boolean })[];
  verify: Verify;
  onChanged: () => Promise<void> | void;
}) {
  const { state } = useShell();
  const options = useMemo(() => verificationTargetOptions(state.agents.filter((agent) => agent.type === "custom")), [state.agents]);
  const [target, setTarget] = useState("");
  const [running, setRunning] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<LibraryVerificationOutcome | null>(null);
  // 默认选第一个还没验证过、本机也有的工具。
  const configured = new Set(state.agents.map((agent) => (agent.type === "custom" ? agent.id : agent.type)));
  const next = options.find((option) => configured.has(option.value as never) && !records.some((record) => record.target === option.value)) ?? options[0];
  const chosen = target || next.value;

  async function run(where: string, manual?: "passed" | "failed", note?: string) {
    setRunning(where);
    setError(null);
    try {
      const result = await verify(where, manual, note);
      setOutcome(result);
      await onChanged();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setRunning(null);
    }
  }

  return (
    <>
      <ul className="sm-targets">
        {records.map((record) => {
          const load = loadText(record);
          return (
            <li data-verified={record.target} key={record.target}>
              <Icon icon={toolIcon(record.target)} size={17} />
              <span className="sm-grow sm-li-body">
                <span className="sm-row">
                  <span className="sm-cut">{record.targetName}</span>
                  <span className="sm-t3">{record.method === "manual" ? "人工" : "自动"} · {formatTime(record.recordedAt)}</span>
                  {record.targetConfigured === false && <Tag>本机未配置</Tag>}
                  {record.stale && <Tag tone="amber">内容已变化，需重新验证</Tag>}
                </span>
                {record.structure.reasons.map((reason) => <span className="sm-t3 sm-t-red sm-block sm-brk" key={reason}>{reason}</span>)}
                {record.content.flags.map((flag) => (
                  <span className="sm-t3 sm-block sm-brk" key={`${flag.path}/${flag.change}`}>
                    {flag.change === "added" ? "新增" : "变化"} <code>{flag.path}</code> · {names(flag.kinds.map((kind) => FLAGS[kind] ?? "可执行文件"))}
                  </span>
                ))}
                {load && <span className="sm-t3 sm-block sm-brk">{load}</span>}
                {record.note && <span className="sm-t3 sm-block sm-brk">备注：{record.note}</span>}
              </span>
              <Verdict status={record.status} />
              <Button disabled={running !== null} onClick={() => void run(record.target)} small>{running === record.target ? "验证中…" : "重新验证"}</Button>
            </li>
          );
        })}
      </ul>
      {!records.length && <p className="sm-t3 sm-gap-top">还没有验证记录。通过某个工具的验证后，才能分发到它。</p>}
      <div className="sm-row sm-gap-top">
        <Select disabled={running !== null} hideLabel label="验证目标" onChange={setTarget} options={options} value={chosen} />
        <Button disabled={running !== null} icon={ShieldCheck} kind="tint" onClick={() => void run(chosen)}>{running === chosen ? "验证中…" : "发起验证"}</Button>
      </div>
      {error && <div className="sm-gap-top"><Note tone="red">{error}</Note></div>}
      {outcome?.status === "pending" && outcome.steps && (
        <ManualCheck
          busy={running !== null}
          error={error}
          onClose={() => setOutcome(null)}
          onRecord={(result, note) => void run(outcome.target, result, note)}
          steps={outcome.steps}
          targetName={outcome.targetName}
        />
      )}
    </>
  );
}

function ManualCheck({ targetName, steps, busy, error, onRecord, onClose }: {
  targetName: string;
  steps: string[];
  busy: boolean;
  error: string | null;
  onRecord: (result: "passed" | "failed", note?: string) => void;
  onClose: () => void;
}) {
  const [note, setNote] = useState("");
  const record = (result: "passed" | "failed") => onRecord(result, note.trim() || undefined);
  return (
    <Dialog
      footer={
        <>
          <Button disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy} onClick={() => record("failed")}>没有通过</Button>
          <Button disabled={busy} kind="main" onClick={() => record("passed")}>通过</Button>
        </>
      }
      icon={ClipboardCheck}
      onClose={onClose}
      sub="这个工具不能自动验证，要你打开看一眼。"
      title={`在 ${targetName} 里验收`}
    >
      <ol className="sm-numbered">{steps.map((step) => <li key={step}>{step}</li>)}</ol>
      <Field error={error} label="备注（可以不填）" onChange={(event) => setNote(event.target.value)} value={note} />
    </Dialog>
  );
}
