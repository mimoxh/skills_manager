import { useCallback, useEffect, useState } from "react";
import { Laptop, MonitorSmartphone, Trash2 } from "lucide-react";
import { api } from "../../../api";
import { errorText, names, since } from "../../../lib/text";
import { formatTime } from "../../../lib/utils";
import { useShell } from "../../../shell";
import type { HarnessImpactEntry, LibraryDeviceEntry, LibraryDevicesView, LibraryPurgePreview, LibraryTrashItem } from "../../../types";
import { Button, Empty, Icon, Note, Select, Tag, Tile } from "../../ui/kit";
import { DangerDialog } from "../../ui/Layer";
import { Impact } from "../Impact";
import { StateHistory } from "../StateHistory";

const KINDS: Record<string, string> = { skill: "Skill", variant: "变体", version: "版本", mcpServer: "MCP 服务" };
const DAY = 86_400_000;

function itemName(item: LibraryTrashItem): string {
  if (item.kind === "mcpServer") return item.id.replace(/^mcp:/, "");
  return [item.skill, item.variant, item.version && `v${item.version}`].filter(Boolean).join(" / ") || item.id;
}

export function TrashTask() {
  const { wb, refreshAll, toast } = useShell();
  const [items, setItems] = useState<LibraryTrashItem[] | null>(null);
  const [devices, setDevices] = useState<LibraryDevicesView | null>(null);
  const [purge, setPurge] = useState<LibraryPurgePreview | null>(null);
  const [retiring, setRetiring] = useState<LibraryDeviceEntry | null>(null);
  const [impact, setImpact] = useState<HarnessImpactEntry[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [server, setServer] = useState("");

  const load = useCallback(async () => {
    const [trash, list] = await Promise.allSettled([api.listLibraryTrash(), api.listLibraryDevices()]);
    if (trash.status === "fulfilled") setItems(trash.value.items);
    else setError(errorText(trash.reason));
    // 没有配置同步时没有设备列表。
    setDevices(list.status === "fulfilled" ? list.value : null);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function run(task: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await task();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  const restore = (item: LibraryTrashItem) => run(async () => {
    const outcome = await api.restoreLibraryTrashItem(item.id);
    setImpact(outcome.harnessImpact ?? []);
    toast(`${itemName(item)} 已恢复`);
    await Promise.all([load(), refreshAll()]);
  });
  const previewPurge = () => run(async () => setPurge(await api.previewLibraryPurge()));
  const confirmPurge = () => run(async () => {
    if (!purge) return;
    const done = await api.confirmLibraryPurge(purge.previewId);
    setPurge(null);
    toast(`已永久删除 ${done.purged?.length ?? 0} 项，清掉 ${done.removedHistoryEntries ?? 0} 条过期历史${done.removedRemoteObjects ? `、${done.removedRemoteObjects} 个远端对象` : ""}`);
    await Promise.all([load(), refreshAll()]);
  });
  const retire = (device: LibraryDeviceEntry) => run(async () => {
    await api.retireLibraryDevice(device.deviceId);
    setRetiring(null);
    toast(`${device.label} 已停用，它用着的版本不再受保护`);
    await load();
  });

  const servers = (wb.data.mcpServers ?? []).map((entry) => entry.name);
  return (
    <>
      {error && !purge && !retiring && <Note tone="red">{error}</Note>}
      <Impact entries={impact} />
      <ul className="sm-list">
        {items?.map((item) => {
          const left = Math.max(0, Math.ceil((new Date(item.expiresAt).getTime() - Date.now()) / DAY));
          const guarded = item.protectedRevisions ?? [];
          return (
            <li data-trash={item.id} key={item.id}>
              <Tile icon={Trash2} />
              <span className="sm-grow">
                <strong className="sm-brk">{itemName(item)}</strong>
                <span className="sm-t3 sm-block" title={`删除于 ${formatTime(item.deletedAt)}`}>
                  {KINDS[item.kind] ?? item.kind} · {since(item.deletedAt)}删除 · {item.expired ? "已到期" : `还剩 ${left} 天`}{item.source === "sync" ? " · 由其他设备删除" : ""}
                </span>
                {guarded.length > 0 && <span className="sm-t3 sm-block sm-brk">还在使用，不会清理：{names([...new Set(guarded.flatMap((entry) => entry.reasons))])}</span>}
              </span>
              <Button disabled={busy} onClick={() => void restore(item)} small>恢复</Button>
            </li>
          );
        })}
        {items?.length === 0 && <li className="sm-li-empty"><Empty icon={Trash2} title="回收站是空的">删除的 Skill、变体、版本和 MCP 服务会先放到这里。</Empty></li>}
        {!items && !error && <li className="sm-t3">正在读取…</li>}
      </ul>
      <div className="sm-gap-top sm-row"><Button disabled={busy} kind="redline" onClick={() => void previewPurge()}>清理到期内容…</Button><span className="sm-t3">先列出会删什么，确认后才清理。</span></div>

      {devices && devices.devices.length > 0 && (
        <>
          <div className="sm-sect"><h2>同步设备</h2><span className="sm-t3">只用匿名编号；停用后，它用着的版本不再受保护</span></div>
          <ul className="sm-list">
            {devices.devices.map((device) => (
              <li key={device.deviceId}>
                <Icon icon={device.thisDevice ? MonitorSmartphone : Laptop} size={17} />
                <span className="sm-grow"><strong>{device.label}</strong><span className="sm-t3 sm-block">使用 {device.revisions?.length ?? 0} 个修订{device.updatedAt ? ` · 上次同步 ${since(device.updatedAt)}` : ""}</span></span>
                {device.thisDevice ? <Tag tone="main">本机</Tag> : device.retired ? <Tag>已停用</Tag> : <Button disabled={busy} kind="bare" onClick={() => setRetiring(device)} small>停用…</Button>}
              </li>
            ))}
          </ul>
        </>
      )}

      {servers.length > 0 && (
        <>
          <div className="sm-sect">
            <h2>MCP 改动记录</h2>
            <span className="sm-grow" />
            <Select hideLabel label="MCP 服务" onChange={setServer} options={[{ value: "", label: "选择服务…" }, ...servers.map((name) => ({ value: name, label: name }))]} value={server} />
          </div>
          {server && <StateHistory key={server} kind="mcp" name={server} />}
        </>
      )}

      {purge && <PurgeDialog busy={busy} error={error} onClose={() => setPurge(null)} onConfirm={() => void confirmPurge()} preview={purge} />}
      {retiring && (
        <DangerDialog busy={busy} confirmLabel="停用" onClose={() => setRetiring(null)} onConfirm={() => void retire(retiring)} title={`停用 ${retiring.label}？`}>
          {error && <Note tone="red">{error}</Note>}
          <p>它用着的版本不再受保护，到期后可能被清理。这台设备之后再同步，会重新登记。</p>
        </DangerDialog>
      )}
    </>
  );
}

function PurgeDialog({ preview, busy, error, onClose, onConfirm }: { preview: LibraryPurgePreview; busy: boolean; error: string | null; onClose: () => void; onConfirm: () => void }) {
  const gone = preview.trash.filter((item) => item.action === "purge");
  const kept = preview.trash.length - gone.length;
  const history = preview.history?.expiredEntries ?? 0;
  const readable = preview.usage.readable;
  return (
    <DangerDialog
      busy={busy || !readable}
      confirmLabel={gone.length ? `永久删除 ${gone.length} 项` : "清理"}
      icon={Trash2}
      onClose={onClose}
      onConfirm={onConfirm}
      title="清理到期内容？"
    >
      {error && <Note tone="red">{error}</Note>}
      {!readable && <Note tone="red">使用记录读不出来（{preview.usage.error ?? "原因未知"}），为避免误删，不能清理。</Note>}
      {gone.length > 0
        ? <p className="sm-brk">{gone.length} 项会永久删除，<strong>之后无法恢复</strong>：{names(gone.map((item) => item.id))}。</p>
        : <p>没有到期的内容要删除。</p>}
      {history > 0 && <p>另外清掉 {history} 条过期的改动记录。</p>}
      {kept > 0 && <p className="sm-t2">其余 {kept} 项继续保留：还没到期，或仍在使用。</p>}
    </DangerDialog>
  );
}
