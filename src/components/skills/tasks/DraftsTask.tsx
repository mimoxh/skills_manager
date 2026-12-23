import { useCallback, useEffect, useState } from "react";
import { ChevronDown, ChevronRight, FileText, FolderInput } from "lucide-react";
import { api } from "../../../api";
import { errorText, fileSize, names, since } from "../../../lib/text";
import { formatTime, pickPath } from "../../../lib/utils";
import { verificationTargetOptions } from "../../../lib/verificationTargets";
import { useShell } from "../../../shell";
import type { DraftListItem, DraftShow } from "../../../types";
import { Button, Empty, Field, Icon, Monogram, Note, Pick, Tag } from "../../ui/kit";
import { Verification } from "../Verification";

const DAY = 86_400_000;

function sourceText({ source }: DraftListItem | DraftShow): string {
  return source.kind === "revision" ? `改自 ${source.skill} v${source.version}` : `来自文件夹 ${source.folder}`;
}

export function DraftsTask() {
  const { wb, attempt, toast, skills } = useShell();
  const { drafts, notices } = wb.data.drafts ?? { drafts: [], notices: [] };
  const [open, setOpen] = useState(skills.draft);

  async function importFolder() {
    const folder = await pickPath({ directory: true });
    if (!folder) return;
    await attempt(async () => {
      const draft = await api.importDraft(folder);
      await wb.reload();
      setOpen(draft.id);
      toast(`${draft.id} 已导入为草稿`);
    });
  }

  return (
    <>
      {notices.map((notice) => <Note key={notice.id} tone="amber">{notice.message}</Note>)}
      {wb.cleanedDrafts.map((draft) => <Note key={draft.id}>草稿 {draft.name}（{draft.id}）已过期并清理。</Note>)}
      {drafts.length
        ? (
          <ul className="sm-list">
            {drafts.map((draft) => {
              const left = Math.max(0, Math.ceil((new Date(draft.expiresAt).getTime() - Date.now()) / DAY));
              const shown = open === draft.id;
              return (
                <li className="sm-li-stack" data-draft={draft.id} key={draft.id}>
                  <button aria-expanded={shown} className="sm-row sm-li-toggle" onClick={() => setOpen(shown ? null : draft.id)} type="button">
                    <Monogram name={draft.name} size={32} />
                    <span className="sm-grow">
                      <strong>{draft.name}</strong>
                      <span className="sm-t3 sm-block sm-brk">
                        {sourceText(draft)} · {draft.passedTargets.length ? `已在 ${names(draft.passedTargets)} 通过` : "还没有通过任何工具的验证"}
                      </span>
                    </span>
                    <span className={draft.expiringSoon ? "sm-t3 sm-t-amber" : "sm-t3"} title={`到期 ${formatTime(draft.expiresAt)}`}>剩 {left} 天</span>
                    <Icon icon={shown ? ChevronDown : ChevronRight} />
                  </button>
                  {shown && <DraftDetail id={draft.id} />}
                </li>
              );
            })}
          </ul>
        )
        : <div className="sm-list"><Empty icon={FileText} title="没有草稿">在 Skill 的菜单里选「复制为草稿」就能开始修改。</Empty></div>}
      <div className="sm-gap-top"><Button icon={FolderInput} onClick={() => void importFolder()}>把文件夹导入为草稿…</Button></div>
    </>
  );
}

function DraftDetail({ id }: { id: string }) {
  const { wb, state, refreshAll, openSkill, toast } = useShell();
  const [draft, setDraft] = useState<DraftShow | null>(null);
  const [skill, setSkill] = useState("");
  const [variant, setVariant] = useState("");
  const [targets, setTargets] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setDraft(await api.getDraft(id));
      setError(null);
    } catch (cause) {
      setError(errorText(cause));
    }
  }, [id]);

  useEffect(() => {
    void load();
  }, [load]);

  if (!draft) return error ? <Note tone="red">{error}</Note> : <p className="sm-t3">读取中…</p>;

  const defaults = draft.source.kind === "revision" ? { skill: draft.source.skill, variant: draft.source.variant } : { skill: draft.name, variant: "general" };
  const general = (variant.trim() || defaults.variant) === "general";
  const options = verificationTargetOptions(state.agents.filter((agent) => agent.type === "custom"));

  async function promote() {
    setBusy(true);
    setError(null);
    try {
      const done = await api.promoteDraft(id, skill.trim() || undefined, variant.trim() || undefined, general ? [] : targets);
      await refreshAll();
      toast(`${done.skill} v${done.version} 已入库${done.newSkill || done.newVariant ? "" : "，还不是推荐版本"}`);
      openSkill(done.skill);
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  return (
    <div className="sm-draft">
      <div>
        <p className="sm-t3">在这个目录里修改，改完要重新验证。创建于 {since(draft.createdAt)}，编号 {draft.id}。</p>
        <p className="sm-line">{draft.path}</p>
      </div>
      <details>
        <summary>{draft.files.length} 个文件</summary>
        <div className="sm-diff">{draft.files.map((file) => <span key={file.path}>{file.path}（{fileSize(file.size)}）</span>)}</div>
      </details>
      <div>
        <strong>验证</strong>
        <Verification
          onChanged={async () => {
            await load();
            await wb.reload();
          }}
          records={draft.verifications}
          verify={(target, manual, note) => api.verifyDraft(id, target, manual, note)}
        />
      </div>
      <div className="sm-opts">
        <strong>入库</strong>
        <div className="sm-form">
          <Field disabled={busy} label="Skill 名称" onChange={(event) => setSkill(event.target.value)} placeholder={defaults.skill} value={skill} />
          <Field disabled={busy} label="变体" onChange={(event) => setVariant(event.target.value)} placeholder={defaults.variant} value={variant} />
        </div>
        {!general && (
          <div className="sm-to">
            <span className="sm-t3">这个变体给哪些工具用</span>
            <div className="sm-chips">
              {options.map((option) => (
                <Pick
                  checked={targets.includes(option.value)}
                  disabled={busy}
                  key={option.value}
                  label={option.label}
                  onToggle={() => setTargets((now) => (now.includes(option.value) ? now.filter((item) => item !== option.value) : [...now, option.value]))}
                />
              ))}
            </div>
          </div>
        )}
        {!draft.promotable && <Note tone="amber">还不能入库：{names(draft.blockers)}</Note>}
        {draft.promoted.map((record) => <Tag key={record.revision} tone="ok">已入库 {record.skill} v{record.version}</Tag>)}
        {error && <Note tone="red">{error}</Note>}
        <div><Button disabled={busy || !draft.promotable} kind="main" onClick={() => void promote()}>{busy ? "入库中…" : "入库"}</Button></div>
      </div>
    </div>
  );
}
