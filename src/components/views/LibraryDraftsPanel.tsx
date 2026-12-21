import { forwardRef, useEffect, useImperativeHandle, useMemo, useState } from "react";
import { api } from "../../api";
import { formatTime } from "../../lib/utils";
import { verificationTargetOptions } from "../../lib/verificationTargets";
import type {
  AgentProfile,
  DraftListItem,
  DraftListOutcome,
  DraftShow,
  LibraryVerificationOutcome,
} from "../../types";

export interface LibraryDraftsHandle {
  refreshAndSelect: (id: string) => Promise<void>;
}

function statusBadge(status: string) {
  if (status === "passed") return <span className="badge badge-success">通过</span>;
  if (status === "failed") return <span className="badge badge-warning">未通过</span>;
  if (status === "pending") return <span className="badge badge-muted">待人工验收</span>;
  return <span className="badge badge-muted">未验证</span>;
}

function defaultVariant(detail: DraftShow): string {
  return detail.source.kind === "revision" ? detail.source.variant : "general";
}

function defaultSkill(detail: DraftShow): string {
  return detail.source.kind === "revision" ? detail.source.skill : detail.name;
}

export const LibraryDraftsPanel = forwardRef<
  LibraryDraftsHandle,
  {
    customAgents: AgentProfile[];
    onLibraryChanged: () => Promise<void> | void;
  }
>(function LibraryDraftsPanel({ customAgents, onLibraryChanged }, ref) {
  const [outcome, setOutcome] = useState<DraftListOutcome | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<DraftShow | null>(null);
  const [loading, setLoading] = useState(false);
  const [detailLoading, setDetailLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [verifyError, setVerifyError] = useState<string | null>(null);
  const [verifyOutcome, setVerifyOutcome] = useState<LibraryVerificationOutcome | null>(null);
  const [target, setTarget] = useState("codex");
  const [note, setNote] = useState("");
  const [runningVerification, setRunningVerification] = useState(false);
  const [skillInput, setSkillInput] = useState("");
  const [variantInput, setVariantInput] = useState("general");
  const [selectedTargets, setSelectedTargets] = useState<string[]>([]);
  const [promoting, setPromoting] = useState(false);
  const [promoteError, setPromoteError] = useState<string | null>(null);
  const [promoteMessage, setPromoteMessage] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);

  const targetOptions = useMemo(() => verificationTargetOptions(customAgents), [customAgents]);

  async function loadDetail(id: string) {
    setDetailLoading(true);
    try {
      const draft = await api.getDraft(id);
      setDetail(draft);
    } catch (cause) {
      setError(String(cause));
      setDetail(null);
    } finally {
      setDetailLoading(false);
    }
  }

  async function refreshDrafts(preferredId?: string) {
    setLoading(true);
    setError(null);
    try {
      const list = await api.listDrafts();
      setOutcome(list);
      const id = preferredId ?? selectedId ?? undefined;
      if (id && list.drafts.some((draft) => draft.id === id)) {
        setSelectedId(id);
        await loadDetail(id);
      } else {
        setSelectedId(null);
        setDetail(null);
      }
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }

  useImperativeHandle(ref, () => ({
    refreshAndSelect: async (id: string) => {
      await refreshDrafts(id);
    },
  }));

  useEffect(() => {
    void refreshDrafts();
    // 只在面板挂载时读取一次草稿列表。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!detail) return;
    setSkillInput("");
    setVariantInput(defaultVariant(detail));
    setSelectedTargets([]);
    setVerifyOutcome(null);
    setVerifyError(null);
    setPromoteError(null);
    setPromoteMessage(null);
    setNote("");
  }, [detail?.id]);

  function selectDraft(draft: DraftListItem) {
    setSelectedId(draft.id);
    void loadDetail(draft.id);
  }

  async function importFolder() {
    if (!("__TAURI_INTERNALS__" in window)) {
      setError("文件夹选择仅在桌面应用中可用");
      return;
    }
    setImporting(true);
    setError(null);
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({ directory: true, multiple: false });
      if (typeof selected !== "string") return;
      const draft = await api.importDraft(selected);
      await refreshDrafts(draft.id);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setImporting(false);
    }
  }

  async function runVerification(manualResult?: "passed" | "failed", verificationTarget = target) {
    if (!detail) return;
    setRunningVerification(true);
    setVerifyError(null);
    try {
      const result = await api.verifyDraft(
        detail.id,
        verificationTarget,
        manualResult,
        manualResult && note.trim() ? note.trim() : undefined,
      );
      setVerifyOutcome(result);
      await refreshDrafts(detail.id);
    } catch (cause) {
      setVerifyError(String(cause));
    } finally {
      setRunningVerification(false);
    }
  }

  function toggleTarget(value: string) {
    setSelectedTargets((current) => current.includes(value)
      ? current.filter((targetValue) => targetValue !== value)
      : [...current, value]);
  }

  async function promote() {
    if (!detail) return;
    setPromoting(true);
    setPromoteError(null);
    setPromoteMessage(null);
    try {
      const variant = variantInput.trim() || undefined;
      const result = await api.promoteDraft(
        detail.id,
        skillInput.trim() || undefined,
        variant,
        effectiveVariant === "general" ? [] : selectedTargets,
      );
      setPromoteMessage(`已入库 ${result.skill} / ${result.variant} / ${result.version}`);
      await refreshDrafts(detail.id);
      await onLibraryChanged();
    } catch (cause) {
      setPromoteError(String(cause));
    } finally {
      setPromoting(false);
    }
  }

  const effectiveVariant = detail ? (variantInput.trim() || defaultVariant(detail)) : "general";
  const showTargets = detail != null && effectiveVariant !== "general";
  const drafts = outcome?.drafts ?? [];

  return (
    <section className="library-drafts-panel" aria-label="草稿">
      <div className="library-drafts-header">
        <div>
          <div className="card-title">草稿</div>
          <div className="card-desc">本地临时编辑副本，验证通过后可入库</div>
        </div>
        <div className="library-drafts-header-actions">
          {loading && <span className="library-muted">刷新中…</span>}
          <button className="btn btn-secondary btn-sm" disabled={importing} onClick={() => void importFolder()} type="button">
            {importing ? "导入中…" : "导入文件夹为草稿"}
          </button>
        </div>
      </div>
      {!!outcome?.notices.length || !!outcome?.cleaned.length ? (
        <div className="library-draft-notices">
          {outcome?.notices.map((notice) => (
            <div className="library-draft-notice" key={`notice-${notice.id}`}>{notice.message}</div>
          ))}
          {outcome?.cleaned.map((cleaned) => (
            <div className="library-draft-notice" key={`cleaned-${cleaned.id}`}>
              已清理过期草稿 {cleaned.id}（{cleaned.name}）
            </div>
          ))}
        </div>
      ) : null}
      {error && <div className="library-error">{error}</div>}
      <div className="library-drafts-body">
        <div className="library-drafts-list" aria-label="草稿列表">
          {drafts.map((draft) => (
            <button
              className={`library-draft-row${selectedId === draft.id ? " selected" : ""}`}
              key={draft.id}
              onClick={() => selectDraft(draft)}
              type="button"
            >
              <span className="library-draft-row-main">
                <span className="library-draft-name">{draft.name}</span>
                <span className="library-muted">{draft.id}</span>
              </span>
              <span className="library-draft-row-meta">
                过期 {formatTime(draft.expiresAt)}
                {draft.passedTargets.length > 0 && ` · 已通过 ${draft.passedTargets.join("、")}`}
              </span>
            </button>
          ))}
          {!drafts.length && <div className="library-empty">还没有草稿</div>}
        </div>
        <div className="library-draft-detail" aria-label="草稿详情">
          {!detail && !detailLoading && <div className="library-empty">选择一个草稿查看详情</div>}
          {detailLoading && <div className="library-empty">加载草稿中…</div>}
          {detail && !detailLoading && (
            <>
              <div className="library-draft-title">
                <span>{detail.name}</span>
                <span className="library-muted">{detail.id}</span>
              </div>
              <div className="library-draft-path">{detail.path}</div>
              <div className="library-muted">在此目录中编辑草稿内容，修改后需重新验证</div>

              <div className="library-draft-section-title">文件</div>
              <div className="library-draft-files">
                {detail.files.map((file) => (
                  <div className="library-draft-file" key={file.path}>
                    <span>{file.path}</span>
                    <span className="library-muted">{file.size} 字节</span>
                  </div>
                ))}
              </div>

              <div className="library-draft-section-title">验证</div>
              {detail.verifications.map((verification) => (
                <div className="library-draft-verification" key={`${verification.target}-${verification.recordedAt}`}>
                  <div className="library-verification-line">
                    {statusBadge(verification.status)}
                    <span>{verification.targetName}</span>
                    <span className="library-muted">{verification.target}</span>
                    <span className="badge badge-muted">{verification.method === "manual" ? "人工" : "自动"}</span>
                    {verification.stale && <span className="badge badge-warning">内容已变化，需重新验证</span>}
                  </div>
                  {verification.load.reason && <div className="library-muted">{verification.load.reason}</div>}
                  {verification.note && <div className="library-muted">备注:{verification.note}</div>}
                </div>
              ))}
              {!detail.verifications.length && <div className="library-muted">还没有验证记录</div>}
              <div className="library-verification-controls">
                <select
                  aria-label="草稿验证目标"
                  className="library-verification-select"
                  disabled={runningVerification}
                  onChange={(event) => setTarget(event.target.value)}
                  value={target}
                >
                  {targetOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
                </select>
                <button
                  className="btn btn-secondary btn-sm"
                  disabled={runningVerification}
                  onClick={() => void runVerification()}
                  type="button"
                >
                  {runningVerification ? "验证中…" : "发起验证"}
                </button>
              </div>
              {verifyError && <div className="library-error">{verifyError}</div>}
              {verifyOutcome && (
                <div className="library-verification-outcome">
                  <div className="library-verification-line">
                    <span className="library-muted">本次结果</span>
                    {statusBadge(verifyOutcome.status)}
                    <span>{verifyOutcome.targetName}</span>
                    {verifyOutcome.recorded && <span className="badge badge-muted">已记录</span>}
                  </div>
                  {verifyOutcome.status === "pending" && verifyOutcome.steps && (
                    <div className="library-verification-manual">
                      <ol className="library-verification-steps">
                        {verifyOutcome.steps.map((step) => <li key={step}>{step}</li>)}
                      </ol>
                      <input
                        aria-label="草稿人工验证备注"
                        className="library-verification-note"
                        disabled={runningVerification}
                        onChange={(event) => setNote(event.target.value)}
                        placeholder="备注（可选）"
                        type="text"
                        value={note}
                      />
                      <div className="library-verification-controls">
                        <button
                          className="btn btn-secondary btn-sm"
                          disabled={runningVerification}
                          onClick={() => void runVerification("passed", verifyOutcome.target)}
                          type="button"
                        >
                          记录通过
                        </button>
                        <button
                          className="btn btn-secondary btn-sm"
                          disabled={runningVerification}
                          onClick={() => void runVerification("failed", verifyOutcome.target)}
                          type="button"
                        >
                          记录未通过
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              )}

              <div className="library-draft-section-title">入库</div>
              <div className="library-draft-promote-form">
                <input
                  aria-label="入库 Skill 名称"
                  className="library-draft-input"
                  disabled={promoting}
                  onChange={(event) => setSkillInput(event.target.value)}
                  placeholder={defaultSkill(detail)}
                  type="text"
                  value={skillInput}
                />
                <input
                  aria-label="入库变体名称"
                  className="library-draft-input"
                  disabled={promoting}
                  onChange={(event) => setVariantInput(event.target.value)}
                  placeholder={defaultVariant(detail)}
                  type="text"
                  value={variantInput}
                />
                {showTargets && (
                  <div className="library-draft-targets">
                    {targetOptions.map((option) => (
                      <label className="library-draft-target" key={option.value}>
                        <input
                          checked={selectedTargets.includes(option.value)}
                          disabled={promoting}
                          onChange={() => toggleTarget(option.value)}
                          type="checkbox"
                        />
                        <span>{option.label}</span>
                      </label>
                    ))}
                  </div>
                )}
                <button
                  className="btn btn-primary btn-sm"
                  disabled={!detail.promotable || promoting}
                  onClick={() => void promote()}
                  type="button"
                >
                  {promoting ? "入库中…" : "入库"}
                </button>
                {!detail.promotable && (
                  <div className="library-draft-blockers">
                    不能入库：
                    <ul>
                      {detail.blockers.map((blocker) => <li key={blocker}>{blocker}</li>)}
                    </ul>
                  </div>
                )}
                {promoteError && <div className="library-error">{promoteError}</div>}
                {promoteMessage && <div className="library-muted">{promoteMessage}</div>}
              </div>
            </>
          )}
        </div>
      </div>
    </section>
  );
});
