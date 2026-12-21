import { useMemo, useState } from "react";
import { api } from "../../api";
import type {
  AgentProfile,
  LibraryMcpServer,
  McpDistributionItem,
  McpDistributionOutput,
} from "../../types";

type TargetChoice = "none" | "write" | "remove";

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

function targetForAgent(agent: AgentProfile): string {
  return agent.type === "custom" ? `custom:${agent.id}` : agent.type;
}

function actionText(action: string): string {
  switch (action) {
    case "install":
      return "新写入";
    case "update":
      return "更新";
    case "keep":
      return "保持";
    case "remove":
      return "移除";
    default:
      return action;
  }
}

function statusText(status: string): string {
  switch (status) {
    case "ready":
      return "可执行";
    case "pendingFill":
      return "待补填";
    case "blocked":
      return "已阻止";
    case "unchanged":
      return "已是最新";
    default:
      return status;
  }
}

function statusClass(status: string): string {
  if (status === "ready") return "badge-success";
  if (status === "blocked") return "badge-warning";
  return "badge-muted";
}

function resultText(result: string): string {
  if (result === "succeeded") return "成功";
  if (result === "failed") return "失败";
  if (result === "skipped") return "跳过";
  return result;
}

function resultClass(result: string): string {
  if (result === "succeeded") return "badge-success";
  if (result === "failed") return "badge-warning";
  return "badge-muted";
}

function choiceKey(server: string, agentId: string): string {
  return `${server}\u0000${agentId}`;
}

export function McpDistributionPanel({
  servers,
  agents,
  onFillServer,
}: {
  servers: LibraryMcpServer[];
  agents: AgentProfile[];
  onFillServer: (server: string) => void;
}) {
  const [choices, setChoices] = useState<Record<string, TargetChoice>>({});
  const [preview, setPreview] = useState<McpDistributionOutput | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [previewing, setPreviewing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [staleMessage, setStaleMessage] = useState<string | null>(null);

  const busy = previewing || confirming;
  const request = useMemo(() => {
    const targets: string[] = [];
    const removes: string[] = [];
    for (const server of servers) {
      for (const agent of agents) {
        const choice = choices[choiceKey(server.name, agent.id)] ?? "none";
        const target = targetForAgent(agent);
        if (choice === "write") targets.push(`${server.name}=${target}`);
        if (choice === "remove") removes.push(`${server.name}=${target}`);
      }
    }
    return { targets, removes };
  }, [agents, choices, servers]);
  const itemById = useMemo(
    () => new Map((preview?.items ?? []).map((item) => [item.id, item])),
    [preview],
  );
  const hasRequest = request.targets.length > 0 || request.removes.length > 0;

  function applyPreview(next: McpDistributionOutput) {
    setPreview(next);
    setChecked(Object.fromEntries(next.items.map((item) => [item.id, item.defaultSelected])));
  }

  function changeChoice(server: string, agentId: string, value: TargetChoice) {
    setChoices((current) => ({ ...current, [choiceKey(server, agentId)]: value }));
    setPreview(null);
    setChecked({});
    setError(null);
    setStaleMessage(null);
  }

  async function handlePreview() {
    if (!hasRequest) return;
    setPreviewing(true);
    setError(null);
    setStaleMessage(null);
    try {
      applyPreview(await api.previewMcpDistribution(request.targets, request.removes));
    } catch (cause) {
      setPreview(null);
      setError(errorText(cause));
    } finally {
      setPreviewing(false);
    }
  }

  function isChecked(item: McpDistributionItem): boolean {
    return checked[item.id] ?? item.defaultSelected;
  }

  async function handleConfirm() {
    if (!preview) return;
    const select: string[] = [];
    const deselect: string[] = [];
    for (const item of preview.items) {
      if (!item.selectable) continue;
      const wanted = isChecked(item);
      if (wanted && !item.defaultSelected) select.push(item.id);
      if (!wanted && item.defaultSelected) deselect.push(item.id);
    }
    setConfirming(true);
    setError(null);
    setStaleMessage(null);
    try {
      const result = await api.confirmMcpDistribution(
        request.targets,
        request.removes,
        preview.previewId,
        select,
        deselect,
      );
      applyPreview(result);
    } catch (cause) {
      const message = errorText(cause);
      setError(message);
      if (message.includes("预览编号已失效")) setStaleMessage(message);
    } finally {
      setConfirming(false);
    }
  }

  function itemRow(item: McpDistributionItem) {
    const missing = [...item.missingSecrets, ...item.missingLocalPaths];
    return (
      <div className="distribution-preview-item mcp-distribution-item" key={item.id}>
        <div className="distribution-preview-item-head">
          <label className="distribution-preview-check">
            <input
              checked={isChecked(item)}
              disabled={!item.selectable || busy || preview?.executed}
              onChange={(event) => setChecked((current) => ({ ...current, [item.id]: event.target.checked }))}
              type="checkbox"
            />
            <span className="distribution-preview-action">{actionText(item.action)}</span>
          </label>
          <code className="distribution-preview-id">{item.id}</code>
          <span className={`badge ${statusClass(item.status)}`}>{statusText(item.status)}</span>
          {item.result && <span className={`badge ${resultClass(item.result)}`}>结果：{resultText(item.result)}</span>}
        </div>
        <div className="distribution-preview-cause">{item.cause}</div>
        {item.reason && <div className="library-muted">{item.reason}</div>}
        {item.resultReason && <div className="library-muted">结果：{item.resultReason}</div>}
        {item.status === "pendingFill" && (
          <div className="mcp-distribution-fill-hint">
            <span>缺少：{missing.join("、")}</span>
            <button
              className="btn btn-secondary btn-sm"
              onClick={() => onFillServer(item.server)}
              type="button"
            >
              填写本机配置
            </button>
          </div>
        )}
        {item.entry && (
          <details className="mcp-distribution-entry">
            <summary>写入内容（只含占位符）</summary>
            <pre>{item.entry}</pre>
          </details>
        )}
      </div>
    );
  }

  return (
    <div className="mcp-distribution-panel">
      <div className="mcp-distribution-title">写入 Harness</div>
      <div className="library-muted">
        为每个资源库服务分别选择写入或移除目标；先预览，确认时才修改 Harness 配置
      </div>
      {agents.length === 0 ? (
        <div className="library-muted">本机没有支持 MCP 的 Harness。</div>
      ) : servers.length === 0 ? (
        <div className="library-muted">资源库中暂无 MCP 服务可写入。</div>
      ) : (
        <div className="mcp-distribution-table-wrap">
          <table className="mcp-distribution-table">
            <thead>
              <tr>
                <th>服务</th>
                {agents.map((agent) => <th key={agent.id}>{agent.name}</th>)}
              </tr>
            </thead>
            <tbody>
              {servers.map((server) => (
                <tr key={server.name}>
                  <th>{server.name}</th>
                  {agents.map((agent) => {
                    const key = choiceKey(server.name, agent.id);
                    return (
                      <td key={agent.id}>
                        <select
                          className="library-install-select"
                          disabled={busy}
                          onChange={(event) => changeChoice(server.name, agent.id, event.target.value as TargetChoice)}
                          value={choices[key] ?? "none"}
                        >
                          <option value="none">不变</option>
                          <option value="write">写入</option>
                          <option value="remove">移除</option>
                        </select>
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <div className="mcp-distribution-actions">
        <button
          className="btn btn-secondary btn-sm"
          disabled={busy || !hasRequest}
          onClick={() => void handlePreview()}
          type="button"
        >
          {previewing ? "预览中…" : "预览写入"}
        </button>
        {!hasRequest && <span className="library-muted">至少选择一个「写入」或「移除」</span>}
      </div>
      {error && (
        <div className="library-error">
          {error}
          {staleMessage && (
            <button
              className="btn btn-secondary btn-sm distribution-preview-repreview"
              onClick={() => void handlePreview()}
              type="button"
            >
              重新预览
            </button>
          )}
        </div>
      )}
      {preview && (
        <div className="distribution-preview">
          <div className="distribution-preview-toolbar">
            <span className="library-muted">预览编号 <code>{preview.previewId}</code></span>
            <button
              className="btn btn-secondary btn-sm"
              disabled={busy}
              onClick={() => void handlePreview()}
              type="button"
            >
              重新预览
            </button>
            <button
              className="btn btn-primary btn-sm"
              disabled={busy || preview.executed}
              onClick={() => void handleConfirm()}
              type="button"
            >
              {confirming ? "确认中…" : "确认写入"}
            </button>
          </div>
          {preview.groups.map((group) => (
            <section className="distribution-preview-group" key={group.target}>
              <div className="distribution-preview-group-title" title={group.configPath}>
                {group.targetName}
                {group.configPath && <code className="mcp-distribution-config-path">{group.configPath}</code>}
              </div>
              {group.items.map((id) => {
                const item = itemById.get(id);
                return item ? itemRow(item) : null;
              })}
            </section>
          ))}
          {preview.summary && (
            <div className="distribution-preview-summary">
              汇总：成功 {preview.summary.succeeded}，跳过 {preview.summary.skipped}，失败 {preview.summary.failed}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
