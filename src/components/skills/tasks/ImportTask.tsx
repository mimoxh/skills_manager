import { useState } from "react";
import { TriangleAlert } from "lucide-react";
import { api } from "../../../api";
import { errorText, names } from "../../../lib/text";
import { pickPath } from "../../../lib/utils";
import { useShell } from "../../../shell";
import type { CompareItem, ImportScan } from "../../../types";
import { Button, Choice, Field, Note, Seg } from "../../ui/kit";
import { DependencyNote } from "./DependencyNote";
import { EMPTY_CHOICE, SameName, decisionOf, defaultHistory, type SameNameState } from "./SameName";

type Kind = "folder" | "zip" | "git";

const KINDS: { value: Kind; label: string; field: string; hint: string }[] = [
  { value: "folder", label: "文件夹", field: "文件夹路径", hint: "可以是一个 Skill，也可以是放着多个 Skill 的目录" },
  { value: "zip", label: "ZIP 文件", field: "ZIP 文件路径", hint: "" },
  { value: "git", label: "Git 仓库", field: "仓库地址，可以带 /tree/分支/子目录", hint: "https://github.com/…" },
];

export function ImportTask() {
  const { refreshAll, setSkills, toast } = useShell();
  const [kind, setKind] = useState<Kind>("folder");
  const [source, setSource] = useState("");
  const [scan, setScan] = useState<ImportScan | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [choices, setChoices] = useState<Record<string, SameNameState>>({});
  const [diffs, setDiffs] = useState<Record<string, CompareItem>>({});
  const [comparing, setComparing] = useState<string | null>(null);
  const [busy, setBusy] = useState<"scan" | "import" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [waiting, setWaiting] = useState<string[]>([]);
  const current = KINDS.find((item) => item.value === kind)!;

  function reset(next: string) {
    setSource(next);
    setScan(null);
    setPicked([]);
    setChoices({});
    setDiffs({});
    setWaiting([]);
    setError(null);
  }

  async function read(from = source.trim()) {
    if (!from) return;
    setBusy("scan");
    setError(null);
    try {
      const next = await api.scanLibraryImport(from);
      setScan(next);
      setDiffs({});
      setChoices({});
      setWaiting([]);
      // 全新的默认勾上；同名的要本人决定，不替你勾；带大依赖目录的也由本人决定。
      setPicked(next.skills.filter((skill) => !skill.existingSkill && !skill.dependencies?.length).map((skill) => skill.path));
    } catch (cause) {
      setScan(null);
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  async function browse() {
    const path = await pickPath(kind === "folder" ? { directory: true } : { filters: [{ name: "ZIP", extensions: ["zip"] }] });
    if (!path) return;
    reset(path);
    await read(path);
  }

  async function compare(path: string) {
    setComparing(path);
    try {
      const { items } = await api.compareLibraryImport(source.trim(), [path]);
      const item = items.find((entry) => entry.path === path);
      if (!item) throw new Error(`比较结果里没有 ${path}`);
      setDiffs((now) => ({ ...now, [path]: item }));
      choose(path, { history: defaultHistory(item) });
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setComparing(null);
    }
  }

  const choose = (path: string, update: Partial<SameNameState>) =>
    setChoices((now) => ({ ...now, [path]: { ...EMPTY_CHOICE, ...now[path], ...update } }));

  async function importPicked() {
    setBusy("import");
    setError(null);
    try {
      const from = source.trim();
      const outcome = await api.importLibrarySkills(from, picked, picked.flatMap((path) => decisionOf(path, choices[path])));
      await refreshAll();
      const done = outcome.imported.map((item) => item.skill);
      if (done.length) toast(`已导入 ${names(done)}，通过验证后可以分发`);
      if (!outcome.pending.length) {
        setSkills({ task: null, filter: { kind: "all" }, skill: done[0] ?? null });
        return;
      }
      const left = outcome.pending.map((item) => item.path);
      setWaiting(left);
      setPicked(left);
      setScan(await api.scanLibraryImport(from));
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  // 同名的要么还没选处理方式（后端会退回来等决定），要么内容相同不用选。
  const undecided = picked.filter((path) => {
    const skill = scan?.skills.find((item) => item.path === path);
    return skill?.existingSkill && !choices[path]?.choice && !diffs[path]?.identical;
  });

  return (
    <>
      <Seg
        label="来源"
        onChange={(next) => {
          setKind(next);
          reset("");
        }}
        options={KINDS}
        value={kind}
      />
      <form
        className="sm-fill sm-gap-top"
        onSubmit={(event) => {
          event.preventDefault();
          void read();
        }}
      >
        <Field label={current.field} onChange={(event) => reset(event.target.value)} placeholder={current.hint} value={source} />
        {kind !== "git" && <Button disabled={busy !== null} onClick={() => void browse()}>浏览…</Button>}
        <Button disabled={busy !== null || !source.trim()} kind={scan ? "line" : "main"} type="submit">{busy === "scan" ? "读取中…" : scan ? "重新读取" : "读取"}</Button>
      </form>
      {error && <Note tone="red">{error}</Note>}
      {waiting.length > 0 && <Note icon={TriangleAlert} tone="amber">{waiting.length} 个同名的 Skill 还没入库，先选怎么处理。</Note>}
      {scan && (
        <>
          <div className="sm-sect sm-sect-tight">
            <h2>找到 {scan.skills.length} 个 Skill</h2>
            {scan.source.kind === "git" && <span className="sm-t3 sm-cut">{scan.source.ref ?? "默认分支"} · {scan.source.subpath ?? "仓库根"} · {scan.source.commit?.slice(0, 12) ?? "未知提交"}</span>}
          </div>
          <div className="sm-opts">
            {scan.skills.map((skill) => {
              const checked = picked.includes(skill.path);
              return (
                <div className="sm-opts" key={skill.path}>
                  <Choice
                    checked={checked}
                    data-import={skill.path}
                    detail={<>{skill.description ?? "没有简介"}<span className="sm-block sm-mono sm-brk">{skill.location}</span><DependencyNote again="重新读取" list={skill.dependencies} /></>}
                    disabled={busy !== null}
                    kind="checkbox"
                    onSelect={() => setPicked((now) => (checked ? now.filter((path) => path !== skill.path) : [...now, skill.path]))}
                    title={`${skill.name}${skill.version ? ` v${skill.version}` : ""}`}
                  />
                  {skill.existingSkill && checked && (
                    <SameName
                      diff={diffs[skill.path]}
                      label={skill.name}
                      loading={comparing === skill.path}
                      onChange={(update) => choose(skill.path, update)}
                      onCompare={() => void compare(skill.path)}
                      state={choices[skill.path] ?? EMPTY_CHOICE}
                    />
                  )}
                </div>
              );
            })}
          </div>
          <div className="sm-row sm-gap-top">
            <Button disabled={busy !== null || !picked.length || undecided.length > 0} kind="main" onClick={() => void importPicked()}>
              {busy === "import" ? "导入中…" : `导入所选 ${picked.length} 项`}
            </Button>
            <span className="sm-t3">{undecided.length ? "同名的 Skill 要先选怎么处理" : "只写入资源库，不会改动来源文件和任何工具。"}</span>
          </div>
        </>
      )}
    </>
  );
}
