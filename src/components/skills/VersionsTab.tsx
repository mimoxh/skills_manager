import { useState } from "react";
import { FileText, ShieldAlert, Star, Trash2 } from "lucide-react";
import { api } from "../../api";
import { names, originLabel, shortRevision } from "../../lib/text";
import { cx, formatTime } from "../../lib/utils";
import { useShell } from "../../shell";
import type { LibraryRevisionEntry, LibrarySkillEntry, LibraryVariantEntry, LibraryVersionEntry } from "../../types";
import { Button, IconButton, Tag } from "../ui/kit";
import { DangerDialog } from "../ui/Layer";
import { Menu } from "../ui/Menu";
import { useCopyDraft } from "./SkillDetail";

interface Removal {
  variant: string;
  version?: string;
}

/** 每个变体一条时间线。推荐版本不能删除，先改选别的版本。 */
export function VersionsTab({ skill }: { skill: LibrarySkillEntry }) {
  const { attempt, refreshAll, toast } = useShell();
  const copyDraft = useCopyDraft();
  const [removal, setRemoval] = useState<Removal | null>(null);
  const [busy, setBusy] = useState(false);

  async function recommend(variant: string, version: string, revision: string) {
    setBusy(true);
    await attempt(async () => {
      await api.setLibraryRecommended(skill.name, variant, version, revision);
      await refreshAll();
    }, `推荐版本换成 v${version}，执行变更后才会更新工具`);
    setBusy(false);
  }

  async function remove(target: Removal) {
    setBusy(true);
    const done = await attempt(async () => {
      await api.deleteLibraryItem(skill.name, target.variant, target.version);
      await refreshAll();
    });
    setBusy(false);
    if (!done) return;
    setRemoval(null);
    toast(`${target.version ? `v${target.version}` : `变体 ${target.variant}`} 已移入回收站，30 天内可以恢复`);
  }

  return (
    <>
      {skill.variants.map((variant) => (
        <section data-variant={variant.name} key={variant.name}>
          <div className="sm-sect sm-sect-tight">
            <h2>{variant.name}</h2>
            <span className="sm-t3 sm-cut">
              {variant.targets.length ? `只给 ${names(variant.targets)}` : "通用"}
              {variant.recommended && ` · ${variant.recommended.mode === "auto" ? "首个版本自动推荐" : `${formatTime(variant.recommended.setAt)} 手动改选`}`}
            </span>
            <span className="sm-grow" />
            {skill.variants.length > 1 && <IconButton icon={Trash2} label={`删除变体 ${variant.name}…`} onClick={() => setRemoval({ variant: variant.name })} />}
          </div>
          <ol className="sm-vers">
            {variant.versions.flatMap((version) =>
              version.revisions.map((revision) => (
                <Revision
                  busy={busy}
                  key={revision.revision}
                  onCopy={() => void copyDraft(revision.revision)}
                  onRecommend={() => void recommend(variant.name, version.version, revision.revision)}
                  onRemove={() => setRemoval({ variant: variant.name, version: version.version })}
                  revision={revision}
                  variant={variant}
                  version={version}
                />
              )))}
          </ol>
        </section>
      ))}
      {removal && (
        <DangerDialog
          busy={busy}
          confirmLabel="移入回收站"
          icon={Trash2}
          onClose={() => setRemoval(null)}
          onConfirm={() => void remove(removal)}
          title={removal.version ? `删除 ${skill.name} / ${removal.variant} 的 v${removal.version}？` : `删除 ${skill.name} 的 ${removal.variant} 变体？`}
        >
          <p>{removal.version ? "这个版本" : "这个变体的所有版本"}会移入回收站，30 天内可以恢复。已经安装的内容不变。</p>
        </DangerDialog>
      )}
    </>
  );
}

function Revision({ variant, version, revision, busy, onRecommend, onRemove, onCopy }: {
  variant: LibraryVariantEntry;
  version: LibraryVersionEntry;
  revision: LibraryRevisionEntry;
  busy: boolean;
  onRecommend: () => void;
  onRemove: () => void;
  onCopy: () => void;
}) {
  const [full, setFull] = useState(false);
  const recommended = variant.recommended?.revision === revision.revision;
  // 同一版本号下只要有一份是推荐的，整个版本都不能删。
  const locked = version.revisions.some((entry) => entry.revision === variant.recommended?.revision);
  return (
    <li className={cx(recommended && "sm-now")} data-version={version.version}>
      <div className="sm-row">
        <strong>v{version.version}</strong>
        {version.versionInferred && <Tag title="SKILL.md 没写版本号，由程序推断">推断</Tag>}
        {recommended && <Tag icon={Star} tone="main">推荐</Tag>}
        {revision.integrity === "ok" ? <Tag tone="ok">完整</Tag> : <Tag tone="red">{revision.integrity === "mismatch" ? "指纹不符，不可分发" : "修订缺失，不可分发"}</Tag>}
        {revision.writeProtected === false && revision.integrity !== "missing" && (
          <Tag icon={ShieldAlert} title="有文件或目录没能设为只读（例如所在磁盘不支持权限，或文件另有硬链接）。请不要直接修改，要改请新建草稿。" tone="amber">未完全只读</Tag>
        )}
        <span className="sm-grow" />
        <span className="sm-t3 sm-num" title={revision.importedAt}>{formatTime(revision.importedAt)}</span>
        {!recommended && <Button disabled={busy || revision.integrity !== "ok"} onClick={onRecommend} small>设为推荐</Button>}
        <Menu
          items={[
            { icon: FileText, label: "复制为草稿", disabled: busy, onSelect: onCopy },
            {
              icon: Trash2, label: "删除版本…", danger: true, disabled: busy || locked,
              title: locked ? "推荐版本不能删除，先把推荐换到别的版本" : undefined, onSelect: onRemove,
            },
          ]}
          label={`v${version.version} 的操作`}
        />
      </div>
      <button className="sm-fp" onClick={() => setFull((shown) => !shown)} title={full ? "收起指纹" : "显示完整指纹"} type="button">
        {full ? revision.revision : `sha256:${shortRevision(revision.revision)}…`}
      </button>
      {revision.origins.map((origin, index) => <p className="sm-t3 sm-brk" key={index}>{originLabel(origin)}</p>)}
      {revision.distributableTo && (
        <p className="sm-t3 sm-brk">{revision.distributableTo.length ? `已通过验证，可分发到 ${names(revision.distributableTo)}` : "还没有通过任何工具的验证，暂不能分发"}</p>
      )}
      {!!revision.pendingTargets?.length && (
        <p className="sm-t3 sm-t-amber sm-brk">待补验：{names(revision.pendingTargets.map((entry) => entry.targetName + (entry.targetConfigured ? "" : "（本机未配置）")))}</p>
      )}
    </li>
  );
}
