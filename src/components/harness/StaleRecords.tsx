import { useEffect, useState } from "react";
import { Unlink } from "lucide-react";
import { api } from "../../api";
import { errorText } from "../../lib/text";
import { useShell } from "../../shell";
import type { StaleRecordsPreview } from "../../types";
import { Button, Icon, Note, Tag, Tile } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { toolIcon } from "../ui/toolIcon";

/** 指向已不存在位置的旧安装记录：只标出来，本人确认后才清理，清理前先备份。 */
export function StaleRecords() {
  const { wb } = useShell();
  const [preview, setPreview] = useState<StaleRecordsPreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const [round, setRound] = useState(0);

  useEffect(() => {
    let current = true;
    api.previewStaleRecords()
      .then((next) => {
        if (!current) return;
        setPreview(next);
        setError(null);
      })
      .catch((cause) => current && setError(errorText(cause)));
    return () => {
      current = false;
    };
  }, [wb.data.installs, round]);

  if (error) return <div className="sm-gap-top"><Note tone="red">旧安装记录读取失败：{error}</Note></div>;
  if (!preview?.items.length) return null;
  const { length } = preview.items;
  return (
    <section aria-label="失效记录" className="sm-gap-top" data-stale="">
      <ul className="sm-list">
        <li className="sm-li-tall">
          <Tile icon={Unlink} large tone="amber" />
          <span className="sm-grow">
            <strong className="sm-block">{length} 条旧安装记录已失效</strong>
            <span className="sm-t3 sm-block sm-brk">记录里的位置已经没有内容。它们不影响使用，也不会据此重新分发。</span>
          </span>
          <Button onClick={() => setOpen(true)} small>查看并清理…</Button>
        </li>
      </ul>
      {open && (
        <StaleDialog
          onClose={() => {
            setOpen(false);
            setRound((now) => now + 1);
          }}
          preview={preview}
        />
      )}
    </section>
  );
}

function StaleDialog({ preview, onClose }: { preview: StaleRecordsPreview; onClose: () => void }) {
  const { toast } = useShell();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ready = preview.items.filter((item) => item.selectable);

  async function clean() {
    setBusy(true);
    setError(null);
    try {
      const outcome = await api.cleanStaleRecords(preview.previewId, ready.map((item) => item.id));
      toast([`已清理 ${outcome.removed ?? ready.length} 条失效记录`, outcome.backup && `原 state.json 备份在 ${outcome.backup}`].filter(Boolean).join("\n"));
      onClose();
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  return (
    <Dialog
      footer={
        <>
          <Button data-autofocus="" disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy || !ready.length} kind="main" onClick={() => void clean()}>{busy ? "正在清理…" : `备份并清理 ${ready.length} 条`}</Button>
        </>
      }
      icon={Unlink}
      onClose={busy ? () => undefined : onClose}
      sub="会先备份 state.json，再从里面去掉这些记录；任何 Skill 目录都不会改动。"
      title={`${preview.items.length} 条失效的旧安装记录`}
      wide
    >
      {error && <Note tone="red">{error}。没有清理，请重新打开再试。</Note>}
      <ul className="sm-targets">
        {preview.items.map((item) => (
          <li data-stale-record={item.id} key={item.id} title={item.reason}>
            <Icon icon={toolIcon(item.agentId.split(":")[0])} size={17} />
            <span className="sm-grow">
              <span className="sm-row"><strong className="sm-cut">{item.skill}</strong><span className="sm-t3 sm-cut">{item.harnessName} · {item.kindName}</span></span>
              <span className="sm-t3 sm-mono sm-block sm-brk">{item.path}</span>
            </span>
            <Tag tone="amber">{item.label}</Tag>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}
