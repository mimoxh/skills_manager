import { useState } from "react";
import { CircleCheck, RefreshCw } from "lucide-react";
import { api } from "../../../api";
import { errorText, readable } from "../../../lib/text";
import { useShell } from "../../../shell";
import type { UpstreamItem, UpstreamPreview } from "../../../types";
import { Button, Choice, Empty, Note, Tag, type Tone } from "../../ui/kit";

const STATUS: Record<string, { tone: Tone; label: string }> = {
  updateAvailable: { tone: "amber", label: "可更新" },
  upToDate: { tone: "ok", label: "已最新" },
  locallyModified: { tone: "mute", label: "本机改过，跳过" },
  failed: { tone: "red", label: "检查失败" },
};
const RESULTS: Record<string, { tone: Tone; label: string }> = {
  advanced: { tone: "ok", label: "已换成推荐版本" },
  imported: { tone: "main", label: "已入库，待验证" },
  skipped: { tone: "mute", label: "跳过" },
  failed: { tone: "red", label: "失败" },
};

function sourceText({ source }: UpstreamItem): string {
  return source ? `${source.sourceUrl} · ${source.relativePath ?? "."} · ${source.ref ?? "默认分支"} @ ${source.commit?.slice(0, 12) ?? "未知提交"}` : "来源未知";
}

export function UpstreamTask() {
  const { refreshAll, toast } = useShell();
  const [preview, setPreview] = useState<UpstreamPreview | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState<"check" | "confirm" | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function check() {
    setBusy("check");
    setError(null);
    try {
      const next = await api.previewLibraryUpstream([]);
      setPreview(next);
      setChecked(Object.fromEntries(next.items.map((item) => [item.id, item.selectable && item.defaultSelected])));
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  async function confirm() {
    if (!preview) return;
    const ids = (from: boolean) => preview.items.filter((item) => item.selectable && item.defaultSelected === from && checked[item.id] !== from).map((item) => item.id);
    setBusy("confirm");
    setError(null);
    try {
      const done = await api.confirmLibraryUpstream(preview.skills, preview.previewId, ids(false), ids(true));
      setPreview(done);
      await refreshAll();
      if (done.summary) toast(`上游更新：换成推荐 ${done.summary.advanced}，入库 ${done.summary.imported}，跳过 ${done.summary.skipped}，失败 ${done.summary.failed}`, { bad: done.summary.failed > 0 });
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  const chosen = preview?.items.filter((item) => item.selectable && checked[item.id]).length ?? 0;
  return (
    <>
      <div>
        <Button disabled={busy !== null} icon={RefreshCw} kind={preview ? "line" : "main"} onClick={() => void check()} spin={busy === "check"}>
          {busy === "check" ? "正在检查…" : preview ? "重新检查" : "检查上游更新"}
        </Button>
      </div>
      {error && <Note tone="red">{error}</Note>}
      {preview && !preview.items.length && <Empty icon={CircleCheck} title="没有带 Git 来源的 Skill">从 Git 仓库导入的 Skill 才能检查上游更新。</Empty>}
      <div className="sm-opts">
        {preview?.items.map((item) => {
          const status = item.result ? RESULTS[item.result.status] : STATUS[item.status];
          return (
            <Choice
              checked={item.selectable && Boolean(checked[item.id])}
              data-upstream={item.id}
              detail={
                <>
                  {item.upstream && item.current && item.upstream.revision !== item.current.revision && <span className="sm-block sm-num">v{item.current.version} → v{item.upstream.version}，新增 {item.added.length}、删除 {item.removed.length}、修改 {item.modified.length} 个文件</span>}
                  <span className="sm-block sm-brk">{readable(item.result?.reason ?? item.reason)}</span>
                  <span className="sm-block sm-mono sm-brk">{sourceText(item)}</span>
                </>
              }
              disabled={!item.selectable || preview.executed || busy !== null}
              key={item.id}
              kind="checkbox"
              onSelect={() => setChecked((now) => ({ ...now, [item.id]: !now[item.id] }))}
              title={<span className="sm-row">{item.skill}{item.variant !== "general" && <span className="sm-t3">{item.variant}</span>}<Tag tone={status?.tone}>{status?.label ?? item.status}</Tag></span>}
            />
          );
        })}
      </div>
      {preview && !preview.executed && preview.items.some((item) => item.selectable) && (
        <div className="sm-row sm-gap-top">
          <Button disabled={busy !== null || !chosen} kind="main" onClick={() => void confirm()}>{busy === "confirm" ? "正在写入…" : `导入所选 ${chosen} 个新版本`}</Button>
          <span className="sm-t3">写入资源库；工具里的更新另外在变更中心确认。</span>
        </div>
      )}
    </>
  );
}
