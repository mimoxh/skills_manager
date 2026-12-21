import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import { methodText } from "../../lib/utils";
import type {
  DistributionItem,
  DistributionPreview,
  InstallListing,
  LibraryVariantEntry,
} from "../../types";

function actionText(action: string): string {
  switch (action) {
    case "install":
      return "新安装";
    case "update":
      return "更新";
    case "remove":
      return "移除";
    case "keep":
      return "保持";
    case "register":
      return "接管登记";
    case "replace":
      return "替换";
    case "keepLocal":
      return "保留本机内容";
    default:
      return action;
  }
}

function statusText(status: string): string {
  switch (status) {
    case "ready":
      return "可执行";
    case "installed":
      return "已安装";
    case "updated":
      return "已更新";
    case "removed":
      return "已移除";
    case "needsChoice":
      return "需要选择变体";
    case "noMatch":
      return "无匹配变体";
    case "blocked":
      return "被阻止";
    case "alreadyInstalled":
      return "已安装过";
    case "skipped":
      return "已跳过";
    case "failed":
      return "失败";
    default:
      return status;
  }
}

function resultText(result: string): string {
  if (result === "succeeded") return "成功";
  if (result === "skipped") return "跳过";
  if (result === "failed") return "失败";
  return result;
}

function statusClass(status: string): string {
  if (["ready", "installed", "updated", "removed"].includes(status)) return "badge-success";
  if (["blocked", "failed"].includes(status)) return "badge-warning";
  return "badge-muted";
}

function resultClass(result: string): string {
  if (result === "succeeded") return "badge-success";
  if (result === "failed") return "badge-warning";
  return "badge-muted";
}

function shortRevision(revision?: string | null): string {
  if (!revision) return "—";
  const hex = revision.replace(/^sha256:/, "");
  return hex.length > 12 ? `${hex.slice(0, 12)}…` : hex;
}

function selectionText(selection: string): string {
  if (selection === "auto") return "自动";
  if (selection === "chosen") return "手动选择";
  if (selection === "trial") return "试用";
  return selection;
}

export function DistributionPreviewPanel({
  skillName,
  variants,
  listing,
  loading,
  onRecordsChanged,
}: {
  skillName: string;
  variants: LibraryVariantEntry[];
  listing: InstallListing | null;
  loading: boolean;
  onRecordsChanged: () => Promise<void> | void;
}) {
  const [selectedTargets, setSelectedTargets] = useState<string[]>([]);
  const [removes, setRemoves] = useState<string[]>([]);
  const [choices, setChoices] = useState<Record<string, string>>({});
  const [preview, setPreview] = useState<DistributionPreview | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [conflictChoices, setConflictChoices] = useState<Record<string, string>>({});
  const [checking, setChecking] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [staleMessage, setStaleMessage] = useState<string | null>(null);
  const [previewNonce, setPreviewNonce] = useState(0);

  const harnesses = listing?.harnesses ?? [];
  const records = listing?.installs ?? [];
  const variantNames = useMemo(() => variants.map((variant) => variant.name), [variants]);
  const busy = checking || confirming;
  const orderedTargets = useMemo(
    () => harnesses.map((harness) => harness.target).filter((target) => selectedTargets.includes(target)),
    [harnesses, selectedTargets],
  );
  const requestKey = useMemo(
    () => JSON.stringify({ targets: orderedTargets, removes, choices }),
    [orderedTargets, removes, choices],
  );
  const itemById = useMemo(
    () => new Map((preview?.items ?? []).map((item) => [item.id, item])),
    [preview],
  );
  const conflictPathByItem = useMemo(() => {
    const map = new Map<string, string>();
    for (const conflict of preview?.conflicts ?? []) {
      for (const id of conflict.items) map.set(id, conflict.path);
    }
    return map;
  }, [preview]);

  function applyPreview(next: DistributionPreview, preserveSelection = false) {
    setPreview(next);
    if (!preserveSelection) {
      setChecked(Object.fromEntries(next.items.map((item) => [item.id, item.defaultSelected])));
      setConflictChoices({});
    }
  }

  useEffect(() => {
    setSelectedTargets([]);
    setRemoves([]);
    setChoices({});
    setPreview(null);
    setChecked({});
    setConflictChoices({});
    setError(null);
    setStaleMessage(null);
  }, [skillName]);

  useEffect(() => {
    const request = JSON.parse(requestKey) as {
      targets: string[];
      removes: string[];
      choices: Record<string, string>;
    };
    if (!request.targets.length && !request.removes.length) {
      setPreview(null);
      setChecked({});
      setConflictChoices({});
      setChecking(false);
      return;
    }
    let cancelled = false;
    setChecking(true);
    setError(null);
    setStaleMessage(null);
    api.previewDistribution(skillName, request.targets, request.removes, request.choices)
      .then((next) => {
        if (!cancelled) applyPreview(next);
      })
      .catch((cause) => {
        if (!cancelled) {
          setPreview(null);
          setError(String(cause));
        }
      })
      .finally(() => {
        if (!cancelled) setChecking(false);
      });
    return () => {
      cancelled = true;
    };
    // requestKey 已包含 targets/removes/choices；previewNonce 用于输入不变时强制重新预览。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [skillName, requestKey, previewNonce]);

  function toggleTarget(target: string) {
    setPreview(null);
    setSelectedTargets((current) => current.includes(target)
      ? current.filter((entry) => entry !== target)
      : [...current, target]);
    setRemoves((current) => current.filter((entry) => entry !== target));
    if (selectedTargets.includes(target)) {
      setChoices((current) => {
        const next = { ...current };
        delete next[target];
        return next;
      });
    }
  }

  function toggleRemove(target: string) {
    setRemoves((current) => current.includes(target)
      ? current.filter((entry) => entry !== target)
      : [...current, target]);
    if (!removes.includes(target)) {
      setSelectedTargets((current) => current.filter((entry) => entry !== target));
    }
  }

  function changeChoice(target: string, variant: string) {
    setChoices((current) => {
      const next = { ...current };
      if (variant) {
        next[target] = variant;
      } else {
        delete next[target];
      }
      return next;
    });
  }

  function isItemChecked(item: DistributionItem): boolean {
    const conflictPath = conflictPathByItem.get(item.id);
    if (conflictPath) return conflictChoices[conflictPath] === item.id;
    return checked[item.id] ?? item.defaultSelected;
  }

  function setItemChecked(item: DistributionItem, value: boolean) {
    const conflictPath = conflictPathByItem.get(item.id);
    if (conflictPath) {
      setConflictChoices((current) => {
        const next = { ...current };
        if (value) {
          next[conflictPath] = item.id;
        } else {
          delete next[conflictPath];
        }
        return next;
      });
      return;
    }
    setChecked((current) => ({ ...current, [item.id]: value }));
  }

  function chooseConflict(path: string, id: string) {
    setConflictChoices((current) => ({ ...current, [path]: id }));
  }

  const conflictsResolved = (preview?.conflicts ?? []).every((conflict) => {
    const choice = conflictChoices[conflict.path];
    return choice != null && conflict.items.includes(choice);
  });

  async function confirm() {
    if (!preview) return;
    const select: string[] = [];
    const deselect: string[] = [];
    for (const item of preview.items) {
      if (!item.selectable) continue;
      const wanted = isItemChecked(item);
      if (wanted && !item.defaultSelected) select.push(item.id);
      if (!wanted && item.defaultSelected) deselect.push(item.id);
    }
    setConfirming(true);
    setError(null);
    setStaleMessage(null);
    try {
      const result = await api.confirmDistribution(
        skillName,
        orderedTargets,
        removes,
        choices,
        preview.previewId,
        select,
        deselect,
      );
      applyPreview(result, true);
      await onRecordsChanged();
    } catch (cause) {
      const message = String(cause);
      setError(message);
      if (message.includes("预览编号已失效")) setStaleMessage(message);
    } finally {
      setConfirming(false);
    }
  }

  function itemChoiceControl(item: DistributionItem) {
    if (item.status !== "needsChoice" && item.status !== "noMatch") return null;
    const candidates = item.status === "needsChoice" ? item.candidates ?? [] : variantNames;
    return (
      <label className="distribution-preview-choice">
        {item.status === "needsChoice" ? "变体" : "试用变体"}
        <select
          className="library-install-select"
          disabled={busy || preview?.executed}
          onChange={(event) => changeChoice(item.target, event.target.value)}
          value={choices[item.target] ?? ""}
        >
          <option value="">{item.status === "needsChoice" ? "选择变体…" : "不试用"}</option>
          {candidates.map((candidate) => (
            <option key={candidate} value={candidate}>{candidate}</option>
          ))}
        </select>
      </label>
    );
  }

  function diffBlock(item: DistributionItem) {
    if (!item.diff) return null;
    const total = item.diff.added.length + item.diff.removed.length + item.diff.modified.length;
    return (
      <details className="distribution-preview-diff">
        <summary>
          差异：新增 {item.diff.added.length}，删除 {item.diff.removed.length}，修改 {item.diff.modified.length}
        </summary>
        {total > 0 && (
          <div className="distribution-preview-diff-lists">
            {([
              ["新增", item.diff.added],
              ["删除", item.diff.removed],
              ["修改", item.diff.modified],
            ] as const).map(([label, files]) => files.length > 0 && (
              <div key={`${item.id}-${label}`}>
                <span className="distribution-preview-diff-label">{label}</span>
                {files.map((file) => <code key={`${item.id}-${label}-${file}`}>{file}</code>)}
              </div>
            ))}
          </div>
        )}
      </details>
    );
  }

  function itemRow(item: DistributionItem) {
    const conflictPath = conflictPathByItem.get(item.id);
    return (
      <div className="distribution-preview-item" key={item.id}>
        <div className="distribution-preview-item-head">
          <label className="distribution-preview-check" title={conflictPath ? "同目录来源请在下方选择" : item.path}>
            <input
              checked={isItemChecked(item)}
              disabled={!item.selectable || busy || preview?.executed}
              onChange={(event) => setItemChecked(item, event.target.checked)}
              type="checkbox"
            />
            <span className="distribution-preview-action">{actionText(item.action)}</span>
          </label>
          <code className="distribution-preview-id">{item.id}</code>
          <span className={`badge ${statusClass(item.status)}`}>{statusText(item.status)}</span>
          {item.result && <span className={`badge ${resultClass(item.result)}`}>结果：{resultText(item.result)}</span>}
          {item.method && <span className="library-muted">{methodText(item.method)}</span>}
          {item.localEdit && <span className="badge badge-warning">{item.localEdit.label}</span>}
        </div>
        <div className="distribution-preview-cause">{item.cause}</div>
        {(item.fromRevision || item.revision) && (
          <div className="distribution-preview-revisions">
            {item.fromRevision && <span>从 <code>{shortRevision(item.fromRevision)}</code></span>}
            {item.fromRevision && item.revision && <span>→</span>}
            {item.revision && <span>到 <code>{shortRevision(item.revision)}</code></span>}
          </div>
        )}
        {diffBlock(item)}
        {itemChoiceControl(item)}
        {item.reason && <div className="library-muted">{item.reason}</div>}
        {item.backup?.path && <div className="library-muted">备份路径：<code>{item.backup.path}</code></div>}
        {(item.outsideLinks ?? []).length > 0 && (
          <div className="distribution-preview-escaping">
            {item.outsideLinks?.map((link) => (
              <div key={`${item.id}-${link.path}`}>
                越界链接 <code>{link.path}</code> → <code>{link.target}</code>
              </div>
            ))}
          </div>
        )}
        {(item.hints ?? []).map((hint, index) => (
          <div className="library-install-hint" key={`${item.id}-hint-${index}`}>{hint.message}</div>
        ))}
      </div>
    );
  }

  return (
    <>
      <div className="library-install-targets">
        {harnesses.map((harness) => (
          <label className="library-install-target" key={harness.agentId} title={harness.skillsPath}>
            <input
              checked={selectedTargets.includes(harness.target)}
              disabled={!harness.supported || busy}
              onChange={() => toggleTarget(harness.target)}
              type="checkbox"
            />
            <span>{harness.targetName}</span>
            {!harness.supported && <span className="badge badge-muted">暂不支持</span>}
          </label>
        ))}
        {!loading && harnesses.length === 0 && <div className="library-muted">本机没有可安装目标</div>}
      </div>
      <div className="library-muted library-install-note">
        勾选目标后自动预览；移除默认不勾选，确认后才写入
      </div>
      {error && (
        <div className="library-error">
          {error}
          {staleMessage && (
            <button
              className="btn btn-secondary btn-sm distribution-preview-repreview"
              onClick={() => setPreviewNonce((value) => value + 1)}
              type="button"
            >
              重新预览
            </button>
          )}
        </div>
      )}
      {checking && <div className="library-muted">预览中…</div>}
      {preview && (
        <div className="distribution-preview">
          <div className="distribution-preview-toolbar">
            <span className="library-muted">预览编号 <code>{preview.previewId}</code></span>
            <button
              className="btn btn-secondary btn-sm"
              disabled={busy}
              onClick={() => setPreviewNonce((value) => value + 1)}
              type="button"
            >
              重新预览
            </button>
            <button
              className="btn btn-primary btn-sm"
              disabled={busy || preview.executed || !conflictsResolved}
              onClick={() => void confirm()}
              type="button"
            >
              {confirming ? "确认中…" : "确认执行"}
            </button>
          </div>
          {!conflictsResolved && (
            <div className="library-muted">同一目标目录有多个来源，必须分别选择一个来源后才能确认</div>
          )}
          {preview.groups.map((group) => (
            <section className="distribution-preview-group" key={group.target}>
              <div className="distribution-preview-group-title" title={group.skillsPath}>
                {group.targetName}
              </div>
              {group.items.map((id) => {
                const item = itemById.get(id);
                return item ? itemRow(item) : null;
              })}
            </section>
          ))}
          {preview.conflicts.map((conflict) => (
            <div className="distribution-preview-conflict" key={conflict.path}>
              <div className="distribution-preview-conflict-title">同一目录来源选择：<code>{conflict.path}</code></div>
              {conflict.items.map((id) => {
                const item = itemById.get(id);
                return (
                  <label className="distribution-preview-conflict-choice" key={id}>
                    <input
                      checked={conflictChoices[conflict.path] === id}
                      disabled={busy || preview.executed}
                      name={`distribution-conflict-${conflict.path}`}
                      onChange={() => chooseConflict(conflict.path, id)}
                      type="radio"
                    />
                    <span>{id}{item?.variant ? ` · ${item.variant}` : ""} · {shortRevision(item?.revision)}</span>
                  </label>
                );
              })}
              <label className="distribution-preview-conflict-choice">
                <input
                  checked={conflictChoices[conflict.path] == null}
                  disabled={busy || preview.executed}
                  name={`distribution-conflict-${conflict.path}`}
                  onChange={() => setConflictChoices((current) => {
                    const next = { ...current };
                    delete next[conflict.path];
                    return next;
                  })}
                  type="radio"
                />
                <span>暂不选择</span>
              </label>
            </div>
          ))}
          {preview.summary && (
            <div className="distribution-preview-summary">
              汇总：成功 {preview.summary.succeeded}，跳过 {preview.summary.skipped}，失败 {preview.summary.failed}
            </div>
          )}
        </div>
      )}

      <div className="library-install-records">
        <div className="library-install-subtitle">本机安装记录</div>
        {records.map((record) => (
          <div className="library-install-record" key={`${record.target}:${record.agentId}`}>
            <div className="library-install-row-top">
              <span className="library-install-target-name">{record.targetName}</span>
              <span>{record.variant} · {record.version}</span>
              <span className="library-muted">
                {record.mode === "pinned" ? "固定" : "跟随推荐"} · {selectionText(record.selection)} · {methodText(record.method)}
              </span>
              <button
                className="btn btn-secondary btn-sm"
                disabled={busy}
                onClick={() => toggleRemove(record.target)}
                type="button"
              >
                {removes.includes(record.target) ? "取消移除" : "加入移除"}
              </button>
            </div>
            <div className="library-install-path" title={record.path}>{record.path}</div>
            {record.linkTarget && <div className="library-install-path" title={record.linkTarget}>链接到 {record.linkTarget}</div>}
            {(record.hints ?? []).map((hint, index) => (
              <div className="library-install-hint" key={`${record.target}-record-hint-${index}`}>
                {hint.message}
              </div>
            ))}
          </div>
        ))}
        {!loading && records.length === 0 && <div className="library-muted">此 Skill 还没有本机安装记录</div>}
      </div>
    </>
  );
}
