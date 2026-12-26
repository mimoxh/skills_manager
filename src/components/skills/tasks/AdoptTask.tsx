import { useCallback, useEffect, useState } from "react";
import { CircleCheck, RefreshCw, TriangleAlert } from "lucide-react";
import { api } from "../../../api";
import { errorText, names } from "../../../lib/text";
import { useShell } from "../../../shell";
import type { CompareItem, HarnessScan, HarnessSkill } from "../../../types";
import { RegisterPanel } from "../../changes/RegisterPanel";
import { Loading } from "../../ui/Loading";
import { Button, Choice, Empty, Note, Tag } from "../../ui/kit";
import { DependencyNote } from "./DependencyNote";
import { EMPTY_CHOICE, SameName, decisionOf, defaultHistory, type SameNameState } from "./SameName";

export function AdoptTask() {
  const { refreshAll, toast } = useShell();
  const [scan, setScan] = useState<HarnessScan | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [choices, setChoices] = useState<Record<string, SameNameState>>({});
  const [diffs, setDiffs] = useState<Record<string, CompareItem>>({});
  const [comparing, setComparing] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const read = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      setScan(await api.scanHarnessSkills());
      setDiffs({});
      setChoices({});
    } catch (cause) {
      setScan(null);
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    void read();
  }, [read]);

  const choose = (id: string, update: Partial<SameNameState>) =>
    setChoices((now) => ({ ...now, [id]: { ...EMPTY_CHOICE, ...now[id], ...update } }));
  const sameName = (skill: HarnessSkill) => Boolean(skill.existingSkill) && !skill.inLibrary;

  async function compare(skill: HarnessSkill) {
    const source = skill.copies[0]?.path;
    if (!source) return;
    setComparing(skill.id);
    try {
      const { items } = await api.compareLibraryImport(source, ["."]);
      const item = items.find((entry) => entry.path === ".") ?? items[0];
      if (!item) throw new Error(`比较结果里没有 ${source}`);
      setDiffs((now) => ({ ...now, [skill.id]: item }));
      choose(skill.id, { history: defaultHistory(item) });
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setComparing(null);
    }
  }

  async function adopt() {
    setBusy(true);
    setError(null);
    try {
      const outcome = await api.takeOverHarnessSkills(picked, picked.flatMap((id) => decisionOf(id, choices[id])));
      await refreshAll();
      // 外部链接登记不了，接管只收进内容，不能说还差一步。
      const waiting = outcome.imported.some((item) => !item.copies.length || item.copies.some((copy) => copy.status !== "externalLink"));
      if (outcome.imported.length) toast(`已接管 ${names(outcome.imported.map((item) => item.skill))}；原件不动。${waiting ? "接下来登记，才由资源库管理更新和卸载" : "工具里的是外部链接，继续只读显示"}`);
      setPicked(outcome.pending.map((item) => item.id));
      await read();
    } catch (cause) {
      setError(errorText(cause));
      setBusy(false);
    }
  }

  const undecided = picked.filter((id) => {
    const skill = scan?.skills.find((item) => item.id === id);
    return skill && sameName(skill) && !choices[id]?.choice && !diffs[id]?.identical;
  });
  // 只剩外部链接的不用接管：原件在别处，这里只读显示。
  const skills = scan?.skills.filter((skill) => skill.copies.some((copy) => copy.status !== "externalLink")) ?? [];
  const links = (scan?.skills.length ?? 0) - skills.length;
  const problems = scan?.harnesses.filter((harness) => harness.message) ?? [];

  if (!scan && busy) return <Loading text="正在扫描各工具的目录…" />;
  return (
    <>
      {error && <Note tone="red">{error}</Note>}
      {problems.map((harness) => <Note icon={TriangleAlert} key={harness.id} tone="amber">{harness.name}：{harness.message}</Note>)}
      {scan?.warnings.map((warning) => <Note icon={TriangleAlert} key={warning} tone="amber">{warning}</Note>)}
      <RegisterPanel brief />
      {scan && !skills.length && <Empty icon={CircleCheck} title="没有要接管的">{links ? `另有 ${links} 个是外部链接，只读显示，原件和链接都不动。` : "工具目录里的 Skill 都已经在资源库里。"}</Empty>}
      <div className="sm-opts">
        {skills.map((skill) => {
          const checked = picked.includes(skill.id);
          return (
            <div className="sm-opts" key={skill.id}>
              <Choice
                checked={checked}
                data-adopt={skill.id}
                detail={
                  <>
                    {skill.description ?? "没有简介"} · 在 {names(skill.harnesses.map((harness) => harness.name))}
                    {skill.copies.map((copy) => <span className="sm-block sm-mono sm-brk" key={`${copy.harness}/${copy.path}`}>{copy.path}{copy.link ? ` → ${copy.link}` : ""}{copy.status === "externalLink" && <Tag>外部链接，只读</Tag>}</span>)}
                    <DependencyNote again="重新扫描" list={skill.dependencies} />
                    {(skill.inLibrary || skill.copies.some((copy) => copy.status === "pendingConfirmation")) && (
                      <span className="sm-row">
                        {skill.inLibrary && <Tag tone="ok">资源库已有相同内容</Tag>}
                        {skill.copies.some((copy) => copy.status === "pendingConfirmation") && <Tag tone="amber">已接管，待登记</Tag>}
                      </span>
                    )}
                  </>
                }
                disabled={busy}
                kind="checkbox"
                onSelect={() => setPicked((now) => (checked ? now.filter((id) => id !== skill.id) : [...now, skill.id]))}
                title={`${skill.name}${skill.version ? ` v${skill.version}` : ""}`}
              />
              {checked && sameName(skill) && (
                <SameName
                  diff={diffs[skill.id]}
                  label={skill.name}
                  loading={comparing === skill.id}
                  onChange={(update) => choose(skill.id, update)}
                  onCompare={() => void compare(skill)}
                  state={choices[skill.id] ?? EMPTY_CHOICE}
                />
              )}
            </div>
          );
        })}
      </div>
      <div className="sm-row sm-gap-top">
        {skills.length > 0 && (
          <Button disabled={busy || !picked.length || undecided.length > 0} kind="main" onClick={() => void adopt()}>{busy ? "处理中…" : `接管所选 ${picked.length} 个`}</Button>
        )}
        <Button disabled={busy} icon={RefreshCw} onClick={() => void read()}>重新扫描</Button>
        {undecided.length > 0 && <span className="sm-t3">同名的 Skill 要先选怎么处理</span>}
      </div>
    </>
  );
}
