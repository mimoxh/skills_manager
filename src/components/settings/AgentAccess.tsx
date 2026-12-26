import { useEffect, useMemo, useState } from "react";
import { Copy, Plug } from "lucide-react";
import { api } from "../../api";
import { SELF_MCP_NAME } from "../../lib/changes";
import { errorText, mcpAccess, mcpPlaces } from "../../lib/text";
import { useShell } from "../../shell";
import type { McpDistributionOutput } from "../../types";
import { LaunchBlock } from "../changes/details";
import { Button, IconButton, Note, Pick } from "../ui/kit";
import { DangerDialog, Dialog } from "../ui/Layer";

interface Pending {
  target: string;
  name: string;
  remove: boolean;
}

/** 把本程序的 MCP 服务接入本机的 AI 工具：先看写入内容，确认后才改配置文件。 */
export function AgentAccess() {
  const { wb, state } = useShell();
  const [exe, setExe] = useState("SkillsManager.exe");
  const [pending, setPending] = useState<Pending | null>(null);
  const presetOf = useMemo(() => new Map(state.presets.flatMap((preset) => preset.agentIds.map((id) => [id, preset] as const))), [state.presets]);
  const joined = new Set(wb.data.mcpInstalls.filter((install) => install.server === SELF_MCP_NAME).map((install) => install.target));
  const agents = state.agents.filter((agent) => mcpAccess(agent, presetOf.get(agent.id)) === "writable");

  useEffect(() => {
    api.getSelfExecutablePath().then(setExe).catch(() => undefined);
  }, []);

  const claude = `claude mcp add ${SELF_MCP_NAME} -- "${exe}" mcp`;
  const json = JSON.stringify({ mcpServers: { [SELF_MCP_NAME]: { command: exe, args: ["mcp"] } } }, null, 2);
  return (
    <>
      <p className="sm-t2">接入后，AI 工具可以查看并整理你的 Skill 和 MCP；高风险变更仍然要你批准。</p>
      <div className="sm-chips">
        {agents.flatMap((agent) =>
          mcpPlaces(agent, presetOf.get(agent.id))
            .filter((place) => place.writable)
            .map((place) => {
              const broken = presetOf.get(agent.id)?.status === "unreadable";
              return (
                <Pick
                  checked={joined.has(place.target)}
                  data-join={place.target}
                  disabled={broken}
                  key={place.target}
                  label={place.name}
                  note={broken ? "读取失败" : undefined}
                  onToggle={() => setPending({ target: place.target, name: place.name, remove: joined.has(place.target) })}
                />
              );
            }),
        )}
        {!agents.length && <span className="sm-t3">本机没有能写入 MCP 的工具。</span>}
      </div>
      <CopyLine label="Claude Code 命令" text={claude} />
      <details>
        <summary>其他工具与命令行</summary>
        <div className="sm-opts">
          <CopyLine label="程序路径" text={exe} />
          <CopyLine label="其他工具的 JSON 配置" text={json} />
          <CopyLine label="命令行用法" text={`"${exe}" --help`} />
        </div>
      </details>
      {pending && <JoinDialog onClose={() => setPending(null)} pending={pending} />}
    </>
  );
}

function CopyLine({ label, text }: { label: string; text: string }) {
  const { attempt } = useShell();
  return (
    <div className="sm-line sm-row">
      <span className="sm-grow sm-copy" title={label}>{text}</span>
      <IconButton icon={Copy} label={`复制${label}`} onClick={() => void attempt(() => navigator.clipboard.writeText(text), "已复制")} />
    </div>
  );
}

function JoinDialog({ pending, onClose }: { pending: Pending; onClose: () => void }) {
  const { refreshAll, toast } = useShell();
  const { target, name, remove } = pending;
  const [preview, setPreview] = useState<McpDistributionOutput | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const targets = remove ? [] : [target];
  const removes = remove ? [target] : [];
  const item = preview?.items.find((entry) => entry.target === target);

  async function load() {
    setBusy(true);
    setError(null);
    try {
      setPreview(await api.previewSelfRegistration(targets, removes));
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    void load();
    // 打开时预览一次；目标在对话框打开期间不变。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function confirm() {
    if (!preview || !item) return;
    setBusy(true);
    setError(null);
    try {
      const result = await api.confirmSelfRegistration(targets, removes, preview.previewId, item.defaultSelected ? [] : [item.id], []);
      const done = result.items.find((entry) => entry.id === item.id);
      if (done?.result === "failed") throw new Error(done.resultReason ?? "写入失败");
      toast(remove ? `已从 ${name} 移出` : `已接入 ${name}，重启它之后生效`);
      await refreshAll();
      onClose();
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  const body = (
    <>
      {error && <Note tone="red">{error}</Note>}
      {!item && busy && <p className="sm-t3">正在预览…</p>}
      {item && (
        <>
          <p className="sm-brk">{item.reason ?? item.cause}</p>
          {item.configPath && <p className="sm-t3 sm-mono sm-brk">{item.configPath}</p>}
          {item.launch && <LaunchBlock launch={item.launch} />}
        </>
      )}
      {error && <div><Button disabled={busy} onClick={() => void load()} small>重新预览</Button></div>}
    </>
  );

  if (remove) {
    return (
      <DangerDialog busy={busy || !item?.selectable} confirmLabel="移出" onClose={onClose} onConfirm={() => void confirm()} title={`从 ${name} 移出 Skills Manager？`}>
        <p>{name} 之后不能再查看和整理你的 Skill、MCP，已有内容不变。</p>
        {body}
      </DangerDialog>
    );
  }
  return (
    <Dialog
      footer={
        <>
          <Button disabled={busy && Boolean(item)} onClick={onClose}>取消</Button>
          <Button disabled={busy || !item?.selectable} kind="main" onClick={() => void confirm()}>{busy && item ? "写入中…" : "确认写入"}</Button>
        </>
      }
      icon={Plug}
      onClose={onClose}
      sub="确认前不会写入配置文件。"
      title={`接入 ${name}`}
    >
      {body}
    </Dialog>
  );
}
