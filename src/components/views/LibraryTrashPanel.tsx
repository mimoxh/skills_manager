import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import type {
  HarnessImpactEntry,
  LibraryDevicesView,
  LibraryPurgePreview,
  LibraryStateHistoryView,
  LibraryTrashView,
} from "../../types";

function shortRevision(revision: unknown): string {
  if (typeof revision !== "string") return "";
  const hex = revision.startsWith("sha256:") ? revision.slice(7) : revision;
  return hex.slice(0, 12);
}

const KIND_LABELS: Record<string, string> = {
  skill: "Skill",
  variant: "变体",
  version: "版本",
  mcpServer: "MCP 服务",
};

function itemName(item: { kind: string; skill?: string; variant?: string; version?: string; id: string }): string {
  if (item.kind === "version") return `${item.skill ?? ""} / ${item.variant ?? ""} / ${item.version ?? ""}`;
  if (item.kind === "variant") return `${item.skill ?? ""} / ${item.variant ?? ""}`;
  if (item.kind === "mcpServer") return item.id.replace(/^mcp:/, "");
  return item.skill ?? item.id;
}

function ImpactList({ impact }: { impact: HarnessImpactEntry[] }) {
  if (impact.length === 0) return null;
  return (
    <div className="library-trash-impact">
      <div className="library-trash-impact-title">
        以下 Harness 安装受影响，请到分发预览确认后才会改动：
      </div>
      <ul>
        {impact.map((entry, index) => (
          <li key={index}>
            {entry.server ? (
              <>
                {entry.server}@{entry.targetName ?? entry.target}
                {entry.next ? <> → <code>{entry.next}</code></> : null}
              </>
            ) : (
              <>
                {entry.skill} @ {entry.targetName ?? entry.target}：{shortRevision(entry.fromRevision)} → {shortRevision(entry.toRevision)}
                {entry.localEdit ? <span title={entry.reason}>（{entry.localEdit.label}，不会被直接改动）</span> : null}
                {entry.next ? <code> {entry.next}</code> : null}
              </>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function LibraryTrashPanel() {
  const [trash, setTrash] = useState<LibraryTrashView | null>(null);
  const [purge, setPurge] = useState<LibraryPurgePreview | null>(null);
  const [purgeOutcome, setPurgeOutcome] = useState<LibraryPurgePreview | null>(null);
  const [devices, setDevices] = useState<LibraryDevicesView | null>(null);
  const [history, setHistory] = useState<LibraryStateHistoryView | null>(null);
  const [historyTarget, setHistoryTarget] = useState("");
  const [historyKind, setHistoryKind] = useState<"skill" | "mcp">("skill");
  const [impact, setImpact] = useState<HarnessImpactEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const reload = useCallback(async () => {
    try {
      const [trashView, deviceView] = await Promise.all([
        api.listLibraryTrash().catch(() => null),
        api.listLibraryDevices().catch(() => null),
      ]);
      setTrash(trashView);
      setDevices(deviceView);
      setError(null);
    } catch (err) {
      setError(String(err));
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const guarded = useCallback(async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }, []);

  const restore = (id: string) =>
    void guarded(async () => {
      const outcome = await api.restoreLibraryTrashItem(id);
      setImpact(outcome.harnessImpact ?? []);
      await reload();
    });

  const loadPurgePreview = () =>
    void guarded(async () => {
      setPurgeOutcome(null);
      setPurge(await api.previewLibraryPurge());
    });

  const confirmPurge = () =>
    void guarded(async () => {
      if (!purge) return;
      setPurgeOutcome(await api.confirmLibraryPurge(purge.previewId));
      setPurge(null);
      await reload();
    });

  const retire = (deviceId: string) =>
    void guarded(async () => {
      await api.retireLibraryDevice(deviceId);
      await reload();
    });

  const loadHistory = () =>
    void guarded(async () => {
      if (!historyTarget.trim()) return;
      const view =
        historyKind === "skill"
          ? await api.listLibraryStateHistory(historyTarget.trim(), undefined)
          : await api.listLibraryStateHistory(undefined, historyTarget.trim());
      setHistory(view);
    });

  const restoreHistory = (entryId: string) =>
    void guarded(async () => {
      const outcome = await api.restoreLibraryState(entryId);
      setImpact(outcome.harnessImpact ?? []);
      await loadHistory();
    });

  const items = trash?.items ?? [];
  const purgeReadable = purge?.usage.readable === true;

  return (
    <div className="library-trash-panel">
      <div className="card">
        <div className="card-header">
          <div className="card-title">回收站</div>
          <div className="card-desc">删除的内容保留 30 天，恢复不直接改动 Harness</div>
        </div>
        <div className="card-body">
          {error ? <div className="library-trash-error">{error}</div> : null}
          {impact.length > 0 ? <ImpactList impact={impact} /> : null}
          {items.length === 0 ? (
            <div className="library-trash-empty">回收站为空</div>
          ) : (
            <table className="library-trash-table">
              <thead>
                <tr>
                  <th>类型</th>
                  <th>名称</th>
                  <th>删除时间</th>
                  <th>到期时间</th>
                  <th>受保护修订</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {items.map((item) => (
                  <tr key={item.id}>
                    <td>{KIND_LABELS[item.kind] ?? item.kind}</td>
                    <td>{itemName(item)}</td>
                    <td>{item.deletedAt}</td>
                    <td>{item.expiresAt}{item.expired ? "（已到期）" : ""}</td>
                    <td>
                      {(item.protectedRevisions ?? []).length === 0
                        ? "—"
                        : (item.protectedRevisions ?? []).map((entry) => (
                            <div key={entry.revision} title={entry.reasons.join("\n")}>
                              {shortRevision(entry.revision)}：{entry.reasons.join("；")}
                            </div>
                          ))}
                    </td>
                    <td>
                      <button className="btn btn-secondary btn-sm" type="button" disabled={busy} onClick={() => restore(item.id)}>
                        恢复
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      </div>

      <div className="card">
        <div className="card-header">
          <div className="card-title">清理</div>
          <div className="card-desc">预览后按编号确认；使用记录不可读时不清理任何内容</div>
        </div>
        <div className="card-body">
          <button className="btn btn-secondary btn-sm" type="button" disabled={busy} onClick={loadPurgePreview}>
            预览清理
          </button>
          {purge ? (
            <div className="library-trash-purge">
              <div>
                使用记录：{purge.usage.readable ? "可读" : `不可读（${purge.usage.error ?? "未知原因"}）`}
                {purge.history ? `；到期历史 ${purge.history.expiredEntries} 条` : ""}
              </div>
              <ul>
                {purge.trash.map((item) => (
                  <li key={item.id}>
                    {item.id}：{item.action === "purge" ? "清理" : "保留"}
                    {item.reason ? `（${item.reason}）` : ""}
                  </li>
                ))}
              </ul>
              <button className="btn btn-secondary btn-sm" type="button" disabled={busy || !purgeReadable} onClick={confirmPurge}>
                {purgeReadable ? "确认清理" : "使用记录不可读，不能确认"}
              </button>
            </div>
          ) : null}
          {purgeOutcome ? (
            <div className="library-trash-purge-outcome">
              已清理 {(purgeOutcome.purged ?? []).length} 项；删除远端对象 {purgeOutcome.removedRemoteObjects ?? 0} 个；删除历史 {purgeOutcome.removedHistoryEntries ?? 0} 条。
            </div>
          ) : null}
        </div>
      </div>

      {devices !== null && (
        <div className="card">
          <div className="card-header">
            <div className="card-title">同步设备</div>
            <div className="card-desc">设备以匿名 id 标识；退役后不再保护其使用的修订</div>
          </div>
          <div className="card-body">
            <table className="library-trash-table">
              <thead>
                <tr>
                  <th>设备</th>
                  <th>修订数</th>
                  <th>状态</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {(devices.devices ?? []).map((device) => (
                  <tr key={device.deviceId}>
                    <td>
                      {device.label}
                      {device.thisDevice ? "（本机）" : ""}
                    </td>
                    <td>{(device.revisions ?? []).length}</td>
                    <td>{device.retired ? `已退役 ${device.retiredAt ?? ""}` : "在用"}</td>
                    <td>
                      {!device.thisDevice && !device.retired ? (
                        <button className="btn btn-secondary btn-sm" type="button" disabled={busy} onClick={() => retire(device.deviceId)}>
                          退役
                        </button>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}

      <div className="card">
        <div className="card-header">
          <div className="card-title">状态历史</div>
          <div className="card-desc">每次改动保留 30 天，可恢复到任一早期状态</div>
        </div>
        <div className="card-body">
          <div className="library-trash-history-form">
            <select className="library-install-select" value={historyKind} onChange={(event) => setHistoryKind(event.target.value as "skill" | "mcp")}>
              <option value="skill">Skill</option>
              <option value="mcp">MCP 服务</option>
            </select>
            <input className="library-search"
              value={historyTarget}
              onChange={(event) => setHistoryTarget(event.target.value)}
              placeholder={historyKind === "skill" ? "Skill 名称" : "MCP 服务名称"}
            />
            <button className="btn btn-secondary btn-sm" type="button" disabled={busy} onClick={loadHistory}>
              查看历史
            </button>
          </div>
          {history ? (
            <ul className="library-trash-history">
              {(history.entries ?? []).map((entry) => (
                <li key={entry.id}>
                  {entry.at}
                  {entry.current ? "（当前）" : ""}
                  <button className="btn btn-secondary btn-sm" type="button" disabled={busy} onClick={() => restoreHistory(entry.id)}>
                    恢复到此状态
                  </button>
                </li>
              ))}
              {(history.entries ?? []).length === 0 ? <li>没有历史条目</li> : null}
            </ul>
          ) : null}
        </div>
      </div>
    </div>
  );
}
