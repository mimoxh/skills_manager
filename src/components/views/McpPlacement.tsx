import { useState, type ReactNode } from "react";
import type { AgentProfile, McpDistributionItem, McpDistributionOutput, McpInstallView } from "../../types";
import { LaunchChange } from "./ChangeRequestsPanel";

export interface McpPlacementRow {
  name: string;
  head: ReactNode;
}

interface Pairs {
  targets: string[];
  removes: string[];
}

const ACTIONS: Record<string, string> = { install: "新写入", update: "更新", keep: "保持", remove: "移除" };

/** 能写入 MCP 配置的 Harness。 */
export function mcpHarnesses(agents: AgentProfile[]): AgentProfile[] {
  return agents.filter(
    (agent) =>
      ["codex", "claudeCode", "opencode", "trae"].includes(agent.type) ||
      (agent.type === "custom" && Boolean(agent.adapterConfig?.mcpFormat)),
  );
}

const targetOf = (agent: AgentProfile) => (agent.type === "custom" ? `custom:${agent.id}` : agent.type);

/** 勾选每个服务要放进哪些 Harness；先预览，确认后才改配置文件。 */
export function McpPlacement({ rows, agents, installs, preview: runPreview, confirm: runConfirm, onChanged }: {
  rows: McpPlacementRow[];
  agents: AgentProfile[];
  installs: McpInstallView[];
  preview: (pairs: Pairs) => Promise<McpDistributionOutput>;
  confirm: (pairs: Pairs, previewId: string, select: string[], deselect: string[]) => Promise<McpDistributionOutput>;
  onChanged: () => Promise<void>;
}) {
  const [wanted, setWanted] = useState<Record<string, boolean>>({});
  const [request, setRequest] = useState<Pairs | null>(null);
  const [preview, setPreview] = useState<McpDistributionOutput | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [errors, setErrors] = useState<string[]>([]);

  const harnesses = mcpHarnesses(agents);
  const written = new Set(installs.map((install) => `${install.server}=${install.target}`));
  const pairs: Pairs = { targets: [], removes: [] };
  for (const row of rows) {
    for (const agent of harnesses) {
      const pair = `${row.name}=${targetOf(agent)}`;
      const want = wanted[pair] ?? written.has(pair);
      if (want !== written.has(pair)) (want ? pairs.targets : pairs.removes).push(pair);
    }
  }
  const pending = pairs.targets.length + pairs.removes.length;
  const isChecked = (item: McpDistributionItem) => checked[item.id] ?? item.defaultSelected;
  const chosen = (preview?.items ?? []).filter((item) => item.selectable && isChecked(item));

  function choose(pair: string, value: boolean) {
    setWanted((current) => ({ ...current, [pair]: value }));
    setPreview(null);
    setMessage(null);
    setErrors([]);
  }

  async function run(task: () => Promise<void>) {
    setBusy(true);
    setErrors([]);
    setMessage(null);
    try {
      await task();
    } catch (cause) {
      setErrors([String(cause)]);
    } finally {
      setBusy(false);
    }
  }

  const showPreview = () =>
    run(async () => {
      setPreview(null);
      const next = await runPreview(pairs);
      setRequest(pairs);
      setPreview(next);
      setChecked({});
    });

  const execute = () =>
    run(async () => {
      if (!preview || !request) return;
      const ids = (from: boolean) =>
        preview.items
          .filter((item) => item.selectable && item.defaultSelected === from && isChecked(item) !== from)
          .map((item) => item.id);
      const result = await runConfirm(request, preview.previewId, ids(false), ids(true));
      setPreview(null);
      setWanted({});
      const { succeeded, skipped, failed } = result.summary ?? { succeeded: 0, skipped: 0, failed: 0 };
      setMessage([`成功 ${succeeded}`, skipped > 0 && `跳过 ${skipped}`, failed > 0 && `失败 ${failed}`].filter(Boolean).join("，"));
      setErrors(result.items.filter((item) => item.result === "failed").map((item) => `${item.id}：${item.resultReason ?? "执行失败"}`));
      await onChanged();
    });

  return (
    <div>
      {harnesses.length === 0 && <div className="wb-empty">本机没有支持 MCP 的 Harness，可以先到 Harness 页添加。</div>}
      <ul className="mcp-list">
        {rows.map((row) => (
          <li data-mcp={row.name} key={row.name}>
            {row.head}
            <div className="mcp-places">
              {harnesses.map((agent) => {
                const pair = `${row.name}=${targetOf(agent)}`;
                return (
                  <label key={agent.id}>
                    <input
                      checked={wanted[pair] ?? written.has(pair)}
                      data-place={pair}
                      disabled={busy}
                      onChange={(event) => choose(pair, event.target.checked)}
                      type="checkbox"
                    />
                    {agent.name}
                  </label>
                );
              })}
            </div>
          </li>
        ))}
      </ul>
      {message && <div className="wb-note success" role="status">{message}</div>}
      {errors.map((error) => <div className="wb-note danger" key={error} role="alert">{error}</div>)}
      {!preview && rows.length > 0 && harnesses.length > 0 && (
        <div className="mcp-actions">
          <button className="btn btn-primary btn-sm" disabled={busy || pending === 0} onClick={() => void showPreview()} type="button">
            预览更改
          </button>
          <span className="wb-muted">{pending > 0 ? `${pending} 处改动，确认前不会写入` : "勾选或取消勾选要放入的 Harness"}</span>
        </div>
      )}
      {preview && (
        <div aria-label="写入预览" className="mcp-preview" role="group">
          {preview.items.map((item) => (
            <div className={`wb-change${item.selectable ? "" : " blocked"}`} key={item.id}>
              <label className="wb-change-main">
                {item.selectable && (
                  <input
                    checked={isChecked(item)}
                    data-item={item.id}
                    disabled={busy}
                    onChange={(event) => setChecked((current) => ({ ...current, [item.id]: event.target.checked }))}
                    type="checkbox"
                  />
                )}
                <span className={`wb-action ${item.selectable ? item.action : "blocked"}`}>
                  {item.selectable ? ACTIONS[item.action] ?? item.action : "暂停"}
                </span>
                <strong>{item.server}</strong>
                <span className="wb-muted">{item.targetName}</span>
              </label>
              <div className="wb-change-detail">
                <div>{item.reason ?? item.cause}</div>
                {item.configPath && <div className="wb-reason">{item.configPath}</div>}
                {item.launch && <LaunchChange {...item.launch} />}
              </div>
            </div>
          ))}
          <div className="mcp-actions">
            <button className="btn btn-primary btn-sm" disabled={busy || chosen.length === 0} onClick={() => void execute()} type="button">
              确认写入
            </button>
            <button className="btn btn-secondary btn-sm" disabled={busy} onClick={() => setPreview(null)} type="button">取消</button>
          </div>
        </div>
      )}
    </div>
  );
}
