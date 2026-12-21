import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type { AgentProfile, LibraryMcpServer, McpImportCandidate, McpScanResult } from "../../types";
import { McpDistributionPanel } from "./McpDistributionPanel";

function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}

function transportLabel(transport: string): string {
  if (transport === "stdio") return "stdio";
  if (transport === "http") return "http";
  if (transport === "sse") return "sse";
  return transport;
}

/** MCP 资源库面板：列表、手填 JSON、扫描本机配置并勾选导入（#24）。 */
export function McpLibraryPanel({ agents = [] }: { agents?: AgentProfile[] }) {
  const [servers, setServers] = useState<LibraryMcpServer[]>([]);
  const [listError, setListError] = useState<string | null>(null);
  const [manualText, setManualText] = useState("");
  const [manualMessage, setManualMessage] = useState<string | null>(null);
  const [manualError, setManualError] = useState<string | null>(null);
  const [scanResult, setScanResult] = useState<McpScanResult | null>(null);
  const [scanError, setScanError] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [renames, setRenames] = useState<Record<string, string>>({});
  const [importMessage, setImportMessage] = useState<string | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [fillOpen, setFillOpen] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const list = await api.listLibraryMcpServers();
      setServers(list);
      setListError(null);
    } catch (error) {
      setServers([]);
      setListError(errorText(error));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function handleAddManual() {
    if (!manualText.trim()) return;
    setBusy(true);
    setManualError(null);
    setManualMessage(null);
    try {
      const outcome = await api.addLibraryMcpServers(manualText);
      const parts: string[] = [];
      if (outcome.imported.length > 0) parts.push(`已添加: ${outcome.imported.join(", ")}`);
      if (outcome.unchanged.length > 0) parts.push(`未改动（已在资源库）: ${outcome.unchanged.join(", ")}`);
      setManualMessage(parts.join("；") || "无改动");
      setManualText("");
      await refresh();
    } catch (error) {
      setManualError(errorText(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleScan() {
    setScanning(true);
    setScanError(null);
    setImportMessage(null);
    setImportError(null);
    try {
      const result = await api.scanMcpImportCandidates();
      setScanResult(result);
      const initial: Record<string, boolean> = {};
      for (const candidate of result.candidates) {
        initial[candidate.id] = false;
      }
      setSelected(initial);
      setRenames({});
    } catch (error) {
      setScanResult(null);
      setScanError(errorText(error));
    } finally {
      setScanning(false);
    }
  }

  async function handleImport() {
    if (!scanResult) return;
    const selections = scanResult.candidates
      .filter((candidate) => selected[candidate.id] && candidate.library !== "same")
      .map((candidate) => {
        const rename = renames[candidate.id]?.trim();
        return rename ? { id: candidate.id, rename } : { id: candidate.id };
      });
    if (selections.length === 0) return;
    setBusy(true);
    setImportError(null);
    setImportMessage(null);
    try {
      const outcome = await api.importMcpServers(selections);
      const parts: string[] = [];
      if (outcome.imported.length > 0) parts.push(`已导入: ${outcome.imported.join(", ")}`);
      if (outcome.unchanged.length > 0) parts.push(`未改动（已在资源库）: ${outcome.unchanged.join(", ")}`);
      setImportMessage(parts.join("；") || "无改动");
      await refresh();
    } catch (error) {
      setImportError(errorText(error));
    } finally {
      setBusy(false);
    }
  }

  const selectedCount = scanResult
    ? scanResult.candidates.filter((c) => selected[c.id] && c.library !== "same").length
    : 0;
  const conflictMissingRename = scanResult
    ? scanResult.candidates.some(
        (c) => selected[c.id] && c.library === "conflict" && !renames[c.id]?.trim(),
      )
    : false;

  return (
    <div className="skills-panel">
      <div className="skills-header">
        <div>
          <div className="card-title">MCP 资源库</div>
          <div className="card-desc">可分享的 MCP 服务资源库；扫描本机配置勾选导入，或手填 JSON 添加</div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button className="btn btn-secondary btn-sm" onClick={handleScan} disabled={scanning || busy} type="button">
            {scanning ? "扫描中…" : "扫描本机配置"}
          </button>
        </div>
      </div>
      <div className="skills-list" style={{ padding: 16 }}>
        {listError ? (
          <div style={{ color: "var(--text-secondary)", fontSize: 13 }}>{listError}</div>
        ) : servers.length === 0 ? (
          <div style={{ color: "var(--text-secondary)", fontSize: 13 }}>
            资源库中暂无 MCP 服务：扫描本机配置勾选导入，或在下方手填 JSON 添加。
          </div>
        ) : (
          servers.map((server) => {
            const missingFields = [...server.missingSecrets, ...server.missingLocalPaths];
            return (
              <div key={server.name}>
                <div className="skill-item" style={{ cursor: "default" }}>
                  <div className="skill-info">
                    <div className="skill-name">
                      {server.name} <span className="badge">{transportLabel(server.transport)}</span>
                    </div>
                    <div className="skill-meta">
                      {server.command ? `命令: ${server.command}` : ""}
                      {server.url ? `URL: ${server.url}` : ""}
                    </div>
                    <div className="skill-meta">
                      {server.writable ? "可写入" : `待填写：${missingFields.join("、")}`}
                    </div>
                  </div>
                  <span className="badge">{`密钥 ${server.secrets.length} 项`}</span>
                  <span className="badge">{`本机路径 ${server.localPaths.length} 项`}</span>
                  {!server.writable && (
                    <button
                      className="btn btn-secondary btn-sm"
                      type="button"
                      onClick={() => setFillOpen((current) => (current === server.name ? null : server.name))}
                    >
                      填写本机配置
                    </button>
                  )}
                </div>
                {!server.writable && fillOpen === server.name && (
                  <FillServerForm server={server} onFilled={refresh} />
                )}
              </div>
            );
          })
        )}

        <div style={{ marginTop: 16 }}>
          <McpDistributionPanel
            servers={servers}
            agents={agents}
            onFillServer={(name) => setFillOpen(name)}
          />
        </div>

        <div style={{ marginTop: 16 }}>
          <div className="card-desc" style={{ marginBottom: 8 }}>手填 JSON（支持 stdio、http、sse；带 mcpServers 对象或单个带 name 的服务）</div>
          <textarea
            value={manualText}
            onChange={(event) => setManualText(event.target.value)}
            rows={6}
            style={{
              width: "100%",
              fontFamily: "monospace",
              fontSize: 12,
              boxSizing: "border-box",
              resize: "vertical",
            }}
            placeholder='{"mcpServers":{"demo":{"command":"uvx","args":["mcp-server-time"]}}}'
          />
          <div style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 8 }}>
            <button className="btn btn-primary btn-sm" onClick={handleAddManual} disabled={busy || !manualText.trim()} type="button">
              添加到资源库
            </button>
            {manualMessage && <span style={{ fontSize: 12, color: "var(--success)" }}>{manualMessage}</span>}
          </div>
          {manualError && <div style={{ fontSize: 12, color: "var(--danger, #c00)", marginTop: 4 }}>{manualError}</div>}
        </div>

        {scanError && <div style={{ fontSize: 12, color: "var(--danger, #c00)", marginTop: 12 }}>{scanError}</div>}
        {scanResult && (
          <div style={{ marginTop: 16 }}>
            <div className="card-desc" style={{ marginBottom: 8 }}>
              扫描候选（{scanResult.candidates.length} 个）
            </div>
            {scanResult.warnings.length > 0 && (
              <div style={{ fontSize: 12, color: "var(--warning)", marginBottom: 8 }}>
                {scanResult.warnings.map((warning) => (
                  <div key={warning}>! {warning}</div>
                ))}
              </div>
            )}
            {scanResult.candidates.length === 0 ? (
              <div style={{ fontSize: 13, color: "var(--text-secondary)" }}>未扫描到任何 MCP 服务配置。</div>
            ) : (
              <table style={{ width: "100%", fontSize: 12, borderCollapse: "collapse" }}>
                <thead>
                  <tr style={{ textAlign: "left", color: "var(--text-secondary)" }}>
                    <th style={{ padding: 4 }}></th>
                    <th style={{ padding: 4 }}>候选</th>
                    <th style={{ padding: 4 }}>传输</th>
                    <th style={{ padding: 4 }}>来源</th>
                    <th style={{ padding: 4 }}>密钥/本机路径</th>
                    <th style={{ padding: 4 }}>状态</th>
                  </tr>
                </thead>
                <tbody>
                  {scanResult.candidates.map((candidate) => (
                    <CandidateRow
                      key={candidate.id}
                      candidate={candidate}
                      checked={!!selected[candidate.id]}
                      rename={renames[candidate.id] ?? ""}
                      onCheck={(checked) => setSelected((prev) => ({ ...prev, [candidate.id]: checked }))}
                      onRename={(value) => setRenames((prev) => ({ ...prev, [candidate.id]: value }))}
                    />
                  ))}
                </tbody>
              </table>
            )}
            {scanResult.candidates.length > 0 && (
              <div style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 8 }}>
                <button
                  className="btn btn-primary btn-sm"
                  onClick={handleImport}
                  disabled={busy || selectedCount === 0 || conflictMissingRename}
                  type="button"
                  title={conflictMissingRename ? "同名不同配置的候选需要填写新名称" : undefined}
                >
                  导入所选（{selectedCount}）
                </button>
                {conflictMissingRename && (
                  <span style={{ fontSize: 12, color: "var(--warning)" }}>同名不同配置的候选需要填写新名称</span>
                )}
                {importMessage && <span style={{ fontSize: 12, color: "var(--success)" }}>{importMessage}</span>}
              </div>
            )}
            {importError && <div style={{ fontSize: 12, color: "var(--danger, #c00)", marginTop: 4 }}>{importError}</div>}
          </div>
        )}

        <div style={{ fontSize: 12, color: "var(--text-tertiary)", marginTop: 16 }}>
          密钥只保存在本机机密存储，资源库中只有占位符；本机路径单独保存在本机，不作为可分享内容。扫描和导入不会修改任何 Harness 配置。
        </div>
      </div>
    </div>
  );
}

function FillServerForm({
  server,
  onFilled,
}: {
  server: LibraryMcpServer;
  onFilled: () => Promise<void>;
}) {
  const [secretValues, setSecretValues] = useState<Record<string, string>>({});
  const [localValues, setLocalValues] = useState<Record<string, string>>({});
  const [filling, setFilling] = useState(false);
  const [fillError, setFillError] = useState<string | null>(null);
  const [fillMessage, setFillMessage] = useState<string | null>(null);

  const complete =
    server.missingSecrets.every((field) => secretValues[field]?.length > 0) &&
    server.missingLocalPaths.every((field) => localValues[field]?.length > 0);

  async function handleFill() {
    setFilling(true);
    setFillError(null);
    setFillMessage(null);
    try {
      const secrets = Object.fromEntries(server.missingSecrets.map((field) => [field, secretValues[field] ?? ""]));
      const localPaths = Object.fromEntries(server.missingLocalPaths.map((field) => [field, localValues[field] ?? ""]));
      const request = api.fillLibraryMcpServer(server.name, secrets, localPaths);
      setSecretValues({});
      setLocalValues({});
      const outcome = await request;
      setFillMessage(`已填写 ${outcome.filled.length} 项${outcome.writable ? "，服务现在可写入" : ""}`);
      await onFilled();
    } catch (error) {
      setFillError(errorText(error));
    } finally {
      setFilling(false);
    }
  }

  return (
    <div className="library-sync-review-item" style={{ margin: "4px 0 12px" }}>
      <div className="settings-help">
        同步来的服务只有占位符，填写的密钥存入本机机密存储，本机路径只保存在本机，均不会同步。
      </div>
      {server.missingSecrets.map((field) => (
        <div className="input-group" key={`secret-${field}`}>
          <label className="input-label" htmlFor={`mcp-fill-secret-${server.name}-${field}`}>密钥 {field}</label>
          <input
            id={`mcp-fill-secret-${server.name}-${field}`}
            className="input"
            type="password"
            autoComplete="off"
            value={secretValues[field] ?? ""}
            onChange={(event) => setSecretValues((current) => ({ ...current, [field]: event.target.value }))}
          />
        </div>
      ))}
      {server.missingLocalPaths.map((field) => (
        <div className="input-group" key={`local-${field}`}>
          <label className="input-label" htmlFor={`mcp-fill-local-${server.name}-${field}`}>本机路径 {field}</label>
          <input
            id={`mcp-fill-local-${server.name}-${field}`}
            className="input"
            type="text"
            value={localValues[field] ?? ""}
            onChange={(event) => setLocalValues((current) => ({ ...current, [field]: event.target.value }))}
          />
        </div>
      ))}
      <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
        <button className="btn btn-primary btn-sm" type="button" disabled={filling || !complete} onClick={() => void handleFill()}>
          {filling ? "填写中…" : "保存本机填写"}
        </button>
        {fillMessage && <span style={{ fontSize: 12, color: "var(--success)" }}>{fillMessage}</span>}
      </div>
      {fillError && <div style={{ fontSize: 12, color: "var(--danger, #c00)" }}>{fillError}</div>}
    </div>
  );
}

function CandidateRow({
  candidate,
  checked,
  rename,
  onCheck,
  onRename,
}: {
  candidate: McpImportCandidate;
  checked: boolean;
  rename: string;
  onCheck: (checked: boolean) => void;
  onRename: (value: string) => void;
}) {
  const isSame = candidate.library === "same";
  const isConflict = candidate.library === "conflict";
  return (
    <tr>
      <td style={{ padding: 4 }}>
        <input
          type="checkbox"
          checked={checked}
          disabled={isSame}
          onChange={(event) => onCheck(event.target.checked)}
        />
      </td>
      <td style={{ padding: 4 }}>{candidate.id}</td>
      <td style={{ padding: 4 }}>{transportLabel(candidate.transport)}</td>
      <td style={{ padding: 4 }}>{candidate.sources.map((source) => source.harnessName).join(", ")}</td>
      <td style={{ padding: 4 }}>{`密钥 ${candidate.secrets.length} / 本机路径 ${candidate.localPaths.length}`}</td>
      <td style={{ padding: 4 }}>
        {isSame && <span style={{ color: "var(--text-secondary)" }}>已在资源库</span>}
        {isConflict && (
          <span>
            同名不同配置{" "}
            <input
              type="text"
              value={rename}
              placeholder="新名称"
              onChange={(event) => onRename(event.target.value)}
              style={{ fontSize: 12, width: 120 }}
            />
          </span>
        )}
        {!isSame && !isConflict && <span style={{ color: "var(--text-secondary)" }}>可导入</span>}
      </td>
    </tr>
  );
}
