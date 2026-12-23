import { useState, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { DatabaseBackup, TriangleAlert } from "lucide-react";
import { api } from "../../api";
import { errorText, names, shortRevision } from "../../lib/text";
import { formatTime } from "../../lib/utils";
import type { MigrationPreview, PreviewNameConflict } from "../../types";
import { TopBar } from "../layout/TopBar";
import { Button, Choice, Note, Tag, Tile } from "../ui/kit";

type Decision = "history" | "variant" | "separate";

const DECISIONS: { value: Decision; title: string; detail: string }[] = [
  { value: "history", title: "并为历史版本", detail: "放进同一个变体，推荐版本不变" },
  { value: "variant", title: "作为新变体", detail: "同一个 Skill 下多一个变体" },
  { value: "separate", title: "作为独立 Skill", detail: "单独入库，不和它合并" },
];

/**
 * 首次启动的旧版数据迁移预览。确认前不上传、不改动任何工具；
 * 同名但内容不同的由本人逐份决定，没选完不能确认。
 */
export function MigrationPreviewView({ preview, error, notice }: { preview?: MigrationPreview; error?: string; notice?: string }) {
  const [decisions, setDecisions] = useState<Record<string, Decision>>({});
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  // 每组第一份固定为通用变体，其余各选一种处理方式。
  const undecided = (preview?.nameConflicts ?? []).flatMap((conflict) => conflict.members).filter((member) => !member.primary && !decisions[member.legacyDirs[0]]).length;

  async function confirm() {
    if (!preview || busy || undecided) return;
    setBusy(true);
    setFailure(null);
    try {
      await api.confirmMigration(preview.previewId, decisions);
      setDone(true);
      await api.restartApp();
    } catch (cause) {
      setFailure(errorText(cause));
      setBusy(false);
    }
  }

  return (
    <main className="sm-sheet">
      <TopBar title="Skills Manager" />
      <div className="sm-page sm-migrate">
        <div className="sm-top">
          <Tile icon={error === undefined ? DatabaseBackup : TriangleAlert} large tone={error === undefined ? undefined : "red"} />
          <div className="sm-grow">
            <h1 className="sm-title">{error === undefined ? "把旧版数据迁移到新版资源库" : "旧版数据备份失败，没有生成迁移预览"}</h1>
            {preview && <p className="sm-t2">确认前不上传任何内容，也不改动任何工具。确认只会初始化本机资源库，装到工具里要另外在变更中心确认。</p>}
          </div>
        </div>
        {notice && <Note>{notice}</Note>}
        {error !== undefined && <Note icon={TriangleAlert} tone="red"><span className="sm-pre">{error}</span></Note>}
        {preview && (
          <>
            <Note>{preview.backup.reused ? "沿用已有的完整备份" : "旧版数据已完整备份"}：<span className="sm-mono sm-brk">{preview.backup.path}</span></Note>
            {preview.nameConflicts.length > 0 && (
              <Section count={undecided ? `还有 ${undecided} 份没选` : "都选好了"} title="同名但内容不同，要你决定">
                {preview.nameConflicts.map((conflict) => (
                  <Conflict conflict={conflict} decisions={decisions} disabled={busy || done} key={conflict.group} onDecide={(dir, decision) => setDecisions((now) => ({ ...now, [dir]: decision }))} />
                ))}
              </Section>
            )}
            <Section count={`${preview.skills.length} 个`} title="会迁移的 Skill">
              {preview.skills.length > 0 && (
                <ul className="sm-list">
                  {preview.skills.map((skill) => (
                    <li key={skill.legacyDir}>
                      <span className="sm-grow">
                        <span className="sm-row sm-wrap">
                          <strong className="sm-brk">{skill.skill ?? skill.legacyDir}</strong>
                          <span className="sm-ver">{skill.versionInferred ? `没标版本，按 ${skill.version}` : skill.version}</span>
                          {skill.skill === null && <Tag tone="amber">同名待决定（组 {skill.pendingGroup}）</Tag>}
                          {skill.variant && skill.variant !== "general" && <Tag>变体 {skill.variant}</Tag>}
                        </span>
                        <span className="sm-t3 sm-block sm-brk">旧目录 {skill.legacyDir} · 修订 {shortRevision(skill.revision)}{skill.source ? ` · 来源 ${skill.source.sourceUrl}` : ""}</span>
                        {skill.mergedWith.length > 0 && <span className="sm-t3 sm-block sm-brk">和 {names(skill.mergedWith)} 内容相同，合并为同一份</span>}
                        {!!skill.materializedLinks?.length && <span className="sm-t3 sm-block sm-brk">里面的链接会复制成普通文件，旧目录里的原链接不动：{names(skill.materializedLinks.map((link) => link.path))}</span>}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </Section>
            <Section count={`${preview.categories.length} 条`} title="旧标签变成分类（锁定）">
              {preview.categories.length > 0 && <div className="sm-chips">{preview.categories.map((item, index) => <Tag key={index} title={`旧标签 ${item.legacyTag}`}>{item.legacySkill} → {item.category}</Tag>)}</div>}
            </Section>
            <Section count={`${preview.harnessTags.length} 个工具`} title="工具的标签留在本机，不关联分类">
              {preview.harnessTags.length > 0 && <ul className="sm-plain">{preview.harnessTags.map((item) => <li className="sm-brk" key={item.harness}><strong>{item.harness}</strong> {names(item.tags)}</li>)}</ul>}
            </Section>
            {preview.unrecognized.length > 0 && (
              <Section count={`${preview.unrecognized.length} 项`} title="认不出来的内容，原样留在备份里">
                <ul className="sm-plain">{preview.unrecognized.map((item, index) => <li className="sm-brk" key={index}>{item.item}：{item.reason}<span className="sm-t3 sm-mono sm-block">{item.path}</span></li>)}</ul>
              </Section>
            )}
          </>
        )}
        {failure && <Note tone="red"><span className="sm-pre">{failure}</span></Note>}
      </div>
      <footer className="sm-migrate-foot">
        <span className="sm-grow sm-t3" role="status">{done ? "迁移完成，正在进入正常界面…" : undecided ? `还有 ${undecided} 份同名的 Skill 没选怎么处理` : preview ? "迁移后可以在设置里回退到旧版数据" : ""}</span>
        <Button disabled={busy} onClick={() => void getCurrentWindow().close()}>取消并退出</Button>
        {preview && <Button disabled={busy || done || undecided > 0} kind="main" onClick={() => void confirm()}>{busy ? "正在迁移…" : "确认迁移"}</Button>}
      </footer>
    </main>
  );
}

function Section({ title, count, children }: { title: string; count: string; children: ReactNode }) {
  return (
    <section>
      <div className="sm-sect sm-sect-tight"><h2>{title}</h2><span className="sm-t3">{count}</span></div>
      {children}
    </section>
  );
}

function Conflict({ conflict, decisions, disabled, onDecide }: {
  conflict: PreviewNameConflict;
  decisions: Record<string, Decision>;
  disabled: boolean;
  onDecide: (dir: string, decision: Decision) => void;
}) {
  return (
    <article className="sm-req" data-conflict-group={conflict.group}>
      <h3>{conflict.title}</h3>
      {conflict.members.map((member) => {
        const dir = member.legacyDirs[0];
        const diff = conflict.diffs.find((entry) => member.legacyDirs.includes(entry.otherLegacyDir));
        return (
          <div className="sm-opts" key={member.revision}>
            <div>
              <span className="sm-row sm-wrap"><strong className="sm-brk">{names(member.legacyDirs)}</strong><span className="sm-ver">{member.versionInferred ? `没标版本，按 ${member.version}` : member.version}</span>{member.primary && <Tag tone="main">固定为通用变体</Tag>}</span>
              {member.sources.map((source) => (
                <span className="sm-t3 sm-block sm-brk" key={source.legacyDir}>
                  {source.legacyPath} · 来源 {source.source?.sourceUrl ?? "没有记录"} · 修改于 {source.modifiedAt ? formatTime(source.modifiedAt) : "未知"}
                </span>
              ))}
            </div>
            {diff && (
              <div className="sm-compare-old">
                <span className="sm-t3">和第一份相比</span>
                <div className="sm-diff">
                  {diff.added.map((path) => <span key={`+${path}`}>+ {path}</span>)}
                  {diff.removed.map((path) => <span key={`-${path}`}>- {path}</span>)}
                </div>
                {diff.modified.map((file) => (
                  <details key={file.path}><summary><code>~ {file.path}</code> {file.summary}</summary>{file.lineDiff && <pre className="sm-line sm-raw">{file.lineDiff}</pre>}</details>
                ))}
              </div>
            )}
            {!member.primary && (
              <div aria-label={`${dir} 怎么处理`} className="sm-opts sm-three" role="radiogroup">
                {DECISIONS.map((option) => <Choice checked={decisions[dir] === option.value} detail={option.detail} disabled={disabled} key={option.value} onSelect={() => onDecide(dir, option.value)} title={option.title} />)}
              </div>
            )}
          </div>
        );
      })}
    </article>
  );
}
