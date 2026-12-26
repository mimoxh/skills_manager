import { useState } from "react";
import { Tag as TagIcon } from "lucide-react";
import { api } from "../../api";
import { errorText, names } from "../../lib/text";
import { useShell } from "../../shell";
import type { LibrarySkillEntry } from "../../types";
import { Button, Field, Pick } from "../ui/kit";
import { Dialog } from "../ui/Layer";

/** 手动设置分类；保存后锁定，AI 分类不会再改。 */
export function TaggingDialog({ skill, onClose }: { skill: { name: string; categories: LibrarySkillEntry["categories"] }; onClose: () => void }) {
  const { wb, refreshCategories, toast } = useShell();
  const [chosen, setChosen] = useState(() => skill.categories.map((category) => category.name));
  const [fresh, setFresh] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const categories = wb.data.categories?.categories.map((category) => category.name) ?? [];
  const all = [...categories, ...chosen.filter((name) => !categories.includes(name))];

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

  const add = () => run(async () => {
    const name = fresh.trim();
    await api.addLibraryCategory(name);
    setChosen((current) => [...current, name]);
    setFresh("");
    toast(`已新建「${name}」`);
    void refreshCategories();
  });
  const save = () => run(async () => {
    await api.setLibrarySkillCategories(skill.name, chosen);
    toast(chosen.length ? `${skill.name} 已放进${names(chosen.map((name) => `「${name}」`))}并锁定` : `${skill.name} 回到待分类`);
    onClose();
    void refreshCategories();
  });

  return (
    <Dialog
      footer={
        <>
          <Button disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy} kind="main" onClick={() => void save()}>{chosen.length ? "保存并锁定" : "清空为待分类"}</Button>
        </>
      }
      icon={TagIcon}
      onClose={onClose}
      sub="手动设置后会锁定，AI 分类不会再改它。"
      title={`${skill.name} 放进哪些分类`}
    >
      <div className="sm-chips">
        {all.map((name) => (
          <Pick
            checked={chosen.includes(name)}
            disabled={busy}
            key={name}
            label={name}
            onToggle={() => setChosen((current) => (current.includes(name) ? current.filter((item) => item !== name) : [...current, name]))}
          />
        ))}
      </div>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (fresh.trim()) void add();
        }}
      >
        <Field
          action={<Button disabled={busy || !fresh.trim()} kind="tint" type="submit">添加</Button>}
          error={error}
          label="新建分类"
          onChange={(event) => setFresh(event.target.value)}
          placeholder="例如 测试"
          value={fresh}
        />
      </form>
    </Dialog>
  );
}
