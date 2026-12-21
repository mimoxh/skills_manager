import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import { methodText } from "../../lib/utils";
import type {
  DistributionItem,
  InstallListing,
  InstallRecordView,
  LibraryVariantEntry,
  VersionOperation,
  VersionPreview,
} from "../../types";

interface VersionRequestState {
  operation: VersionOperation;
  skills: string[];
  targets: string[];
  version?: string;
  revision?: string;
}

interface VersionOption {
  key: string;
  label: string;
  version?: string;
  revision?: string;
}

function operationText(operation: VersionOperation): string {
  switch (operation) {
    case "update":
      return "批量更新";
    case "pin":
      return "固定";
    case "unpin":
      return "取消固定";
    case "rollback":
      return "回退";
  }
}

function actionText(action: string): string {
  switch (action) {
    case "update":
      return "更新";
    case "keep":
      return "保持";
    case "pin":
      return "固定";
    case "unpin":
      return "取消固定";
    case "rollback":
      return "回退";
    default:
      return action;
  }
}

function statusText(status: string): string {
  switch (status) {
    case "ready":
      return "可执行";
    case "blocked":
      return "被阻止";
    case "updated":
      return "已更新";
    case "pinned":
      return "已固定";
    case "unpinned":
      return "已取消固定";
    case "rolledBack":
      return "已回退";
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
  if (["ready", "updated", "pinned", "unpinned", "rolledBack"].includes(status)) return "badge-success";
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

function recordKey(record: InstallRecordView): string {
  return `${record.target}:${record.agentId}`;
}

function versionOptions(record: InstallRecordView, variants: LibraryVariantEntry[]): VersionOption[] {
  const variant = variants.find((entry) => entry.name === record.variant);
  if (!variant) return [];
  return variant.versions.flatMap((version) => {
    const byRevision = version.revisions.length > 1;
    return version.revisions.map((revision) => ({
      key: byRevision ? `revision:${revision.revision}` : `version:${version.version}`,
      label: byRevision
        ? `${version.version}（${shortRevision(revision.revision)}）`
        : version.version,
      version: byRevision ? undefined : version.version,
      revision: byRevision ? revision.revision : undefined,
    }));
  });
}

export function InstallVersionsPanel({
  skillName,
  variants,
  listing,
  onRecordsChanged,
}: {
  skillName: string;
  variants: LibraryVariantEntry[];
  listing: InstallListing | null;
  onRecordsChanged: () => Promise<void> | void;
}) {
  const [request, setRequest] = useState<VersionRequestState | null>(null);
  const [preview, setPreview] = useState<VersionPreview | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [selections, setSelections] = useState<Record<string, string>>({});
  const [previewing, setPreviewing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [staleMessage, setStaleMessage] = useState<string | null>(null);

  const records = listing?.installs ?? [];
  const suggestions = listing?.updateSuggestions ?? [];
  const busy = previewing || confirming;
  const itemById = useMemo(
    () => new Map((preview?.items ?? []).map((item) => [item.id, item])),
    [preview],
  );

  useEffect(() => {
    setRequest(null);
    setPreview(null);
    setChecked({});
    setSelections({});
    setError(null);
    setStaleMessage(null);
  }, [skillName]);

  function applyPreview(next: VersionPreview, preserveSelection = false) {
    setPreview(next);
    if (!preserveSelection) {
      setChecked(Object.fromEntries(next.items.map((item) => [item.id, item.defaultSelected])));
    }
  }

  async function startPreview(nextRequest: VersionRequestState) {
    setRequest(nextRequest);
    setPreview(null);
    setChecked({});
    setError(null);
    setStaleMessage(null);
    setPreviewing(true);
    try {
      const next = await api.previewInstallVersions(
        nextRequest.operation,
        nextRequest.skills,
        nextRequest.targets,
        nextRequest.version,
        nextRequest.revision,
      );
      applyPreview(next);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setPreviewing(false);
    }
  }

  function selectedVersion(record: InstallRecordView): VersionOption | undefined {
    const key = selections[recordKey(record)];
    return versionOptions(record, variants).find((option) => option.key === key);
  }

  function previewForRecord(record: InstallRecordView, operation: "pin" | "unpin") {
    void startPreview({
      operation,
      skills: [skillName],
      targets: [record.target],
    });
  }

  function previewChosenVersion(record: InstallRecordView, operation: "pin" | "rollback") {
    const chosen = selectedVersion(record);
    if (!chosen) {
      setError("请先选择版本");
      return;
    }
    void startPreview({
      operation,
      skills: [skillName],
      targets: [record.target],
      version: chosen.version,
      revision: chosen.revision,
    });
  }

  async function confirm() {
    if (!preview || !request) return;
    const select: string[] = [];
    const deselect: string[] = [];
    for (const item of preview.items) {
      if (!item.selectable) continue;
      const wanted = checked[item.id] ?? item.defaultSelected;
      if (wanted && !item.defaultSelected) select.push(item.id);
      if (!wanted && item.defaultSelected) deselect.push(item.id);
    }
    setConfirming(true);
    setError(null);
    setStaleMessage(null);
    try {
      const result = await api.confirmInstallVersions(
        request.operation,
        request.skills,
        request.targets,
        request.version,
        request.revision,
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

  function diffSummary(item: DistributionItem) {
    if (!item.diff) return null;
    return (
      <div className="install-versions-diff">
        差异：新增 {item.diff.added.length}，删除 {item.diff.removed.length}，修改 {item.diff.modified.length}
      </div>
    );
  }

  function itemRow(item: DistributionItem) {
    return (
      <div className="install-versions-item" key={item.id}>
        <div className="install-versions-item-head">
          <label className="install-versions-check" title={item.path}>
            <input
              checked={checked[item.id] ?? item.defaultSelected}
              disabled={!item.selectable || busy || preview?.executed}
              onChange={(event) => setChecked((current) => ({ ...current, [item.id]: event.target.checked }))}
              type="checkbox"
            />
            <span className="install-versions-action">{actionText(item.action)}</span>
          </label>
          <code className="install-versions-id">{item.id}</code>
          <span className={`badge ${statusClass(item.status)}`}>{statusText(item.status)}</span>
          {item.result && <span className={`badge ${resultClass(item.result)}`}>结果：{resultText(item.result)}</span>}
          {item.method && <span className="library-muted">{methodText(item.method)}</span>}
        </div>
        <div className="install-versions-cause">{item.cause}</div>
        {(item.fromRevision || item.revision) && (
          <div className="install-versions-revisions">
            {item.fromRevision && <span>从 <code>{shortRevision(item.fromRevision)}</code></span>}
            {item.fromRevision && item.revision && <span>→</span>}
            {item.revision && <span>到 <code>{shortRevision(item.revision)}</code></span>}
          </div>
        )}
        {diffSummary(item)}
        {item.reason && <div className="library-muted">{item.reason}</div>}
      </div>
    );
  }

  return (
    <section className="install-versions-panel">
      <div className="install-versions-header">
        <div className="card-title">固定版本、更新与回退</div>
        <button
          className="btn btn-secondary btn-sm"
          disabled={busy}
          onClick={() => void startPreview({ operation: "update", skills: [skillName], targets: [] })}
          type="button"
        >
          批量更新（本 Skill）
        </button>
      </div>
      {error && (
        <div className="library-error">
          {error}
          {staleMessage && request && (
            <button
              className="btn btn-secondary btn-sm install-versions-repreview"
              disabled={busy}
              onClick={() => void startPreview(request)}
              type="button"
            >
              重新预览
            </button>
          )}
        </div>
      )}
      {previewing && <div className="library-muted">预览中…</div>}

      <div className="install-versions-records">
        {records.map((record) => {
          const key = recordKey(record);
          const suggestion = suggestions.find((entry) => entry.target === record.target && entry.agentId === record.agentId);
          const options = versionOptions(record, variants);
          const chosenKey = selections[key] ?? "";
          return (
            <div className="install-versions-record" key={key}>
              <div className="install-versions-record-top">
                <span className="install-versions-target-name">{record.targetName}</span>
                <span>{record.variant} · {record.version}</span>
                <span className="library-muted">{record.mode === "pinned" ? "固定" : "跟随推荐"}</span>
                <button
                  className="btn btn-secondary btn-sm"
                  disabled={busy}
                  onClick={() => previewForRecord(record, record.mode === "pinned" ? "unpin" : "pin")}
                  type="button"
                >
                  {record.mode === "pinned" ? "取消固定" : "固定"}
                </button>
              </div>
              {suggestion && (
                <div className="install-versions-suggestion">
                  更新建议：{suggestion.fromVersion} → {suggestion.version}（{shortRevision(suggestion.revision)}）
                  {suggestion.status === "ready"
                    ? <span className="badge badge-success">可更新</span>
                    : <span className="badge badge-warning">被阻止：{suggestion.reason}</span>}
                </div>
              )}
              <div className="install-versions-version-controls">
                <select
                  className="library-install-select"
                  disabled={busy || options.length === 0}
                  onChange={(event) => setSelections((current) => ({ ...current, [key]: event.target.value }))}
                  value={chosenKey}
                >
                  <option value="">选择版本…</option>
                  {options.map((option) => (
                    <option key={option.key} value={option.key}>{option.label}</option>
                  ))}
                </select>
                <button
                  className="btn btn-secondary btn-sm"
                  disabled={busy || !chosenKey}
                  onClick={() => previewChosenVersion(record, "pin")}
                  type="button"
                >
                  固定到此版本
                </button>
                <button
                  className="btn btn-secondary btn-sm"
                  disabled={busy || !chosenKey}
                  onClick={() => previewChosenVersion(record, "rollback")}
                  type="button"
                >
                  回退到此版本
                </button>
              </div>
            </div>
          );
        })}
        {records.length === 0 && <div className="library-muted">此 Skill 还没有本机安装记录</div>}
      </div>

      {preview && (
        <div className="install-versions-preview">
          <div className="install-versions-toolbar">
            <span className="library-muted">
              {operationText(preview.operation)} · 预览编号 <code>{preview.previewId}</code>
            </span>
            {request && (
              <button
                className="btn btn-secondary btn-sm"
                disabled={busy}
                onClick={() => void startPreview(request)}
                type="button"
              >
                重新预览
              </button>
            )}
            <button
              className="btn btn-primary btn-sm"
              disabled={busy || preview.executed}
              onClick={() => void confirm()}
              type="button"
            >
              {confirming ? "确认中…" : "确认"}
            </button>
          </div>
          {preview.groups.map((group) => (
            <section className="install-versions-group" key={group.target}>
              <div className="install-versions-group-title" title={group.skillsPath}>{group.targetName}</div>
              {group.items.map((id) => {
                const item = itemById.get(id);
                return item ? itemRow(item) : null;
              })}
            </section>
          ))}
          {preview.summary && (
            <div className="install-versions-summary">
              汇总：成功 {preview.summary.succeeded}，跳过 {preview.summary.skipped}，失败 {preview.summary.failed}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
