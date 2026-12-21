import { useEffect, useRef, useState } from "react";
import { api } from "../../api";
import { formatTime } from "../../lib/utils";
import type {
  LibrarySyncConfigInput,
  LibrarySyncConnectionReport,
  LibrarySyncReport,
  LibrarySyncStatusView,
} from "../../types";

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

function inputFromStatus(status: LibrarySyncStatusView | null): LibrarySyncConfigInput {
  return {
    endpoint: status?.endpoint ?? "",
    bucket: status?.bucket ?? "",
    region: status?.region || "us-east-1",
    encrypt: status?.encrypt ?? false,
    intervalMinutes: status?.intervalMinutes ?? 15,
  };
}

function checkLabel(status: string): string {
  if (status === "ok") return "正常";
  if (status === "failed") return "失败";
  return "跳过";
}

function shortRevision(revision: string): string {
  const hex = revision.startsWith("sha256:") ? revision.slice(7) : revision;
  return hex.length > 12 ? `${hex.slice(0, 12)}…` : hex;
}

function metadataReasonLabel(reason?: string): string {
  if (reason === "missingRevision") return "所指修订本机尚未就绪，待补齐后自动应用";
  if (reason === "missingSkill" || reason === "missingVariant") return "本机尚无该 Skill/变体";
  return reason ?? "";
}

/** 新版 S3 同步设置卡片（#26）：配置、连接测试、手动同步与敏感内容确认。 */
export function LibrarySyncPanel() {
  const [status, setStatus] = useState<LibrarySyncStatusView | null>(null);
  const [form, setForm] = useState<LibrarySyncConfigInput>(() => inputFromStatus(null));
  const [accessKeyId, setAccessKeyId] = useState("");
  const [secretAccessKey, setSecretAccessKey] = useState("");
  const [password, setPassword] = useState("");
  const [dirty, setDirtyState] = useState(false);
  const dirtyRef = useRef(false);
  const setDirty = (value: boolean) => {
    dirtyRef.current = value;
    setDirtyState(value);
  };
  const [busy, setBusy] = useState<"load" | "save" | "test" | "sync" | "decide" | null>("load");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionMessage, setActionMessage] = useState<string | null>(null);
  const [connectionReport, setConnectionReport] = useState<LibrarySyncConnectionReport | null>(null);
  const [syncReport, setSyncReport] = useState<LibrarySyncReport | null>(null);

  async function reloadStatus() {
    const next = await api.getLibrarySyncStatus();
    setStatus(next);
    if (!dirty) {
      setForm(inputFromStatus(next));
    }
  }

  useEffect(() => {
    let cancelled = false;
    const load = () => {
      api.getLibrarySyncStatus()
        .then((next) => {
          if (cancelled) return;
          setStatus(next);
          setForm((current) => (dirtyRef.current ? current : inputFromStatus(next)));
          setLoadError(null);
        })
        .catch((error) => {
          if (!cancelled) setLoadError(errorText(error));
        })
        .finally(() => {
          if (!cancelled) setBusy(null);
        });
    };
    load();
    const timer = window.setInterval(load, 15_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  function updateForm<K extends keyof LibrarySyncConfigInput>(key: K, value: LibrarySyncConfigInput[K]) {
    setForm((current) => ({ ...current, [key]: value }));
    setDirty(true);
    setActionMessage(null);
  }

  function inputWithSecrets(): LibrarySyncConfigInput {
    return {
      ...form,
      accessKeyId,
      secretAccessKey,
      password,
    };
  }

  async function runAction(kind: "save" | "test" | "sync", action: () => Promise<void>) {
    setBusy(kind);
    setActionError(null);
    setActionMessage(null);
    try {
      await action();
    } catch (error) {
      setActionError(errorText(error));
    } finally {
      setBusy(null);
    }
  }

  async function handleSave() {
    await runAction("save", async () => {
      await api.saveLibrarySyncConfig(inputWithSecrets());
      setAccessKeyId("");
      setSecretAccessKey("");
      setPassword("");
      setDirty(false);
      setActionMessage("配置已保存");
      await reloadStatus();
    });
  }

  async function handleTest() {
    await runAction("test", async () => {
      const report = await api.testLibrarySyncConnection(inputWithSecrets());
      setConnectionReport(report);
    });
  }

  async function handleSync() {
    await runAction("sync", async () => {
      try {
        setSyncReport(await api.runLibrarySync());
      } finally {
        // 失败时也要立刻看到原因与待补传数量
        await reloadStatus();
      }
    });
  }

  async function handleDecision(revision: string, decision: "exclude" | "notSensitive") {
    setBusy("decide");
    setActionError(null);
    try {
      await api.decideLibrarySyncRevision(revision, decision);
      await reloadStatus();
      setActionMessage(decision === "exclude" ? "已记录排除决定" : "已确认非敏感");
    } catch (error) {
      setActionError(errorText(error));
    } finally {
      setBusy(null);
    }
  }

  const savedPlaceholder = "已保存（留空保持不变）";
  const pendingReview = status?.pendingReview ?? [];
  const metadataConflicts = status?.metadataConflicts ?? [];

  return (
    <div className="card settings-card library-sync-panel">
      <div className="card-header settings-card-header-row">
        <div>
          <div className="card-desc">多台电脑通过你自己的 S3 桶同步资源库，只读写其中的 skills-manager-v2/。启动时、资源库变更后和定时自动运行，也可以手动触发。</div>
        </div>
        <span className={`badge ${status?.lastError ? "badge-warning" : status?.configured ? "badge-success" : ""}`}>
          {status?.configured ? "已配置" : "未配置"}
        </span>
      </div>
      <div className="card-body settings-stack-lg">
        {loadError && <div className="settings-error-message">{loadError}</div>}
        <div className="settings-grid-two">
          <div className="input-group">
            <label className="input-label" htmlFor="library-sync-endpoint">Endpoint</label>
            <input
              id="library-sync-endpoint"
              className="input"
              value={form.endpoint}
              placeholder="https://s3.example.com"
              onChange={(event) => updateForm("endpoint", event.target.value)}
            />
          </div>
          <div className="input-group">
            <label className="input-label" htmlFor="library-sync-bucket">Bucket</label>
            <input
              id="library-sync-bucket"
              className="input"
              value={form.bucket}
              placeholder="nas-skills"
              onChange={(event) => updateForm("bucket", event.target.value)}
            />
          </div>
          <div className="input-group">
            <label className="input-label" htmlFor="library-sync-region">Region</label>
            <input
              id="library-sync-region"
              className="input"
              value={form.region}
              placeholder="us-east-1"
              onChange={(event) => updateForm("region", event.target.value)}
            />
          </div>
          <div className="input-group">
            <label className="input-label" htmlFor="library-sync-access-key">Access Key ID</label>
            <input
              id="library-sync-access-key"
              className="input"
              type="password"
              value={accessKeyId}
              placeholder={status?.hasAccessKeyId ? savedPlaceholder : "Access Key ID"}
              onChange={(event) => {
                setAccessKeyId(event.target.value);
                setDirty(true);
              }}
            />
          </div>
          <div className="input-group">
            <label className="input-label" htmlFor="library-sync-secret-key">Secret Access Key</label>
            <input
              id="library-sync-secret-key"
              className="input"
              type="password"
              value={secretAccessKey}
              placeholder={status?.hasSecretAccessKey ? savedPlaceholder : "Secret Access Key"}
              onChange={(event) => {
                setSecretAccessKey(event.target.value);
                setDirty(true);
              }}
            />
          </div>
          <div className="input-group">
            <label className="input-label" htmlFor="library-sync-password">加密口令</label>
            <input
              id="library-sync-password"
              className="input"
              type="password"
              value={password}
              placeholder={status?.hasPassword ? savedPlaceholder : "客户端加密口令"}
              onChange={(event) => {
                setPassword(event.target.value);
                setDirty(true);
              }}
            />
          </div>
        </div>
        <label className="settings-switch-row">
          <input
            type="checkbox"
            checked={form.encrypt}
            onChange={(event) => updateForm("encrypt", event.target.checked)}
          />
          <span>
            <strong>客户端加密</strong>
            <small>所有设备必须使用相同口令；口令无法找回，遗忘后无法解密远端内容。</small>
          </span>
        </label>
        <div className="input-group library-sync-interval">
          <label className="input-label" htmlFor="library-sync-interval">定时同步</label>
          <select
            id="library-sync-interval"
            className="input"
            value={form.intervalMinutes ?? 15}
            onChange={(event) => updateForm("intervalMinutes", Number(event.target.value))}
          >
            {[0, 5, 15, 30, 60].includes(form.intervalMinutes ?? 15) ? null : (
              <option value={form.intervalMinutes ?? 15}>{form.intervalMinutes} 分钟</option>
            )}
            <option value={0}>关闭</option>
            <option value={5}>每 5 分钟</option>
            <option value={15}>每 15 分钟</option>
            <option value={30}>每 30 分钟</option>
            <option value={60}>每 60 分钟</option>
          </select>
        </div>
        <div className="library-sync-meta">
          <span>远端前缀：<code>{status?.prefix || "skills-manager-v2/"}</code></span>
          <span>上次运行：{status?.lastRunAt ? formatTime(status.lastRunAt) : "从未"}</span>
        </div>
        {status?.lastError && <div className="settings-error-message">{status.lastError}</div>}
        <div className="settings-action-row library-sync-actions">
          <button className="btn btn-primary btn-sm" type="button" disabled={busy !== null} onClick={() => void handleSave()}>
            {busy === "save" ? "保存中..." : "保存"}
          </button>
          <button className="btn btn-secondary btn-sm" type="button" disabled={busy !== null} onClick={() => void handleTest()}>
            {busy === "test" ? "测试中..." : "测试连接"}
          </button>
          <button className="btn btn-secondary btn-sm" type="button" disabled={busy !== null} onClick={() => void handleSync()}>
            {busy === "sync" ? "同步中..." : "立即同步"}
          </button>
        </div>
        {actionMessage && <div className="settings-result success">{actionMessage}</div>}
        {actionError && <div className="settings-error-message">{actionError}</div>}
        {connectionReport && (
          <div className="library-sync-result">
            <div className="settings-field-title">连接测试</div>
            {([
              ["地址", connectionReport.checks.address],
              ["凭据", connectionReport.checks.credentials],
              ["桶", connectionReport.checks.bucket],
            ] as const).map(([name, check]) => (
              <div className="library-sync-check-row" key={name}>
                <strong>{name}</strong>
                <span className={`badge ${check.status === "ok" ? "badge-success" : check.status === "failed" ? "badge-warning" : ""}`}>
                  {checkLabel(check.status)}
                </span>
                <span>{check.message}</span>
              </div>
            ))}
          </div>
        )}
        {syncReport && (
          <div className="library-sync-result">
            <div className="settings-field-title">同步结果</div>
            <div>
              上传 {syncReport.uploaded.length}、下载 {syncReport.downloaded.length}、待确认 {syncReport.blocked.length}、已排除 {syncReport.excluded.length}、跳过 {syncReport.skipped.length}
            </div>
            <div>
              元数据：已应用 {(syncReport.metadataApplied ?? []).length} 项、推迟 {(syncReport.metadataDeferred ?? []).length} 项
            </div>
            {(syncReport.metadataDeferred ?? []).length > 0 && (
              <div className="library-sync-metadata-list">
                {(syncReport.metadataDeferred ?? []).map((item) => (
                  <div className="library-sync-metadata-item" key={`${item.kind}-${item.key}`}>
                    <span className="badge">{item.kind}</span>
                    <code>{item.key}</code>
                    <span>{metadataReasonLabel(item.reason)}</span>
                  </div>
                ))}
              </div>
            )}
            {(syncReport.mcpBlocked ?? []).length > 0 && (
              <div className="library-sync-metadata-list">
                {(syncReport.mcpBlocked ?? []).map((item) => (
                  <div className="library-sync-metadata-item" key={item.server}>
                    <strong>MCP 服务待处理：{item.server}</strong>
                    {item.findings.map((finding, index) => (
                      <div className="library-sync-finding" key={`${finding.rule}-${finding.path}-${index}`}>
                        <span>原因：{finding.reason}</span>
                        <code>{finding.path}{finding.line ? `:${finding.line}` : ""}</code>
                        <span className="library-sync-excerpt">{finding.excerpt}</span>
                      </div>
                    ))}
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
        {metadataConflicts.length > 0 && (
          <div className="library-sync-review">
            <div className="settings-field-title">
              同步冲突待处理 {metadataConflicts.length} 项，请在工作台处理
            </div>
            {metadataConflicts.map((conflict) => (
              <div className="library-sync-metadata-item" key={`${conflict.kind}-${conflict.key}-${conflict.remoteDevice}-${conflict.remoteStampAt}`}>
                <span className="badge">{conflict.kind}</span>
                <code>{conflict.key}</code>
              </div>
            ))}
          </div>
        )}
        {(status?.pendingUploadCount ?? 0) > 0 && (
          <div className="library-sync-review">
            <div className="settings-field-title">待补传 {status?.pendingUploadCount} 项</div>
            {(status?.pendingUploads ?? []).map((item) => (
              <div className="library-sync-review-item" key={item.revision}>
                <div className="library-sync-review-heading">
                  <strong>{item.skill}</strong>
                  <span>
                    {item.version} / {shortRevision(item.revision)} · 尝试 {item.attempts} 次
                  </span>
                </div>
                {item.lastError && <div className="library-sync-finding"><span>{item.lastError}</span></div>}
              </div>
            ))}
          </div>
        )}
        <div className="library-sync-review">
          <div className="settings-field-title">待确认的疑似敏感内容（{pendingReview.length}）</div>
          {pendingReview.length === 0 && <div className="settings-help">没有待确认内容。</div>}
          {pendingReview.map((item) => (
            <div className="library-sync-review-item" key={item.revision}>
              <div className="library-sync-review-heading">
                <strong>{item.skill}</strong>
                <span>{item.variant} / {item.version} / {shortRevision(item.revision)}</span>
              </div>
              {item.findings.map((finding, index) => (
                <div className="library-sync-finding" key={`${finding.rule}-${finding.path}-${index}`}>
                  <span>{finding.reason}</span>
                  <code>{finding.path}{finding.line ? `:${finding.line}` : ""}</code>
                  <span className="library-sync-excerpt">{finding.excerpt}</span>
                </div>
              ))}
              <div className="library-sync-review-actions">
                <button className="btn btn-secondary btn-sm" type="button" disabled={busy !== null} onClick={() => void handleDecision(item.revision, "exclude")}>
                  排除
                </button>
                <button className="btn btn-primary btn-sm" type="button" disabled={busy !== null} onClick={() => void handleDecision(item.revision, "notSensitive")}>
                  确认非敏感
                </button>
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
