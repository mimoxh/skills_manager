import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type { AgentProfile, LibraryMcpServer, McpInstallView, McpScanResult } from "../../types";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { Menu } from "../ui/Menu";
import { McpPlacement } from "./McpPlacement";

type Tool = "import" | "paste";

function outcomeText(outcome: { imported: string[]; unchanged: string[] }): string {
  const parts = [
    outcome.imported.length > 0 && `已加入资源库：${outcome.imported.join("、")}`,
    outcome.unchanged.length > 0 && `已经在资源库：${outcome.unchanged.join("、")}`,
  ].filter(Boolean);
  return parts.join("；") || "没有改动";
}

/** MCP 服务先进资源库，再预览写入所选 Harness；这里不直接改 Harness 配置。 */
export function McpView({ agents }: { agents: AgentProfile[] }) {
  const [servers, setServers] = useState<LibraryMcpServer[] | null>(null);
  const [installs, setInstalls] = useState<McpInstallView[]>([]);
  const [tool, setTool] = useState<Tool | null>(null);
  const [filling, setFilling] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<LibraryMcpServer | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const reload = useCallback(async () => {
    try {
      const [nextServers, nextInstalls] = await Promise.all([api.listLibraryMcpServers(), api.listMcpInstalls()]);
      setServers(nextServers);
      setInstalls(nextInstalls);
      setError(null);
    } catch (cause) {
      setServers([]);
      setError(String(cause));
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  async function added(text: string) {
    setTool(null);
    setMessage(text);
    await reload();
  }

  async function remove(server: LibraryMcpServer) {
    setBusy(true);
    try {
      await api.removeLibraryMcpServer(server.name);
      setMessage(`已删除 ${server.name}，可在 Skills 页的回收站恢复。`);
      await reload();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setDeleting(null);
      setBusy(false);
    }
  }

  const placesOf = (name: string) => installs.filter((install) => install.server === name).map((install) => install.targetName);

  return (
    <div className="hz">
      <header className="page-head">
        <h1>MCP</h1>
        <div className="page-head-space" />
        <Menu
          entries={[
            { label: "从本机 Harness 导入", hint: "扫描已有配置，挑选后加入资源库", onSelect: () => setTool("import") },
            { label: "粘贴 JSON", hint: "mcpServers 对象，或带 name 的单个服务", onSelect: () => setTool("paste") },
          ]}
          label="添加"
          primary
        />
      </header>
      {message && <div className="wb-note success" role="status">{message}</div>}
      {error && <div className="wb-note danger" role="alert">{error}</div>}
      {tool === "import" && <ImportServers onClose={() => setTool(null)} onImported={added} />}
      {tool === "paste" && <PasteServers onAdded={added} onClose={() => setTool(null)} />}

      <section aria-label="MCP 资源库" className="wb-section">
        <div className="wb-section-head"><h2>资源库</h2></div>
        {servers?.length === 0 && !error && (
          <div className="wb-empty">还没有 MCP 服务。用右上角的「添加」导入本机已有的配置，或粘贴 JSON。</div>
        )}
        {servers && servers.length > 0 && (
          <McpPlacement
            agents={agents}
            confirm={(pairs, previewId, select, deselect) =>
              api.confirmMcpDistribution(pairs.targets, pairs.removes, previewId, select, deselect)}
            installs={installs}
            onChanged={reload}
            preview={(pairs) => api.previewMcpDistribution(pairs.targets, pairs.removes)}
            rows={servers.map((server) => ({
              name: server.name,
              head: (
                <>
                  <div className="mcp-head">
                    <strong>{server.name}</strong>
                    <span className="wb-tag">{server.transport}</span>
                    {!server.writable && <span className="wb-tag warning">待补填</span>}
                    <div className="page-head-space" />
                    {!server.writable && (
                      <button
                        className="btn btn-secondary btn-sm"
                        onClick={() => setFilling((current) => (current === server.name ? null : server.name))}
                        type="button"
                      >
                        补填
                      </button>
                    )}
                    <button className="btn btn-secondary btn-sm" onClick={() => setDeleting(server)} type="button">删除</button>
                  </div>
                  <code className="mcp-command">{server.url ?? [server.command, ...server.args].filter(Boolean).join(" ")}</code>
                  {!server.writable && filling === server.name && (
                    <FillServer
                      onFilled={async () => {
                        setFilling(null);
                        setMessage(`${server.name} 已补填，可以写入 Harness 了。`);
                        await reload();
                      }}
                      server={server}
                    />
                  )}
                </>
              ),
            }))}
          />
        )}
        <p className="wb-muted mcp-foot">密钥只存在本机的系统钥匙串，本机路径也不参与同步；资源库里只有占位。</p>
      </section>

      {deleting && (
        <ConfirmDialog
          busy={busy}
          confirmLabel="确认删除"
          message={`从资源库删除「${deleting.name}」，可在回收站恢复。这一步不会改动任何 Harness 配置${placesOf(deleting.name).length ? `；${placesOf(deleting.name).join("、")} 里的条目之后可在工作台移除` : ""}。`}
          onClose={() => setDeleting(null)}
          onConfirm={() => void remove(deleting)}
          title="删除 MCP 服务"
        />
      )}
    </div>
  );
}

function PasteServers({ onAdded, onClose }: { onAdded: (message: string) => Promise<void>; onClose: () => void }) {
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function add() {
    setBusy(true);
    setError(null);
    try {
      await onAdded(outcomeText(await api.addLibraryMcpServers(text)));
    } catch (cause) {
      setError(String(cause));
      setBusy(false);
    }
  }

  return (
    <section className="wb-section">
      <div className="wb-section-head"><h2>粘贴 JSON</h2></div>
      <textarea
        aria-label="MCP 配置 JSON"
        className="input mcp-json"
        onChange={(event) => setText(event.target.value)}
        placeholder={'{"mcpServers":{"time":{"command":"uvx","args":["mcp-server-time"]}}}'}
        rows={7}
        value={text}
      />
      {error && <div className="wb-note danger" role="alert">{error}</div>}
      <div className="mcp-actions">
        <button className="btn btn-primary btn-sm" disabled={busy || !text.trim()} onClick={() => void add()} type="button">添加到资源库</button>
        <button className="btn btn-secondary btn-sm" disabled={busy} onClick={onClose} type="button">取消</button>
      </div>
    </section>
  );
}

function ImportServers({ onImported, onClose }: { onImported: (message: string) => Promise<void>; onClose: () => void }) {
  const [scan, setScan] = useState<McpScanResult | null>(null);
  const [selected, setSelected] = useState<Record<string, boolean>>({});
  const [renames, setRenames] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    api.scanMcpImportCandidates()
      .then((result) => current && setScan(result))
      .catch((cause) => current && setError(String(cause)));
    return () => {
      current = false;
    };
  }, []);

  const picked = (scan?.candidates ?? []).filter((candidate) => candidate.library !== "same" && selected[candidate.id]);
  const unnamed = picked.some((candidate) => candidate.library === "conflict" && !renames[candidate.id]?.trim());

  async function importPicked() {
    setBusy(true);
    setError(null);
    try {
      const outcome = await api.importMcpServers(
        picked.map((candidate) => ({ id: candidate.id, rename: renames[candidate.id]?.trim() || undefined })),
      );
      await onImported(outcomeText(outcome));
    } catch (cause) {
      setError(String(cause));
      setBusy(false);
    }
  }

  return (
    <section className="wb-section">
      <div className="wb-section-head"><h2>从本机 Harness 导入</h2></div>
      {!scan && !error && <p className="wb-muted">正在扫描…</p>}
      {(scan?.warnings ?? []).map((warning) => <div className="wb-note warning" key={warning}>{warning}</div>)}
      {scan?.candidates.length === 0 && <p className="wb-muted">本机的 Harness 里没有 MCP 服务。</p>}
      {(scan?.candidates ?? []).map((candidate) => (
        <div className="wb-change" key={candidate.id}>
          <label className="wb-change-main">
            <input
              checked={selected[candidate.id] ?? false}
              data-candidate={candidate.id}
              disabled={busy || candidate.library === "same"}
              onChange={(event) => setSelected((current) => ({ ...current, [candidate.id]: event.target.checked }))}
              type="checkbox"
            />
            <strong>{candidate.name}</strong>
            <span className="wb-muted">来自 {candidate.sources.map((source) => source.harnessName).join("、")}</span>
            {candidate.library === "same" && <span className="wb-tag">已在资源库</span>}
          </label>
          <div className="wb-change-detail">
            <code className="mcp-command">{candidate.url ?? [candidate.command, ...candidate.args].filter(Boolean).join(" ")}</code>
            {candidate.library === "conflict" && (
              <label className="mcp-rename">
                资源库里有同名但配置不同的服务，换个名称导入
                <input
                  aria-label={`${candidate.id} 的新名称`}
                  className="input"
                  onChange={(event) => setRenames((current) => ({ ...current, [candidate.id]: event.target.value }))}
                  value={renames[candidate.id] ?? ""}
                />
              </label>
            )}
          </div>
        </div>
      ))}
      {error && <div className="wb-note danger" role="alert">{error}</div>}
      <div className="mcp-actions">
        <button className="btn btn-primary btn-sm" disabled={busy || picked.length === 0 || unnamed} onClick={() => void importPicked()} type="button">
          {`导入所选（${picked.length}）`}
        </button>
        <button className="btn btn-secondary btn-sm" disabled={busy} onClick={onClose} type="button">取消</button>
        <span className="wb-muted">{unnamed ? "同名的服务要先填新名称" : "导入不会改动任何 Harness 配置"}</span>
      </div>
    </section>
  );
}

function FillServer({ server, onFilled }: { server: LibraryMcpServer; onFilled: () => Promise<void> }) {
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [paths, setPaths] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const complete =
    server.missingSecrets.every((field) => secrets[field]) && server.missingLocalPaths.every((field) => paths[field]);

  async function save() {
    setBusy(true);
    setError(null);
    try {
      await api.fillLibraryMcpServer(server.name, secrets, paths);
      await onFilled();
    } catch (cause) {
      setError(String(cause));
      setBusy(false);
    }
  }

  return (
    <div className="mcp-fill">
      <p className="wb-muted">从别的电脑同步来的服务不带密钥和本机路径，在这里填好就能写入。</p>
      {server.missingSecrets.map((field) => (
        <label className="hz-field" key={field}>
          <span>密钥 {field}</span>
          <input
            aria-label={`密钥 ${field}`}
            autoComplete="off"
            className="input"
            onChange={(event) => setSecrets((current) => ({ ...current, [field]: event.target.value }))}
            type="password"
            value={secrets[field] ?? ""}
          />
        </label>
      ))}
      {server.missingLocalPaths.map((field) => (
        <label className="hz-field" key={field}>
          <span>本机路径 {field}</span>
          <input
            aria-label={`本机路径 ${field}`}
            className="input"
            onChange={(event) => setPaths((current) => ({ ...current, [field]: event.target.value }))}
            value={paths[field] ?? ""}
          />
        </label>
      ))}
      {error && <div className="wb-note danger" role="alert">{error}</div>}
      <button className="btn btn-primary btn-sm" disabled={busy || !complete} onClick={() => void save()} type="button">保存</button>
    </div>
  );
}
