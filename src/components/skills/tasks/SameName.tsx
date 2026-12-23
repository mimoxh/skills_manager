import { originLabel, names, shortRevision } from "../../../lib/text";
import { formatTime } from "../../../lib/utils";
import type { CompareItem, ImportDecision } from "../../../types";
import { Button, Choice, Field, Note, Select } from "../../ui/kit";

export interface SameNameState {
  choice: ImportDecision["choice"] | null;
  history: string;
  variant: string;
  separate: string;
}

export const EMPTY_CHOICE: SameNameState = { choice: null, history: "general", variant: "", separate: "" };

/** 名称留空时由后端取建议的名字。 */
export function decisionOf(path: string, state: SameNameState | undefined): ImportDecision[] {
  if (!state?.choice) return [];
  return [{ path, choice: state.choice, name: state[state.choice].trim() || null }];
}

/** 比较结果里默认并入通用变体。 */
export function defaultHistory(item: CompareItem): string {
  const variants = item.comparisons.map((comparison) => comparison.variant);
  return variants.includes("general") ? "general" : variants[0] ?? "general";
}

/** 资源库里有同名但内容不同的 Skill：三选一，不会自动合并。导入和接管共用。 */
export function SameName({ label, state, diff, loading, onCompare, onChange }: {
  label: string;
  state: SameNameState;
  diff?: CompareItem;
  loading: boolean;
  onCompare: () => void;
  onChange: (update: Partial<SameNameState>) => void;
}) {
  if (diff?.identical) {
    return <Note>内容和变体 {diff.identical.variant} 的 v{diff.identical.version} 相同，不会新增版本，只补记来源。</Note>;
  }
  const variants = [...new Set((diff?.comparisons ?? []).map((comparison) => comparison.variant))];
  return (
    <div className="sm-opts sm-indent">
      <div className="sm-row sm-wrap">
        <span className="sm-t3 sm-grow">资源库里已有同名、内容不同的 Skill，要选怎么处理。</span>
        {!diff && <Button disabled={loading} onClick={onCompare} small>{loading ? "比较中…" : "查看差异"}</Button>}
      </div>
      {diff && <Differences diff={diff} />}
      <div aria-label={`${label} 怎么处理`} className="sm-opts" role="radiogroup">
        <Choice checked={state.choice === "history"} detail="放进已有变体，推荐版本不变" onSelect={() => onChange({ choice: "history" })} title="并为历史版本" />
        {state.choice === "history" && variants.length > 1 && (
          <Select label="放进哪个变体" onChange={(history) => onChange({ history })} options={variants.map((name) => ({ value: name, label: name }))} value={state.history} />
        )}
        <Choice checked={state.choice === "variant"} detail="同一个 Skill 下多一个变体" onSelect={() => onChange({ choice: "variant" })} title="作为新变体" />
        {state.choice === "variant" && (
          <Field label="变体名称" note="不填就用建议的名称。" onChange={(event) => onChange({ variant: event.target.value })} placeholder={diff?.suggested.variant} value={state.variant} />
        )}
        <Choice checked={state.choice === "separate"} detail="换一个新名字单独入库" onSelect={() => onChange({ choice: "separate" })} title="作为独立 Skill" />
        {state.choice === "separate" && (
          <Field label="新名字" note="不填就用建议的名称。" onChange={(event) => onChange({ separate: event.target.value })} placeholder={diff?.suggested.separate} value={state.separate} />
        )}
      </div>
    </div>
  );
}

function Differences({ diff }: { diff: CompareItem }) {
  return (
    <>
      {diff.comparisons.map((comparison) => (
        <div className="sm-compare-old" key={comparison.variant}>
          <strong>和 {comparison.variant} 的 v{comparison.version} 相比</strong>
          <span className="sm-t3 sm-block sm-brk">
            {shortRevision(comparison.revision)} · {formatTime(comparison.importedAt)} · {names(comparison.origins.map(originLabel)) || "来源未知"}
          </span>
          <div className="sm-diff">
            {comparison.added.map((path) => <span key={`+${path}`}>+ {path}</span>)}
            {comparison.removed.map((path) => <span key={`-${path}`}>- {path}</span>)}
            {!comparison.added.length && !comparison.removed.length && !comparison.modified.length && <span>没有文件差异</span>}
          </div>
          {comparison.modified.map((file) => (
            <details key={file.path}>
              <summary><code>~ {file.path}</code> {file.summary}</summary>
              {file.lineDiff && <pre className="sm-line sm-raw">{file.lineDiff}</pre>}
            </details>
          ))}
        </div>
      ))}
    </>
  );
}
