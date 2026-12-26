import { useCallback, useEffect, useState } from "react";
import { FileText, LockOpen, Tag as TagIcon, Trash2, TriangleAlert } from "lucide-react";
import { api } from "../../api";
import { errorText, names } from "../../lib/text";
import { useShell } from "../../shell";
import type { LibrarySkillEntry } from "../../types";
import { Button, Monogram, Note, Tabs } from "../ui/kit";
import { Loading } from "../ui/Loading";
import { DangerDialog } from "../ui/Layer";
import { Menu } from "../ui/Menu";
import { HistoryTab } from "./HistoryTab";
import { generalVariant, integrityFlag, recommendedVersion } from "./model";
import { OverviewTab } from "./OverviewTab";
import { TaggingDialog } from "./TaggingDialog";
import { VerifyTab } from "./VerifyTab";
import { VersionsTab } from "./VersionsTab";

type Tab = "spread" | "versions" | "verify" | "history";

const TABS: { value: Tab; label: string }[] = [
  { value: "spread", label: "概览与分发" },
  { value: "versions", label: "变体与版本" },
  { value: "verify", label: "验证与文件" },
  { value: "history", label: "历史" },
];

/** 切换 Skill 时停在同一个分页上。 */
let lastTab: Tab = "spread";

/** 复制成草稿并转到草稿页；列表里会选中刚建的这份。 */
export function useCopyDraft() {
  const { attempt, setSkills, wb } = useShell();
  return (revision: string) =>
    attempt(async () => {
      const draft = await api.createDraft(revision);
      await wb.reload();
      setSkills({ task: "drafts", draft: draft.id });
    }, "已复制为草稿，原版不会改动");
}

export function SkillDetail({ name, onUpdate }: { name: string; onUpdate: () => void }) {
  const { wb, attempt, refreshAll, refreshCategories, setSkills, toast } = useShell();
  const copyDraft = useCopyDraft();
  const [tab, setTabState] = useState<Tab>(lastTab);
  const [detail, setDetail] = useState<LibrarySkillEntry | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tagging, setTagging] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [busy, setBusy] = useState(false);

  const reload = useCallback(async () => {
    try {
      setDetail(await api.getLibrarySkill(name));
      setError(null);
    } catch (cause) {
      setError(errorText(cause));
    }
  }, [name]);

  // 资源库重新读取后，详情也跟着换。
  useEffect(() => {
    void reload();
  }, [reload, wb.data.library]);

  if (error && !detail) return <Note icon={TriangleAlert} tone="red">{error}</Note>;
  if (!detail) return <Loading text="正在读取详情…" />;

  const updates = wb.changes.filter((change) => change.name === name && change.action === "update" && change.selectable && change.source !== "mcp" && change.source !== "maintenance").length;
  const recommended = generalVariant(detail)?.recommended;
  const flag = integrityFlag(detail);
  const installedIn = [...new Set([...(wb.data.installs?.installs ?? []), ...(wb.data.installs?.localCopies ?? [])].filter((install) => install.skill === name).map((install) => install.targetName))];
  const setTab = (next: Tab) => {
    lastTab = next;
    setTabState(next);
  };

  async function remove() {
    setBusy(true);
    const done = await attempt(async () => {
      await api.deleteLibraryItem(name);
      setSkills({ skill: null });
      await refreshAll();
    });
    setBusy(false);
    if (!done) return;
    setRemoving(false);
    toast(`${name} 已移入回收站，30 天内可以恢复`);
  }

  return (
    <>
      <div className="sm-row sm-skill-head">
        <Monogram name={name} size={46} />
        <div className="sm-grow">
          <h2 className="sm-name sm-cut" title={name}>{name}</h2>
          <p className="sm-t3">
            {names(detail.categories.map((category) => category.name)) || "待分类"}
            {detail.categoriesLocked && " · 分类已锁定"} · {recommendedVersion(detail) ? `推荐 v${recommendedVersion(detail)}` : "没有推荐版本"}
          </p>
        </div>
        {updates > 0 && <Button kind="main" onClick={onUpdate}>{`更新 ${updates} 处`}</Button>}
        <Menu
          items={[
            { icon: TagIcon, label: "改分类", onSelect: () => setTagging(true) },
            detail.categoriesLocked && {
              icon: LockOpen,
              label: "解除分类锁定",
              onSelect: () => void attempt(async () => {
                await api.unlockLibrarySkillCategories(name);
                void refreshCategories();
              }, `${name} 的分类已解除锁定，AI 可以重新建议`),
            },
            recommended && { icon: FileText, label: "复制为草稿", onSelect: () => void copyDraft(recommended.revision) },
            { icon: Trash2, label: "删除 Skill…", danger: true, onSelect: () => setRemoving(true) },
          ]}
        />
      </div>
      {flag && (
        <div className="sm-gap-top">
          <Note icon={TriangleAlert} tone="red">
            {flag.blocking
              ? `推荐版本${flag.label === "指纹不符" ? "的内容和入库时的指纹不符" : "的内容缺失"}，已停止分发。可以换一个推荐版本，或处理被改动的内容。`
              : `有历史版本${flag.label}，不能分发；推荐版本不受影响。`}
            {flag.label === "指纹不符" && <div className="sm-note-act"><Button onClick={() => setSkills({ task: "edits" })} small>处理被改动的内容</Button></div>}
          </Note>
        </div>
      )}
      <Tabs label="Skill 详情" onChange={setTab} tabs={TABS} value={tab} />
      {tab === "spread" && <OverviewTab skill={detail} />}
      {tab === "versions" && <VersionsTab skill={detail} />}
      {tab === "verify" && <VerifyTab onChanged={reload} skill={detail} />}
      {tab === "history" && <HistoryTab skill={detail} />}
      {tagging && <TaggingDialog onClose={() => setTagging(false)} skill={detail} />}
      {removing && (
        <DangerDialog busy={busy} confirmLabel="移入回收站" icon={Trash2} onClose={() => setRemoving(false)} onConfirm={() => void remove()} title={`删除 ${name}？`}>
          <p>会移入资源库回收站，30 天内可以恢复。</p>
          {installedIn.length > 0 && <p className="sm-t2">{names(installedIn)} 里已有的内容不变，要卸载需另外处理。</p>}
        </DangerDialog>
      )}
    </>
  );
}
