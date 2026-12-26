import { useState } from "react";
import { PencilLine, Tags, Trash2 } from "lucide-react";
import { api } from "../../api";
import { useAhead } from "../../hooks/useAhead";
import { errorText, names } from "../../lib/text";
import { useShell } from "../../shell";
import type { CategoryCount, CategoryDeleteImpact } from "../../types";
import { Button, Field, IconButton } from "../ui/kit";
import { Dialog } from "../ui/Layer";

const NONE: CategoryCount[] = [];

/** 新增、改名和删除分类。删除前先问后端会影响什么，再由本人确认。 */
export function CategoriesDialog({ onClose }: { onClose: () => void }) {
  const { wb, refreshCategories, setSkills, toast } = useShell();
  const [fresh, setFresh] = useState("");
  const [editing, setEditing] = useState<{ name: string; draft: string } | null>(null);
  const [deleting, setDeleting] = useState<{ name: string; impact: CategoryDeleteImpact } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [categories, show] = useAhead(wb.data.categories?.categories ?? NONE);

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

  /** 已经写好：先按改好的显示，再到后台重新读。 */
  const saved = (text: string, update: (shown: CategoryCount[]) => CategoryCount[]) => {
    show(update);
    toast(text);
    return refreshCategories();
  };

  const add = () => run(async () => {
    const name = fresh.trim();
    await api.addLibraryCategory(name);
    setFresh("");
    void saved(`已新建「${name}」`, (current) => [...current, { name, skillCount: 0, lockedSkillCount: 0 }]);
  });
  const rename = (from: string, to: string) => run(async () => {
    if (from === to) {
      setEditing(null);
      return;
    }
    await api.renameLibraryCategory(from, to);
    setEditing(null);
    void saved(`「${from}」已改名为「${to}」`, (current) => current.map((category) => (category.name === from ? { ...category, name: to } : category))).then((read) => {
      // 新名字读到之后筛选才跟过去；这期间改看了别的分类就不动它。
      if (read) setSkills((current) => (current.filter.kind === "category" && current.filter.name === from ? { filter: { kind: "category", name: to } } : {}));
    });
  });
  const remove = (name: string, confirmed: boolean) => run(async () => {
    const outcome = await api.deleteLibraryCategory(name, confirmed);
    if (outcome.status === "confirmationRequired") {
      setDeleting({ name, impact: outcome.impact });
      return;
    }
    setDeleting(null);
    setSkills((current) => (current.filter.kind === "category" && current.filter.name === name ? { filter: { kind: "all" } } : {}));
    void saved(`已删除「${name}」`, (current) => current.filter((category) => category.name !== name));
  });

  return (
    <Dialog
      footer={<Button kind="main" onClick={onClose}>完成</Button>}
      icon={Tags}
      onClose={onClose}
      sub="分类决定每个工具应该装哪些 Skill。改名会同步到所有 Skill。"
      title="管理分类"
    >
      <ul className="sm-targets">
        {categories.map((category) => (
          <li data-category={category.name} key={category.name}>
            {deleting?.name === category.name ? (
              <div className="sm-grow sm-danger-row">
                <p className="sm-brk">
                  {deleting.impact.skills.length
                    ? `这些 Skill 会去掉这个分类：${names(deleting.impact.skills.map((skill) => skill.name + (skill.locked ? "（已锁定）" : "")))}。`
                    : "这个分类是空的。"}
                  {deleting.impact.becomesUncategorized.length > 0 && `之后变为待分类：${names(deleting.impact.becomesUncategorized)}。`}
                  {deleting.impact.linkedHarnesses.length > 0 && `${names(deleting.impact.linkedHarnesses)} 不再按它安装。`}
                  Skill 本身不会删除。
                </p>
                <div className="sm-row">
                  <Button disabled={busy} kind="red" onClick={() => void remove(category.name, true)} small>删除「{category.name}」</Button>
                  <Button disabled={busy} onClick={() => setDeleting(null)} small>取消</Button>
                </div>
              </div>
            ) : editing?.name === category.name ? (
              <form
                className="sm-row sm-grow"
                onSubmit={(event) => {
                  event.preventDefault();
                  if (editing.draft.trim()) void rename(category.name, editing.draft.trim());
                }}
              >
                <input
                  aria-label={`${category.name} 的新名字`}
                  autoFocus
                  className="sm-input sm-grow"
                  onChange={(event) => setEditing({ name: category.name, draft: event.target.value })}
                  value={editing.draft}
                />
                <Button disabled={busy} onClick={() => setEditing(null)} small>取消</Button>
                <Button disabled={busy || !editing.draft.trim()} kind="main" small type="submit">保存</Button>
              </form>
            ) : (
              <>
                <strong className="sm-grow sm-cut" title={category.name}>{category.name}</strong>
                <span className="sm-t3">{category.skillCount} 个 Skill{category.lockedSkillCount ? `，${category.lockedSkillCount} 个已锁定` : ""}</span>
                <IconButton
                  disabled={busy}
                  icon={PencilLine}
                  label={`重命名 ${category.name}`}
                  onClick={() => {
                    setDeleting(null);
                    setEditing({ name: category.name, draft: category.name });
                  }}
                />
                <IconButton disabled={busy} icon={Trash2} label={`删除 ${category.name}…`} onClick={() => void remove(category.name, false)} />
              </>
            )}
          </li>
        ))}
        {!categories.length && <li className="sm-t3">还没有分类。</li>}
      </ul>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (fresh.trim()) void add();
        }}
      >
        <Field
          action={<Button disabled={busy || !fresh.trim()} kind="tint" type="submit">添加</Button>}
          error={error}
          label="新分类"
          onChange={(event) => setFresh(event.target.value)}
          placeholder="例如 测试"
          value={fresh}
        />
      </form>
    </Dialog>
  );
}
