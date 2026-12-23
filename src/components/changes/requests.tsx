import { useState } from "react";
import { Braces, ShieldAlert } from "lucide-react";
import { api } from "../../api";
import { ENTRIES, errorText, requestLead, since } from "../../lib/text";
import { useShell } from "../../shell";
import type { ChangeRequest } from "../../types";
import { Button, Tag } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { RequestDetails } from "./details";

export const requestSource = (request: ChangeRequest) => `${ENTRIES[request.entry] ?? request.entry}发起 · ${since(request.createdAt)}`;

/** 拒绝只作废申请，不改动任何内容，点一次就生效。 */
export function useReject() {
  const { toast, wb } = useShell();
  const [busy, setBusy] = useState(false);
  async function reject(request: ChangeRequest) {
    setBusy(true);
    try {
      await api.rejectChangeRequest(request.id);
      toast("已拒绝，未做任何改动");
    } catch (error) {
      toast(errorText(error), { bad: true });
    } finally {
      await wb.reloadPending();
      setBusy(false);
    }
  }
  return { busy, reject };
}

/** 批准前最后一次确认：完整命令、权限前后内容、全部文件和原始参数都能看到。 */
export function ApproveDialog({ request, onClose }: { request: ChangeRequest; onClose: () => void }) {
  const { toast, refreshAll } = useShell();
  const [showRaw, setShowRaw] = useState(false);
  const [busy, setBusy] = useState(false);

  async function approve() {
    setBusy(true);
    try {
      await api.approveChangeRequest(request.id);
      toast(`已批准并执行：${requestLead(request)}`);
    } catch (error) {
      toast(`${requestLead(request)}：${errorText(error)}`, { bad: true });
    }
    await refreshAll();
    onClose();
  }

  return (
    <Dialog
      footer={
        <>
          <Button data-autofocus="" disabled={busy} onClick={onClose}>先不处理</Button>
          <Button disabled={busy} kind="main" onClick={() => void approve()}>{busy ? "执行中…" : "批准并执行"}</Button>
        </>
      }
      icon={ShieldAlert}
      onClose={busy ? () => undefined : onClose}
      sub={`${requestSource(request)}${request.title === requestLead(request) ? "" : ` · ${request.title}`}`}
      title={requestLead(request)}
      tone="amber"
      wide
    >
      <RequestDetails all request={request} />
      <div>
        <Button aria-expanded={showRaw} icon={Braces} onClick={() => setShowRaw((shown) => !shown)} small>
          {showRaw ? "收起完整预览" : "查看完整预览"}
        </Button>
      </div>
      {showRaw && <pre className="sm-line sm-raw">{JSON.stringify(request.preview, null, 2)}</pre>}
      <p className="sm-t3">申请编号 {request.id}。批准后立即执行；如果内容在申请之后变过，申请会失效且不执行。</p>
    </Dialog>
  );
}

export function RequestCard({ request }: { request: ChangeRequest }) {
  const { busy, reject } = useReject();
  const [approving, setApproving] = useState(false);
  return (
    <article className="sm-req" data-request={request.id}>
      <div className="sm-row"><Tag icon={ShieldAlert} tone="amber">需要批准</Tag><span className="sm-t3 sm-cut">{requestSource(request)}</span></div>
      <h3 className="sm-brk">{requestLead(request)}</h3>
      <RequestDetails all={false} request={request} />
      <div className="sm-row">
        <Button disabled={busy} kind="main" onClick={() => setApproving(true)}>批准…</Button>
        <Button disabled={busy} onClick={() => void reject(request)}>拒绝</Button>
      </div>
      {approving && <ApproveDialog onClose={() => setApproving(false)} request={request} />}
    </article>
  );
}
