import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import { methodText } from "../../lib/utils";
import type {
  DistributionItem,
  DistributionPreview,
  LocalEditInstallEntry,
  LocalEditRevisionEntry,
  LocalEditsListing,
  RevisionDiff,
  RevisionRestorePreview,
} from "../../types";

function shortRevision(revision?: string | null): string {
  if (!revision) return "—";
  const hex = revision.replace(/^sha256:/, "");
  return hex.length > 12 ? `${hex.slice(0, 12)}…` : hex;
}

function DiffBlock({ diff, title }: { diff?: RevisionDiff; title: string }) {
  if (!diff) return null;
  const groups = [
    ["+", "新增到资源库结果", diff.added],
    ["−", "本机独有/将被移除", diff.removed],
    ["~", "内容不同", diff.modified],
  ] as const;
  return (
    <details className="local-edits-diff">
      <summary>
        {title}：+ {diff.added.length} / − {diff.removed.length} / ~ {diff.modified.length}
      </summary>
      <div className="local-edits-diff-lists">
        {groups.map(([mark, label, files]) => files.length > 0 && (
          <div className="local-edits-diff-group" key={mark}>
            <span className="local-edits-diff-label">{mark} {label}</span>
            {files.map((file) => <code key={`${mark}-${file}`}>{file}</code>)}
          </div>
        ))}
      </div>
    </details>
  );
}

function stateClass(state: string): string {
  if (state === "kept") return "badge-muted";
  if (state === "missing") return "badge-warning";
  return "badge-warning";
}

function sourceText(source?: { kind: string; id?: string; path?: string }): string {
  if (!source) return "没有可靠来源";
  if (source.kind === "install") return `本机完整 copy 安装 ${source.id ?? ""}`;
  if (source.kind === "remote") return "同步的远端";
  return source.kind;
}

function actionResult(item?: DistributionItem): string | null {
  if (!item?.result) return null;
  if (item.result === "succeeded") return "成功";
  if (item.result === "failed") return "失败";
  return "跳过";
}

export function LocalEditsPanel() {
  const [listing, setListing] = useState<LocalEditsListing | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [messages, setMessages] = useState<Record<string, string>>({});
  const [replacePreviews, setReplacePreviews] = useState<Record<string, DistributionPreview>>({});
  const [replaceChoices, setReplaceChoices] = useState<Record<string, string>>({});
  const [replaceStale, setReplaceStale] = useState<Record<string, boolean>>({});
  const [restorePreviews, setRestorePreviews] = useState<Record<string, RevisionRestorePreview>>({});
  const [restoreStale, setRestoreStale] = useState<Record<string, boolean>>({});

  const reload = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setListing(await api.listLocalEdits());
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  function setMessage(key: string, text: string) {
    setMessages((current) => ({ ...current, [key]: text }));
  }

  async function runMutation(key: string, action: () => Promise<void>) {
    setBusyKey(key);
    setError(null);
    try {
      await action();
      await reload();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusyKey(null);
    }
  }

  async function keepInstall(install: LocalEditInstallEntry) {
    await runMutation(`keep-${install.id}`, async () => {
      await api.keepLocalEdit(install.skill, install.target);
      setMessage(install.id, "已转为本机自管；之后可用替换恢复资源库跟踪");
    });
  }

  async function saveInstall(install: LocalEditInstallEntry) {
    await runMutation(`save-${install.id}`, async () => {
      const outcome = await api.saveLocalEdit(install.skill, install.target);
      setMessage(
        install.id,
        `已存回草稿 ${outcome.draft.id}；请到草稿面板完成 draft-verify / draft-promote`,
      );
    });
  }

  async function previewReplace(install: LocalEditInstallEntry) {
    const key = install.id;
    setBusyKey(`replace-preview-${key}`);
    setError(null);
    setReplaceStale((current) => ({ ...current, [key]: false }));
    try {
      const preview = await api.previewDistribution(install.skill, [], [], {}, [install.target]);
      setReplacePreviews((current) => ({ ...current, [key]: preview }));
      setReplaceChoices((current) => {
        const next = { ...current };
        delete next[key];
        return next;
      });
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusyKey(null);
    }
  }

  async function confirmReplace(install: LocalEditInstallEntry) {
    const key = install.id;
    const preview = replacePreviews[key];
    if (!preview) return;
    const replaceId = `${install.skill}@${install.target}`;
    const conflict = preview.conflicts.find((entry) => entry.items.includes(replaceId));
    const selected = conflict ? replaceChoices[key] : replaceId;
    if (!selected) return;
    setBusyKey(`replace-confirm-${key}`);
    setError(null);
    try {
      const result = await api.confirmDistribution(
        install.skill,
        [],
        [],
        {},
        preview.previewId,
        [selected],
        [],
        [install.target],
      );
      setReplacePreviews((current) => ({ ...current, [key]: result }));
      const item = result.items.find((entry) => entry.id === selected);
      const backup = item?.backup?.path ? `；备份在 ${item.backup.path}` : "";
      setMessage(key, `替换结果：${actionResult(item) ?? item?.status ?? "已执行"}${backup}`);
      await reload();
    } catch (cause) {
      const message = String(cause);
      setError(message);
      if (message.includes("预览编号已失效")) {
        setReplaceStale((current) => ({ ...current, [key]: true }));
      }
    } finally {
      setBusyKey(null);
    }
  }

  async function importRevision(entry: LocalEditRevisionEntry) {
    await runMutation(`import-${entry.revision}`, async () => {
      const outcome = await api.importModifiedRevision(entry.revision);
      setMessage(
        entry.revision,
        `已导入草稿 ${outcome.draft.id}；请到草稿面板完成验证与晋升`,
      );
    });
  }

  async function previewRestore(entry: LocalEditRevisionEntry) {
    const key = entry.revision;
    setBusyKey(`restore-preview-${key}`);
    setError(null);
    setRestoreStale((current) => ({ ...current, [key]: false }));
    try {
      const preview = await api.previewRevisionRestore(entry.revision);
      setRestorePreviews((current) => ({ ...current, [key]: preview }));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusyKey(null);
    }
  }

  async function confirmRestore(entry: LocalEditRevisionEntry) {
    const key = entry.revision;
    const preview = restorePreviews[key];
    if (!preview) return;
    setBusyKey(`restore-confirm-${key}`);
    setError(null);
    try {
      const result = await api.confirmRevisionRestore(entry.revision, preview.previewId);
      setRestorePreviews((current) => ({ ...current, [key]: result }));
      setMessage(
        key,
        `已恢复原状${result.backup?.path ? `；修改前内容已备份到 ${result.backup.path}` : ""}`,
      );
      await reload();
    } catch (cause) {
      const message = String(cause);
      setError(message);
      if (message.includes("预览编号已失效")) {
        setRestoreStale((current) => ({ ...current, [key]: true }));
      }
    } finally {
      setBusyKey(null);
    }
  }

  function replaceBlock(install: LocalEditInstallEntry) {
    const key = install.id;
    const preview = replacePreviews[key];
    if (!preview) return null;
    const replaceId = `${install.skill}@${install.target}`;
    const localId = `${replaceId}#local`;
    const replaceItem = preview.items.find((item) => item.id === replaceId);
    const localItem = preview.items.find((item) => item.id === localId);
    const conflict = preview.conflicts.find((entry) => entry.items.includes(replaceId));
    const selected = conflict ? replaceChoices[key] : replaceId;
    const selectedItem = preview.items.find((item) => item.id === selected);
    const waitingChoice = Boolean(conflict && !selected);
    return (
      <div className="local-edits-replace-preview">
        <div className="local-edits-section-title">替换预览 <code>{preview.previewId}</code></div>
        <div className="library-muted">差异方向：本机内容 → 资源库修订；替换前会备份本机内容到 <code>data/local-edits/backups</code></div>
        {replaceItem && (
          <>
            <div className="local-edits-row-line">
              <span className="badge badge-muted">{replaceItem.status}</span>
              <span>资源库修订 <code>{shortRevision(replaceItem.revision)}</code></span>
            </div>
            <DiffBlock diff={replaceItem.diff} title="本机到资源库差异" />
            {replaceItem.reason && <div className="library-muted">{replaceItem.reason}</div>}
          </>
        )}
        {conflict && (
          <div className="local-edits-choice" role="radiogroup" aria-label="本机修改冲突选择">
            <label>
              <input
                checked={selected === replaceId}
                disabled={busyKey != null || preview.executed || replaceItem?.status !== "ready"}
                onChange={() => setReplaceChoices((current) => ({ ...current, [key]: replaceId }))}
                type="radio"
              />
              用资源库内容替换
            </label>
            <label>
              <input
                checked={selected === localId}
                disabled={busyKey != null || preview.executed || !localItem}
                onChange={() => setReplaceChoices((current) => ({ ...current, [key]: localId }))}
                type="radio"
              />
              保留本机内容
            </label>
          </div>
        )}
        {waitingChoice && <div className="library-muted">必须选择一个来源后才能确认</div>}
        {selectedItem?.backup?.path && <div className="library-muted">备份路径：<code>{selectedItem.backup.path}</code></div>}
        <div className="local-edits-actions">
          <button
            className="btn btn-primary btn-sm"
            disabled={busyKey != null || preview.executed || waitingChoice || !replaceItem}
            onClick={() => void confirmReplace(install)}
            type="button"
          >
            {busyKey === `replace-confirm-${key}` ? "确认中…" : "确认选择"}
          </button>
          <button
            className="btn btn-secondary btn-sm"
            disabled={busyKey != null}
            onClick={() => void previewReplace(install)}
            type="button"
          >
            重新预览
          </button>
        </div>
        {replaceStale[key] && <div className="library-muted">预览已过期，请重新预览</div>}
      </div>
    );
  }

  function installRow(install: LocalEditInstallEntry) {
    const key = install.id;
    return (
      <article className="local-edits-card" key={key}>
        <div className="local-edits-card-head">
          <span className={`badge ${stateClass(install.state)}`}>{install.label}</span>
          <strong>{install.skill}</strong>
          <span>{install.targetName}</span>
          <span className="library-muted">{methodText(install.method)}</span>
          {install.revision && <code>{shortRevision(install.revision)}</code>}
        </div>
        <div className="local-edits-path" title={install.path}>{install.path}</div>
        <div className="library-muted">{install.reason}</div>
        <DiffBlock diff={install.diff} title="文件差异" />
        {install.savedDrafts.length > 0 && (
          <div className="library-muted">已存回草稿：{install.savedDrafts.map((id) => <code key={id}>{id}</code>)}</div>
        )}
        {messages[key] && <div className="local-edits-message">{messages[key]}</div>}
        <div className="local-edits-actions">
          {install.options.includes("keep") && (
            <button
              className="btn btn-secondary btn-sm"
              disabled={busyKey != null}
              onClick={() => void keepInstall(install)}
              type="button"
            >
              保留
            </button>
          )}
          {install.options.includes("save") && (
            <button
              className="btn btn-secondary btn-sm"
              disabled={busyKey != null}
              onClick={() => void saveInstall(install)}
              type="button"
            >
              存回
            </button>
          )}
          {install.options.includes("replace") && (
            <button
              className="btn btn-secondary btn-sm"
              disabled={busyKey != null}
              onClick={() => void previewReplace(install)}
              type="button"
            >
              替换…
            </button>
          )}
        </div>
        {replaceBlock(install)}
      </article>
    );
  }

  function revisionRow(entry: LocalEditRevisionEntry) {
    const key = entry.revision;
    const preview = restorePreviews[key];
    return (
      <article className="local-edits-card" key={key}>
        <div className="local-edits-card-head">
          <span className="badge badge-warning">资源库内容被直接修改</span>
          <strong>{entry.skill}</strong>
          <span>{entry.variant} · {entry.version}</span>
          <code>{shortRevision(entry.revision)}</code>
        </div>
        <DiffBlock diff={entry.diff} title="修订差异" />
        <div className="library-muted">受影响安装：{entry.affectedInstalls.join("、") || "无"}</div>
        <div className="library-muted">
          恢复来源：{entry.restoreSources.length ? entry.restoreSources.map(sourceText).join("；") : "无"}
        </div>
        {entry.importedDrafts.length > 0 && (
          <div className="library-muted">已导入草稿：{entry.importedDrafts.map((id) => <code key={id}>{id}</code>)}</div>
        )}
        {!entry.restorable && <div className="library-muted">{entry.reason}</div>}
        {messages[key] && <div className="local-edits-message">{messages[key]}</div>}
        <div className="local-edits-actions">
          {entry.options.includes("import") && (
            <button
              className="btn btn-secondary btn-sm"
              disabled={busyKey != null}
              onClick={() => void importRevision(entry)}
              type="button"
            >
              导入为新修订
            </button>
          )}
          {entry.options.includes("restore") && entry.restorable && (
            <button
              className="btn btn-secondary btn-sm"
              disabled={busyKey != null}
              onClick={() => void previewRestore(entry)}
              type="button"
            >
              恢复原状…
            </button>
          )}
        </div>
        {preview && (
          <div className="local-edits-restore-preview">
            <div className="local-edits-section-title">恢复预览 <code>{preview.previewId}</code></div>
            <div className="library-muted">来源：{sourceText(preview.source)}</div>
            <div className="library-muted">
              受影响 Harness：{preview.affected.map((item) => `${item.targetName}（${item.path}）`).join("；") || "无"}
            </div>
            <div className="library-muted">恢复前会把当前被修改内容备份到 <code>{preview.backupRoot}</code></div>
            {!preview.restorable && <div className="library-muted">{preview.reason}</div>}
            {preview.backup?.path && <div className="library-muted">备份路径：<code>{preview.backup.path}</code></div>}
            <div className="local-edits-actions">
              <button
                className="btn btn-primary btn-sm"
                disabled={busyKey != null || preview.executed || !preview.restorable}
                onClick={() => void confirmRestore(entry)}
                type="button"
              >
                {busyKey === `restore-confirm-${key}` ? "恢复中…" : "确认恢复"}
              </button>
              <button
                className="btn btn-secondary btn-sm"
                disabled={busyKey != null}
                onClick={() => void previewRestore(entry)}
                type="button"
              >
                重新预览
              </button>
            </div>
            {restoreStale[key] && <div className="library-muted">预览已过期，请重新预览</div>}
          </div>
        )}
      </article>
    );
  }

  return (
    <div className="local-edits-panel">
      <div className="harness-links-note">
        这里只处理被暂停的本机修改与资源库直改；未受影响的其他 Skill 和 Harness 会继续正常分发。链接安装在 Harness 中编辑会直接改到资源库修订。
      </div>
      {error && <div className="library-error">{error}</div>}
      {loading && <div className="library-muted">读取本机修改…</div>}
      <section className="local-edits-section">
        <div className="local-edits-section-title">安装目录</div>
        {(listing?.installs ?? []).map(installRow)}
        {!loading && (listing?.installs.length ?? 0) === 0 && <div className="library-muted">没有本机修改或自管安装</div>}
      </section>
      <section className="local-edits-section">
        <div className="local-edits-section-title">资源库修订</div>
        {(listing?.revisions ?? []).map(revisionRow)}
        {!loading && (listing?.revisions.length ?? 0) === 0 && <div className="library-muted">没有被直接修改的资源库修订</div>}
      </section>
      <section className="local-edits-section">
        <div className="local-edits-section-title">备份</div>
        {(listing?.backups ?? []).map((backup) => (
          <div className="local-edits-backup" key={backup.id}>
            <div className="local-edits-row-line">
              <code>{backup.id}</code>
              <span className="badge badge-muted">{backup.kind}</span>
              <span>{backup.skill}{backup.target ? `@${backup.target}` : ""}{backup.revision ? ` · ${shortRevision(backup.revision)}` : ""}</span>
              <span className="library-muted">{backup.createdAt}</span>
            </div>
            <div className="local-edits-path">{backup.path}</div>
          </div>
        ))}
        {!loading && (listing?.backups.length ?? 0) === 0 && <div className="library-muted">还没有备份</div>}
      </section>
    </div>
  );
}
