import { useEffect, useState } from "react";
import { Braces, Copy, FolderInput, KeyRound } from "lucide-react";
import { api } from "../../api";
import { errorText, launchWords, mcpSlots, names } from "../../lib/text";
import { useShell } from "../../shell";
import type { LibraryMcpServer, McpImportOutcome, McpScanResult } from "../../types";
import { Button, Choice, Field, Note } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { FillForm } from "./FillForm";
import { TRANSPORTS } from "./transport";

function useAdded(onClose: () => void) {
  const { toast, refreshAll, go } = useShell();
  return async (outcome: McpImportOutcome) => {
    await refreshAll();
    onClose();
    const { imported, unchanged } = outcome;
    toast([
      imported.length && `${names(imported)} 已加入资源库，再选要写入的工具`,
      unchanged.length && `${names(unchanged)} 本来就在资源库里`,
    ].filter(Boolean).join("；") || "没有改动");
    if (imported.length) go("mcp", imported[imported.length - 1]);
  };
}

export function PasteServers({ onClose }: { onClose: () => void }) {
  const added = useAdded(onClose);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function add() {
    setBusy(true);
    setError(null);
    try {
      await added(await api.addLibraryMcpServers(text));
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  return (
    <Dialog
      footer={
        <>
          <Button disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy || !text.trim()} kind="main" onClick={() => void add()}>{busy ? "正在添加…" : "加入资源库"}</Button>
        </>
      }
      icon={Braces}
      onClose={onClose}
      sub="支持 mcpServers 对象，或带 name 的单个服务。"
      title="粘贴 MCP 配置"
      wide
    >
      <textarea
        aria-label="MCP 配置 JSON"
        className="sm-input"
        onChange={(event) => {
          setText(event.target.value);
          setError(null);
        }}
        placeholder={'{\n  "mcpServers": {\n    "time": { "command": "uvx", "args": ["mcp-server-time"] }\n  }\n}'}
        rows={9}
        spellCheck={false}
        value={text}
      />
      {error ? <Note tone="red">{error}</Note> : <p className="sm-t3">像密钥的值只存进本机的系统钥匙串，本机路径只留在这台电脑，资源库里都只有占位。</p>}
    </Dialog>
  );
}

export function ImportServers({ onClose }: { onClose: () => void }) {
  const added = useAdded(onClose);
  const [scan, setScan] = useState<McpScanResult | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [renames, setRenames] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    api.scanMcpImportCandidates()
      .then((result) => {
        if (!current) return;
        setScan(result);
        setPicked(new Set(result.candidates.filter((candidate) => candidate.library === "absent").map((candidate) => candidate.id)));
      })
      .catch((cause) => current && setError(errorText(cause)));
    return () => {
      current = false;
    };
  }, []);

  const chosen = (scan?.candidates ?? []).filter((candidate) => picked.has(candidate.id));
  const unnamed = chosen.some((candidate) => candidate.library === "conflict" && !renames[candidate.id]?.trim());

  async function run() {
    setBusy(true);
    setError(null);
    try {
      await added(await api.importMcpServers(chosen.map((candidate) => ({ id: candidate.id, rename: renames[candidate.id]?.trim() || undefined }))));
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  return (
    <Dialog
      footer={
        <>
          <Button disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy || !chosen.length || unnamed} kind="main" onClick={() => void run()}>{busy ? "正在导入…" : `导入所选 ${chosen.length} 个`}</Button>
        </>
      }
      icon={FolderInput}
      onClose={onClose}
      sub="读取各工具的配置文件；导入不会改动它们。"
      title="从工具导入 MCP"
      wide
    >
      {!scan && !error && <p className="sm-t3">正在扫描…</p>}
      {scan?.warnings.map((warning) => <Note key={warning} tone="amber">{warning}</Note>)}
      {scan?.candidates.length === 0 && <p className="sm-t2">本机的工具里没有 MCP 服务。</p>}
      <div className="sm-opts">
        {scan?.candidates.map((candidate) => {
          const same = candidate.library === "same";
          const checked = picked.has(candidate.id);
          return (
            <div className="sm-opts" key={candidate.id}>
              <Choice
                checked={checked}
                data-candidate={candidate.id}
                detail={
                  <>
                    {TRANSPORTS[candidate.transport].label} · 来自 {names([...new Set(candidate.sources.map((source) => source.harnessName))])}
                    {same ? " · 资源库里已有相同内容" : candidate.library === "conflict" ? " · 资源库里有同名但配置不同的服务" : ""}
                    <span className="sm-block sm-mono sm-brk">{launchWords({ command: candidate.command, args: candidate.args, url: candidate.url }).join(" ")}</span>
                    {candidate.sources.some((source) => source.disabled) && (
                      <span className="sm-block">在 {names([...new Set(candidate.sources.filter((source) => source.disabled).map((source) => source.harnessName))])} 里是停用的，导入后按启用处理</span>
                    )}
                    {candidate.dropped.length > 0 && <span className="sm-block">不会带过来：{names(candidate.dropped)}</span>}
                  </>
                }
                disabled={busy || same}
                kind="checkbox"
                onSelect={() => setPicked((now) => {
                  const next = new Set(now);
                  if (!next.delete(candidate.id)) next.add(candidate.id);
                  return next;
                })}
                title={candidate.name}
              />
              {candidate.library === "conflict" && checked && (
                <div className="sm-indent">
                  <Field
                    aria-label={`${candidate.name} 的新名称`}
                    label="换个名字导入"
                    onChange={(event) => setRenames((now) => ({ ...now, [candidate.id]: event.target.value }))}
                    placeholder={`例如 ${candidate.name}-2`}
                    value={renames[candidate.id] ?? ""}
                  />
                </div>
              )}
            </div>
          );
        })}
      </div>
      {error && <Note tone="red">{error}</Note>}
    </Dialog>
  );
}

/** 资源库里保存的内容；密钥和本机路径只有占位，可以放心复制。 */
export function JsonDialog({ server, onClose }: { server: LibraryMcpServer; onClose: () => void }) {
  const { attempt } = useShell();
  const filled = (map: Record<string, string>) => (Object.keys(map).length ? map : undefined);
  const text = JSON.stringify({
    [server.name]: server.transport === "stdio"
      ? { command: server.command, args: server.args, env: filled(server.env) }
      : { type: server.transport, url: server.url, headers: filled(server.headers) },
  }, null, 2);
  return (
    <Dialog
      footer={
        <>
          <Button icon={Copy} onClick={() => void attempt(() => navigator.clipboard.writeText(text), "已复制")}>复制</Button>
          <Button kind="main" onClick={onClose}>知道了</Button>
        </>
      }
      icon={Braces}
      onClose={onClose}
      sub="这是资源库里保存的内容，密钥和本机路径只留占位。"
      drawer
      title={`${server.name} 的配置`}
      wide
    >
      <pre className="sm-line sm-raw">{text}</pre>
      <p className="sm-t3">要改启动命令：先删除，再粘贴新的配置；密钥和路径需要重新填写。</p>
    </Dialog>
  );
}

export function RefillDialog({ server, onClose }: { server: LibraryMcpServer; onClose: () => void }) {
  const { toast } = useShell();
  return (
    <Dialog
      footer={<Button onClick={onClose}>取消</Button>}
      icon={KeyRound}
      onClose={onClose}
      sub="密钥不会显示出来。改过之后，已写入的工具会在变更中心提示重写。"
      title={`重填 ${server.name} 的密钥或路径`}
    >
      <FillForm
        onDone={() => {
          toast("已保存在本机，已写入的工具要在变更中心确认重写");
          onClose();
        }}
        optional
        server={server}
        slots={mcpSlots(server)}
      />
    </Dialog>
  );
}
