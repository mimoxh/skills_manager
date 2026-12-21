import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type { ChangeRequest, ChangeRequestMcpDefinition } from "../../types";
import { ConfirmDialog } from "../ui/ConfirmDialog";

const ENTRY_LABELS: Record<string, string> = { cli: "命令行", mcp: "AI 工具（MCP）" };
const STATUS_LABELS: Record<string, string> = {
  pending: "待批准",
  approved: "已批准并执行",
  rejected: "已拒绝",
  invalid: "已失效",
  failed: "已批准但执行失败",
};
const CHANGE_LABELS: Record<string, string> = { added: "新增", removed: "移除", modified: "修改" };

/** 一个 MCP 服务实际会运行或连接的内容，写成一行。 */
function launchLine(definition: ChangeRequestMcpDefinition | null | undefined): string {
  if (!definition) return "（无）";
  const line = [definition.command, ...(definition.args ?? []), definition.url].filter(Boolean).join(" ");
  const names = Object.keys(definition.env ?? {});
  return names.length > 0 ? `${line}（环境变量：${names.join("、")}）` : line || "（无）";
}

function LaunchChange({ before, after }: { before: ChangeRequestMcpDefinition | null; after: ChangeRequestMcpDefinition | null }) {
  return (
    <>
      <div>原来：<code>{launchLine(before)}</code></div>
      <div>改为：<code>{launchLine(after)}</code></div>
    </>
  );
}

function RequestPreview({ request }: { request: ChangeRequest }) {
  const { preview } = request;
  const selected = new Set(preview.selected ?? []);
  const items = (preview.items ?? []).filter((item) => selected.size === 0 || selected.has(item.id));
  return (
    <div className="change-request-preview">
      {items.map((item) => (
        <div key={item.id}>
          <div>{item.cause ?? item.id}</div>
          {item.launch && <LaunchChange {...item.launch} />}
        </div>
      ))}
      {preview.command && (
        <div>启动命令：<code>{launchLine({ command: preview.command, args: preview.args })}</code></div>
      )}
      {(preview.mcpServers ?? []).map((server) => (
        <div key={server.name}>
          <div>MCP 服务「{server.name}」</div>
          <LaunchChange before={server.before} after={server.after} />
        </div>
      ))}
      {(preview.changes ?? []).length > 0 && (
        <ul>
          {(preview.changes ?? []).map((change) => (
            <li key={change.path}>{CHANGE_LABELS[change.change] ?? change.change} {change.path}</li>
          ))}
        </ul>
      )}
      <details className="library-sync-conflict-raw">
        <summary>完整预览</summary>
        <pre>{JSON.stringify(preview, null, 2)}</pre>
      </details>
    </div>
  );
}

/** CLI 与 MCP 发起、必须由本人在这里决定的变更。 */
export function ChangeRequestsPanel({ onExecuted }: { onExecuted: () => Promise<void> | void }) {
  const [requests, setRequests] = useState<ChangeRequest[]>([]);
  const [confirming, setConfirming] = useState<ChangeRequest | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

  const load = useCallback(
    () => api.listChangeRequests().then((list) => setRequests(list.requests)).catch(() => undefined),
    [],
  );

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 5_000);
    return () => window.clearInterval(timer);
  }, [load]);

  const decide = async (request: ChangeRequest, approve: boolean) => {
    setBusy(true);
    setMessage("");
    setError("");
    try {
      await (approve ? api.approveChangeRequest(request.id) : api.rejectChangeRequest(request.id));
      setMessage(`${approve ? "已批准并执行" : "已拒绝，未做任何改动"}：${request.title}`);
      if (approve) await onExecuted();
    } catch (reason) {
      setError(`${request.title}：${reason instanceof Error ? reason.message : String(reason)}`);
    } finally {
      setConfirming(null);
      setBusy(false);
      await load();
    }
  };

  const pending = requests.filter((request) => request.status === "pending");
  const decided = requests.filter((request) => request.status !== "pending").slice(0, 10);
  if (requests.length === 0) return null;

  return (
    <div className={`card change-requests${pending.length > 0 ? " library-sync-conflict-panel" : ""}`}>
      <div className="card-header">
        <div className="card-title">待批准 {pending.length} 项</div>
        <div className="card-desc">命令行和 AI 工具发起的变更，涉及可执行文件、MCP 启动命令或权限，只能由你在这里批准</div>
      </div>
      <div className="card-body">
        {message && <div className="library-sync-conflict-message" role="status">{message}</div>}
        {error && <div className="library-sync-conflict-error" role="alert">{error}</div>}
        {pending.map((request) => (
          <div className="library-sync-conflict-item" key={request.id} data-request-id={request.id}>
            <div className="library-sync-conflict-heading">
              <span className="badge">{ENTRY_LABELS[request.entry] ?? request.entry}</span>
              <strong>{request.title}</strong>
              <span className="card-desc">{new Date(request.createdAt).toLocaleString()}</span>
              <code>{request.id}</code>
            </div>
            <ul className="change-request-reasons">
              {request.reasons.map((reason) => <li key={reason}>{reason}</li>)}
            </ul>
            <RequestPreview request={request} />
            <div className="library-sync-conflict-actions">
              <button className="btn btn-primary btn-sm" type="button" disabled={busy} onClick={() => setConfirming(request)}>
                批准并执行
              </button>
              <button className="btn btn-secondary btn-sm" type="button" disabled={busy} onClick={() => void decide(request, false)}>
                拒绝
              </button>
            </div>
          </div>
        ))}
        {decided.length > 0 && (
          <details>
            <summary>最近处理过的 {decided.length} 项</summary>
            {decided.map((request) => (
              <div className="change-request-decided" key={request.id}>
                <span>{STATUS_LABELS[request.status] ?? request.status}</span>
                <span>{request.title}</span>
                {request.error && <span className="library-sync-conflict-error">{request.error}</span>}
              </div>
            ))}
          </details>
        )}
      </div>
      {confirming && (
        <ConfirmDialog
          title="批准这个变更？"
          message={`${confirming.title}。${confirming.reasons.join("；")}。批准后立即执行；如果内容在申请之后变过，申请会失效且不执行。`}
          confirmLabel={busy ? "执行中…" : "批准并执行"}
          busy={busy}
          onClose={() => setConfirming(null)}
          onConfirm={() => void decide(confirming, true)}
        />
      )}
    </div>
  );
}
