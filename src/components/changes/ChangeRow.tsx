import { KeyRound } from "lucide-react";
import { ACTIONS, readable } from "../../lib/text";
import { cx, methodText } from "../../lib/utils";
import { dropVersion, isSelected, wantMaintenance, wantMcp, wantSkill, type WorkbenchChange } from "../../lib/changes";
import { useShell } from "../../shell";
import type { AffectedHarness } from "../../types";
import { api } from "../../api";
import { Button, CheckBox, Note, Select, Tag } from "../ui/kit";
import { DiffFiles, LaunchBlock, diffCounts } from "./details";
import { useVersionOf } from "./versions";

const TONES: Record<string, string> = { remove: "sm-t-red", update: "sm-t-amber", rollback: "sm-t-amber", replace: "sm-t-amber" };
const SOURCES: Record<string, string> = { mcp: "MCP", maintenance: "维护 Skill" };

/** 隐藏的工具同样会读共享目录，要写明。 */
export const affectedName = (tool: AffectedHarness) => (tool.hidden ? `${tool.targetName}（已隐藏）` : tool.targetName);

/** 撤回本人在别的页拨出来的意图。 */
export function useWithdraw() {
  const { wb } = useShell();
  return (change: WorkbenchChange) =>
    wb.want((intents) => {
      if (change.batch.startsWith("version:")) return dropVersion(intents, `${change.name}@${change.target}`);
      const pair = `${change.name}=${change.target}`;
      if (change.source === "mcp") return wantMcp(intents, pair, false, false);
      if (change.source === "maintenance") return wantMaintenance(intents, pair, false, false);
      return wantSkill(intents, change.name, change.target, null);
    });
}

function versionsText(change: WorkbenchChange, versionOf: (revision?: string) => string | undefined): string {
  const from = change.fromVersion ?? versionOf(change.fromRevision);
  if (change.action === "remove") return from ? `v${from}` : "";
  if (from && change.version && from !== change.version) return `v${from} → v${change.version}`;
  return change.version ? `v${change.version}` : "";
}

/** 队列里的一项：勾选、内容差异、写入前后的命令，以及拦下的原因。 */
export function ChangeRow({ change, readOnly, showTarget }: { change: WorkbenchChange; readOnly?: boolean; showTarget?: boolean }) {
  const { wb, attempt, refreshAll } = useShell();
  const withdraw = useWithdraw();
  const versionOf = useVersionOf();
  const checked = isSelected(change, wb.selection);
  const radio = Boolean(change.conflictPath);
  const blocked = !change.selectable;
  const counts = diffCounts(change.diff);

  function toggle() {
    if (radio) {
      const key = `${change.batch}|${change.conflictPath}`;
      wb.setSelection((current) => {
        const { [key]: chosen, ...rest } = current.choices;
        return { ...current, choices: chosen === change.id ? rest : { ...rest, [key]: change.id } };
      });
      return;
    }
    wb.setSelection((current) => ({ ...current, touched: { ...current.touched, [change.key]: !checked } }));
  }

  const body = (
    <span className="sm-grow">
      <span className="sm-row">
        <strong className="sm-cut">{change.name}</strong>
        <span className={blocked ? "sm-t3" : TONES[change.action] ?? "sm-t-main"}>{blocked ? "暂停" : ACTIONS[change.action] ?? change.action}</span>
        {showTarget && <span className="sm-t2 sm-cut">{change.targetName}</span>}
        {SOURCES[change.source] && <Tag>{SOURCES[change.source]}</Tag>}
        {change.variant && change.variant !== "general" && <Tag title="变体">{change.variant}</Tag>}
        <span className="sm-grow" />
        <span className="sm-t3 sm-num sm-cut">{versionsText(change, versionOf)}</span>
      </span>
      <span className="sm-t3 sm-brk sm-block">{readable(change.cause)}</span>
      {change.affected.length > 1 && <span className="sm-t3 sm-brk sm-block">会影响：{change.affected.map(affectedName).join("、")}</span>}
      {change.reason && <span className={cx("sm-t3 sm-brk sm-block", blocked && "sm-t-amber")}>{readable(change.reason)}</span>}
    </span>
  );

  return (
    <div className="sm-chg-row" data-change={change.key}>
      <div className="sm-grow">
        {readOnly || blocked ? (
          <div className={cx("sm-chg", blocked && "sm-chg-off")}>{body}</div>
        ) : (
          <button
            aria-checked={checked}
            aria-label={`${ACTIONS[change.action] ?? change.action} ${change.name}`}
            className={cx("sm-chg", change.action === "remove" && "sm-is-red")}
            disabled={wb.running}
            onClick={toggle}
            role={radio ? "radio" : "checkbox"}
            type="button"
          >
            <CheckBox />
            {body}
          </button>
        )}
        <div className="sm-chg-more">
          {change.localEdit && <Tag tone="amber">{change.localEdit.label}</Tag>}
          {(change.status === "needsChoice" || change.status === "noMatch") && <VariantPicker change={change} />}
          {counts && (
            <details>
              <summary>{counts} 个文件{change.method ? ` · ${methodText(change.method)}安装` : ""}</summary>
              <DiffFiles diff={change.diff} />
            </details>
          )}
          {change.launch && <LaunchBlock launch={change.launch} />}
          {change.warning && <Note icon={KeyRound} tone="amber">{change.warning}</Note>}
          {change.configPath && <span className="sm-t3 sm-mono sm-brk">{change.configPath}</span>}
          {change.outsideLinks.map((link) => (
            <Note key={link.path} tone="amber">越界链接 <code>{link.path}</code> → <code>{link.target}</code></Note>
          ))}
          {change.hints.map((hint) => <span className="sm-t3 sm-brk" key={hint.message}>{hint.message}</span>)}
        </div>
      </div>
      {!readOnly && change.source === "link" && change.action === "remove" && (
        <Button
          disabled={wb.running}
          onClick={() => void attempt(async () => {
            await api.keepLibraryInstall(change.name, change.target);
            await refreshAll();
          }, `${change.targetName} 会保留 ${change.name}，不再提示移除`)}
          small
          title="一直装着，不再提示移除"
        >
          保留
        </Button>
      )}
      {!readOnly && change.intent && <Button disabled={wb.running} kind="bare" onClick={() => withdraw(change)} small>撤回</Button>}
    </div>
  );
}

/** 有多个变体都合适，或没有合适的变体时，由本人指定。 */
function VariantPicker({ change }: { change: WorkbenchChange }) {
  const { wb } = useShell();
  const all = wb.data.library?.skills.find((skill) => skill.name === change.name)?.variants.map((variant) => variant.name) ?? [];
  const candidates = change.status === "needsChoice" && change.candidates.length ? change.candidates : all;
  return (
    <Select
      hideLabel
      label={`${change.name} 在 ${change.targetName} 用哪个变体`}
      onChange={(variant) => variant && wb.want((intents) => wantSkill(intents, change.name, change.target, "install", variant))}
      options={[{ value: "", label: change.status === "needsChoice" ? "选择变体…" : "没有匹配的变体，选一个试用…" }, ...candidates.map((name) => ({ value: name, label: name }))]}
      value=""
    />
  );
}
