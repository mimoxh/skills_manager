import { useEffect, useState } from "react";
import { CircleCheck, TriangleAlert } from "lucide-react";
import { api } from "../../../api";
import { errorText, names, readable, shortRevision } from "../../../lib/text";
import { formatTime, methodText } from "../../../lib/utils";
import { useShell } from "../../../shell";
import type { DistributionPreview, LocalEditInstallEntry, LocalEditRestoreSource, LocalEditRevisionEntry, RevisionRestorePreview } from "../../../types";
import { DiffFiles, diffCounts } from "../../changes/details";
import { Button, Choice, Empty, Monogram, Note, Tag } from "../../ui/kit";
import { DangerDialog, Dialog } from "../../ui/Layer";

/** 两类直接改动：工具目录里的安装，和资源库里本该只读的内容。处理前相关分发一直暂停。 */
export function LocalEditsTask() {
  const { wb } = useShell();
  const edits = wb.data.localEdits;
  if (!edits) return <p className="sm-t3">{wb.loading ? "正在读取…" : "没有读到本机修改"}</p>;
  const { installs, revisions, backups } = edits;
  return (
    <>
      {!installs.length && !revisions.length && <Empty icon={CircleCheck} title="没有本机修改">各工具里的内容都和资源库一致，资源库也没有被直接改过。</Empty>}
      {revisions.length > 0 && (
        <section aria-label="资源库里被直接修改的内容" className="sm-opts sm-roomy">
          <h2 className="sm-h">资源库里被直接修改的内容</h2>
          {revisions.map((entry) => <RevisionCard entry={entry} key={entry.revision} />)}
        </section>
      )}
      {installs.length > 0 && (
        <section aria-label="工具目录里的修改" className="sm-opts sm-roomy">
          <h2 className="sm-h">工具目录里的修改</h2>
          {installs.map((install) => <InstallCard install={install} key={install.id} />)}
        </section>
      )}
      {backups.length > 0 && (
        <details className="sm-gap-top">
          <summary>{backups.length} 份备份</summary>
          <ul className="sm-plain">
            {backups.map((backup) => (
              <li className="sm-brk" key={backup.id}>
                {backup.skill}{backup.target ? ` @ ${backup.target}` : ""} · {formatTime(backup.createdAt)}
                <span className="sm-t3 sm-mono sm-block sm-brk">{backup.path}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
    </>
  );
}

type InstallWay = "save" | "keep" | "replace";

const INSTALL_WAYS: { value: InstallWay; title: string; detail: string }[] = [
  { value: "save", title: "存为草稿", detail: "验证通过后再入库，资源库暂时不变" },
  { value: "keep", title: "保留本机内容", detail: "转为本机自管，之后不再自动更新" },
  { value: "replace", title: "用资源库内容替换", detail: "先备份本机改动，再换回资源库里的版本" },
];

function InstallCard({ install }: { install: LocalEditInstallEntry }) {
  const { refreshAll, toast } = useShell();
  const [way, setWay] = useState<InstallWay | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [replacing, setReplacing] = useState(false);

  async function apply() {
    if (way === "replace") return setReplacing(true);
    setBusy(true);
    setError(null);
    try {
      if (way === "save") {
        const { draft } = await api.saveLocalEdit(install.skill, install.target);
        toast(`已存为草稿 ${draft.id}。${install.targetName} 里的内容，再选保留或替换`);
      } else {
        await api.keepLocalEdit(install.skill, install.target);
        toast(`已转为本机自管，${install.targetName} 里的 ${install.skill} 不再自动更新`);
      }
      setWay(null);
      await refreshAll();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <article className="sm-req" data-edit={install.id}>
      <div className="sm-row">
        <Monogram name={install.skill} size={32} />
        <span className="sm-grow">
          <strong>{install.skill}</strong>
          <span className="sm-t3 sm-block sm-brk">{install.targetName} · {methodText(install.method)}安装{install.revision ? ` · ${shortRevision(install.revision)}` : ""}</span>
        </span>
        {install.savedDrafts.length > 0 && <Tag tone="main">已存为草稿</Tag>}
        <Tag tone={install.state === "kept" ? "mute" : "amber"}>{install.label}</Tag>
      </div>
      <p className="sm-t2 sm-brk">{readable(install.reason)}</p>
      <DiffFiles diff={install.diff} />
      <p className="sm-t3 sm-mono sm-brk">{install.path}</p>
      {install.options.length > 0 && (
        <>
          <div aria-label={`${install.skill} 的处理方式`} className="sm-opts" role="radiogroup">
            {INSTALL_WAYS.filter((option) => install.options.includes(option.value)).map((option) => (
              <Choice checked={way === option.value} detail={option.detail} disabled={busy} key={option.value} onSelect={() => setWay(option.value)} red={option.value === "replace"} title={option.title} />
            ))}
          </div>
          {error && <Note tone="red">{error}</Note>}
          <div><Button disabled={!way || busy} kind={way === "replace" ? "red" : "main"} onClick={() => void apply()}>{busy ? "处理中…" : way === "replace" ? "查看差异并替换…" : "应用"}</Button></div>
        </>
      )}
      {replacing && <ReplaceDialog install={install} onClose={() => setReplacing(false)} />}
    </article>
  );
}

/** 预览编号失效时要重新预览，不会自动改用新的内容。 */
function useStale() {
  const [error, setError] = useState<string | null>(null);
  return { error, setError, stale: error?.includes("失效") ?? false };
}

function ReplaceDialog({ install, onClose }: { install: LocalEditInstallEntry; onClose: () => void }) {
  const { refreshAll, toast } = useShell();
  const [preview, setPreview] = useState<DistributionPreview | null>(null);
  const [busy, setBusy] = useState(true);
  const { error, setError, stale } = useStale();
  const id = `${install.skill}@${install.target}`;
  const item = preview?.items.find((entry) => entry.id === id);

  async function load() {
    setBusy(true);
    setError(null);
    try {
      setPreview(await api.previewDistribution(install.skill, [], [], {}, [install.target]));
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    void load();
    // 打开时预览一次；之后只在本人点「重新预览」时更新。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function confirm() {
    if (!preview) return;
    setBusy(true);
    setError(null);
    try {
      const result = await api.confirmDistribution(install.skill, [], [], {}, preview.previewId, [id], [], [install.target]);
      const done = result.items.find((entry) => entry.id === id);
      if (done?.result !== "succeeded") throw new Error(done?.reason ?? "没有替换");
      toast(`已换回资源库内容${done.backup?.path ? `，本机改动备份在 ${done.backup.path}` : ""}`);
      await refreshAll();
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
          {stale && <Button disabled={busy} onClick={() => void load()}>重新预览</Button>}
          <Button disabled={busy || stale || !item?.selectable} kind="red" onClick={() => void confirm()}>{busy ? "处理中…" : "备份并替换"}</Button>
        </>
      }
      icon={TriangleAlert}
      onClose={onClose}
      sub="本机的改动会先备份，再换成资源库里的内容。"
      title={`替换 ${install.targetName} 里的 ${install.skill}？`}
      tone="red"
    >
      {error && <Note tone="red">{error}</Note>}
      {!preview && busy && <p className="sm-t3">正在预览…</p>}
      {item && (
        <>
          <p className="sm-brk">{readable(item.cause)}</p>
          {item.reason && <p className="sm-t2 sm-brk">{readable(item.reason)}</p>}
          {diffCounts(item.diff) && <p className="sm-t3">从本机内容到资源库内容：{diffCounts(item.diff)} 个文件</p>}
          <DiffFiles diff={item.diff} />
          <p className="sm-line">{install.path}</p>
        </>
      )}
    </Dialog>
  );
}

function sourceText(source?: LocalEditRestoreSource): string {
  if (!source) return "没有可靠来源";
  if (source.kind === "install") return `本机完整的复制安装 ${source.id ?? ""}`;
  return source.kind === "remote" ? "同步的远端" : source.kind;
}

function RevisionCard({ entry }: { entry: LocalEditRevisionEntry }) {
  const { refreshAll, toast, setSkills } = useShell();
  const [way, setWay] = useState<"import" | "restore" | null>(null);
  const [busy, setBusy] = useState(false);
  const [preview, setPreview] = useState<RevisionRestorePreview | null>(null);
  const { error, setError, stale } = useStale();
  const canRestore = entry.options.includes("restore") && entry.restorable;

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

  const loadPreview = () => run(async () => setPreview(await api.previewRevisionRestore(entry.revision)));
  const apply = () => (way === "restore" ? loadPreview() : run(async () => {
    const { draft } = await api.importModifiedRevision(entry.revision);
    toast(`改动已导入为草稿 ${draft.id}，验证后可以入库；原来的内容再选恢复`);
    setWay(null);
    await refreshAll();
  }));
  const restore = () => run(async () => {
    if (!preview) return;
    const done = await api.confirmRevisionRestore(entry.revision, preview.previewId);
    toast(`已恢复成入库时的内容${done.backup?.path ? `，改动备份在 ${done.backup.path}` : ""}`);
    setPreview(null);
    await refreshAll();
  });

  return (
    <article className="sm-req" data-revision={entry.revision}>
      <div className="sm-row">
        <Monogram name={entry.skill} size={32} />
        <span className="sm-grow">
          <button className="sm-link" onClick={() => setSkills({ skill: entry.skill, task: null, filter: { kind: "all" } })} type="button">{entry.skill}</button>
          <span className="sm-t3 sm-block">{entry.variant} · v{entry.version} · {shortRevision(entry.revision)}</span>
        </span>
        {entry.importedDrafts.length > 0 && <Tag tone="main">已导入为草稿</Tag>}
        <Tag tone="red">指纹不符</Tag>
      </div>
      <DiffFiles diff={entry.diff} />
      <p className="sm-t3 sm-brk">
        {entry.affectedInstalls.length ? `受影响的安装：${names(entry.affectedInstalls)}` : "没有安装受影响"}
        {" · "}{entry.restoreSources.length ? `可从${names(entry.restoreSources.map(sourceText))}恢复` : "没有可用的恢复来源"}
      </p>
      <div aria-label={`${entry.skill} 的处理方式`} className="sm-opts" role="radiogroup">
        {entry.options.includes("import") && <Choice checked={way === "import"} detail="保留这次改动，验证通过后作为新修订入库" disabled={busy} onSelect={() => setWay("import")} title="把改动导入为草稿" />}
        <Choice checked={way === "restore"} detail={canRestore ? "先备份改动，再换回入库时的原样" : readable(entry.reason)} disabled={busy || !canRestore} onSelect={() => setWay("restore")} red title="恢复原状" />
      </div>
      {error && !preview && <Note tone="red">{error}</Note>}
      <div><Button disabled={!way || busy} kind={way === "restore" ? "red" : "main"} onClick={() => void apply()}>{busy ? "处理中…" : way === "restore" ? "预览恢复…" : "应用"}</Button></div>
      {preview && (
        <DangerDialog
          busy={busy}
          confirmLabel={stale ? "重新预览" : "备份并恢复"}
          onClose={() => setPreview(null)}
          onConfirm={() => void (stale ? loadPreview() : restore())}
          title={`把 ${entry.skill} v${entry.version} 恢复原状？`}
        >
          {error && <Note tone="red">{error}</Note>}
          {!preview.restorable && <Note tone="amber">{preview.reason ?? "没有可用的恢复来源"}</Note>}
          <p>来源：{sourceText(preview.source)}。</p>
          <DiffFiles diff={preview.diff} />
          <p className="sm-t2 sm-brk">{preview.affected.length ? `会影响：${names(preview.affected.map((item) => `${item.targetName}（${item.path}）`))}` : "没有工具受影响。"}</p>
          <p className="sm-t3 sm-brk">现在的内容先备份到 <span className="sm-mono">{preview.backupRoot}</span></p>
        </DangerDialog>
      )}
    </article>
  );
}
