import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type { AiClassifyReviewEntry, AiClassifyReviewListing } from "../../types";

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

function kindLabel(kind: string): string {
  if (kind === "newCategory") return "提议新分类";
  if (kind === "lowConfidence") return "把握不足";
  if (kind === "failed") return "调用失败";
  return kind;
}

function confidenceLabel(value: number | null): string {
  return value === null ? "—" : value.toFixed(2);
}

/** AI 自动分类待审面板（#21）：批准、忽略或对单个 Skill 重新分类。 */
export function AiClassifyReviewPanel({ onLibraryChanged }: { onLibraryChanged: () => Promise<void> | void }) {
  const [listing, setListing] = useState<AiClassifyReviewListing | null>(null);
  const [busySkill, setBusySkill] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);

  const reload = useCallback(async () => {
    const next = await api.listAiClassifyReviews();
    setListing(next);
  }, []);

  useEffect(() => {
    let cancelled = false;
    api.listAiClassifyReviews()
      .then((next) => {
        if (!cancelled) {
          setListing(next);
          setError(null);
        }
      })
      .catch((cause) => {
        if (!cancelled) setError(errorText(cause));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function run(skill: string, action: () => Promise<unknown>, done: string) {
    setBusySkill(skill);
    setError(null);
    setMessage(null);
    try {
      await action();
      await reload();
      await onLibraryChanged();
      setMessage(done);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusySkill(null);
    }
  }

  function approve(item: AiClassifyReviewEntry) {
    void run(item.skill, () => api.approveAiClassifyReview(item.skill), `已批准 ${item.skill} 的 AI 分类并锁定`);
  }

  function dismiss(item: AiClassifyReviewEntry) {
    void run(item.skill, () => api.dismissAiClassifyReview(item.skill), `已忽略 ${item.skill} 的待审项`);
  }

  function reclassify(item: AiClassifyReviewEntry) {
    void run(item.skill, () => api.runAiClassify([item.skill]), `已重新分类 ${item.skill}`);
  }

  const items = listing?.items ?? [];

  return (
    <div className="ai-classify-review-panel">
      <div className="ai-classify-review-header">
        <div>
          <div className="card-title">AI 待审</div>
          <div className="card-desc">批准会写入手动分类并锁定；忽略后该 Skill 仍待分类。</div>
        </div>
        <button className="btn btn-secondary" disabled={loading} onClick={() => void reload()} type="button">
          刷新
        </button>
      </div>
      {loading && <div className="library-muted">正在读取待审项…</div>}
      {!loading && items.length === 0 && <div className="library-muted">暂无 AI 待审项。</div>}
      {items.map((item) => (
        <div className="ai-classify-review-item" key={item.skill}>
          <div className="ai-classify-review-title">
            <strong>{item.skill}</strong>
            <span className="badge badge-muted">{kindLabel(item.kind)}</span>
            <span className="library-muted">把握度 {confidenceLabel(item.confidence)}</span>
          </div>
          <div className="ai-classify-review-detail">建议分类：{item.suggestedCategories.join("、") || "—"}</div>
          <div className="ai-classify-review-detail">提议的新分类：{item.proposedCategories.join("、") || "—"}</div>
          <div className="ai-classify-review-detail">原因：{item.reason}</div>
          <div className="ai-classify-review-actions">
            {item.kind !== "failed" && (
              <button className="btn btn-primary" disabled={busySkill !== null} onClick={() => approve(item)} type="button">
                批准
              </button>
            )}
            <button className="btn btn-secondary" disabled={busySkill !== null} onClick={() => dismiss(item)} type="button">
              忽略
            </button>
            <button className="btn btn-secondary" disabled={busySkill !== null} onClick={() => reclassify(item)} type="button">
              {busySkill === item.skill ? "处理中…" : "重新分类"}
            </button>
          </div>
        </div>
      ))}
      {message && <div className="ai-classify-message">{message}</div>}
      {error && <div className="ai-classify-error">{error}</div>}
    </div>
  );
}
