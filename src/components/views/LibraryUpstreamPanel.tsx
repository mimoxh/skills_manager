import { useState } from "react";
import { api } from "../../api";
import type { UpstreamItem, UpstreamPreview } from "../../types";

function shortRevision(revision?: string | null): string {
  return revision ? revision.replace(/^sha256:/, "").slice(0, 12) : "未知";
}

function shortCommit(commit?: string | null): string {
  return commit ? commit.slice(0, 12) : "未知提交";
}

function statusBadge(item: UpstreamItem) {
  if (item.status === "updateAvailable") return <span className="badge badge-warning">可更新</span>;
  if (item.status === "upToDate") return <span className="badge badge-success">已最新</span>;
  if (item.status === "locallyModified") return <span className="badge badge-warning">本机已修改</span>;
  if (item.status === "failed") return <span className="badge library-upstream-badge-danger">失败</span>;
  return <span className="badge badge-muted">{item.status}</span>;
}

function resultLabel(status: string): string {
  if (status === "advanced") return "已推进推荐";
  if (status === "imported") return "已入库，待验证";
  if (status === "skipped") return "跳过";
  if (status === "failed") return "失败";
  return status;
}

function resultBadgeClass(status: string): string {
  if (status === "advanced" || status === "imported") return "badge-success";
  if (status === "failed") return "library-upstream-badge-danger";
  return "badge-muted";
}

function sourceText(item: UpstreamItem): string {
  if (!item.source) return "来源未知";
  const parts = [item.source.sourceUrl, item.source.relativePath ?? "."];
  const reference = item.source.ref ?? "默认分支";
  parts.push(`${reference} @ ${shortCommit(item.source.commit)}`);
  return parts.join(" · ");
}

function selectionDefaults(preview: UpstreamPreview): Record<string, boolean> {
  return Object.fromEntries(
    preview.items.filter((item) => item.selectable).map((item) => [item.id, item.defaultSelected]),
  );
}

export function LibraryUpstreamPanel({ onChanged }: { onChanged: () => Promise<void> | void }) {
  const [preview, setPreview] = useState<UpstreamPreview | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [checking, setChecking] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function checkUpstream() {
    setChecking(true);
    setError(null);
    try {
      const next = await api.previewLibraryUpstream([]);
      setPreview(next);
      setChecked(selectionDefaults(next));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setChecking(false);
    }
  }

  function toggleItem(item: UpstreamItem, value: boolean) {
    if (!item.selectable || preview?.executed) return;
    setChecked((current) => ({ ...current, [item.id]: value }));
  }

  const selectableItems = preview?.items.filter((item) => item.selectable) ?? [];
  const selectedCount = selectableItems.filter((item) => checked[item.id]).length;

  async function confirmSelected() {
    if (!preview || preview.executed) return;
    const select = selectableItems
      .filter((item) => checked[item.id] && !item.defaultSelected)
      .map((item) => item.id);
    const deselect = selectableItems
      .filter((item) => !checked[item.id] && item.defaultSelected)
      .map((item) => item.id);
    setConfirming(true);
    setError(null);
    try {
      const confirmed = await api.confirmLibraryUpstream(
        preview.skills,
        preview.previewId,
        select,
        deselect,
      );
      setPreview(confirmed);
      setChecked(selectionDefaults(confirmed));
      await onChanged();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setConfirming(false);
    }
  }

  const stalePreview = error?.includes("预览编号已失效") ?? false;

  return (
    <section className="library-upstream" aria-label="检查上游更新">
      <div className="library-upstream-controls">
        <button className="btn btn-primary" disabled={checking || confirming} onClick={() => void checkUpstream()} type="button">
          {checking ? "正在检查…" : preview ? "重新检查" : "检查上游更新"}
        </button>
        <span className="library-muted">只有点击检查时才会访问上游来源；确认前不会写入资源库或 Harness</span>
      </div>
      {error && (
        <div className="library-upstream-error">
          <div className="library-error">{error}</div>
          {stalePreview && (
            <button className="btn btn-secondary" disabled={checking} onClick={() => void checkUpstream()} type="button">
              重新检查
            </button>
          )}
        </div>
      )}
      {preview && (
        <div className="library-upstream-result">
          {!preview.items.length && <div className="library-empty">没有带 Git 来源的资源库 Skill</div>}
          <div className="library-upstream-items">
            {preview.items.map((item) => (
              <article className="library-upstream-item" key={item.id}>
                <label className="library-upstream-summary">
                  <input
                    checked={item.selectable ? !!checked[item.id] : false}
                    disabled={!item.selectable || preview.executed || confirming}
                    onChange={(event) => toggleItem(item, event.target.checked)}
                    type="checkbox"
                  />
                  <span className="library-upstream-id">{item.id}</span>
                  {statusBadge(item)}
                </label>
                <div className="library-upstream-source">{sourceText(item)}</div>
                {(item.current || item.upstream) && (
                  <div className="library-upstream-version">
                    推荐 {item.current?.version ?? "未知"} · {shortRevision(item.current?.revision)}
                    {" → "}
                    上游 {item.upstream?.version ?? "未知"} · {shortRevision(item.upstream?.revision)}
                    {item.upstream && ` · 提交 ${shortCommit(item.upstream.commit)}`}
                  </div>
                )}
                {item.upstream && (
                  <div className="library-upstream-diff-counts">
                    新增 {item.added.length} · 删除 {item.removed.length} · 修改 {item.modified.length}
                  </div>
                )}
                <div className="library-upstream-reason">{item.reason}</div>
                {item.result && (
                  <div className="library-upstream-item-result">
                    <span className={`badge ${resultBadgeClass(item.result.status)}`}>
                      {resultLabel(item.result.status)}
                    </span>
                    {item.result.reason && <span>{item.result.reason}</span>}
                  </div>
                )}
              </article>
            ))}
          </div>
          {!preview.executed && !!selectableItems.length && (
            <button
              className="btn btn-primary"
              disabled={confirming || checking || selectedCount === 0}
              onClick={() => void confirmSelected()}
              type="button"
            >
              {confirming ? "确认中…" : `确认所选（${selectedCount}）`}
            </button>
          )}
          {preview.summary && (
            <div className="library-upstream-summary">
              汇总：推进 {preview.summary.advanced} · 入库 {preview.summary.imported} · 跳过 {preview.summary.skipped} · 失败 {preview.summary.failed}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
