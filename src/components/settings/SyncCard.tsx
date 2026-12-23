import { useEffect, useRef, useState } from "react";
import { CircleCheck, CircleSlash2, CircleX, LoaderCircle, RefreshCw } from "lucide-react";
import { api } from "../../api";
import { errorText, names, shortRevision, since } from "../../lib/text";
import { syncSummary } from "../../lib/todos";
import { useShell } from "../../shell";
import type { LibrarySyncBlockedItem, LibrarySyncConfigInput, LibrarySyncConnectionReport, LibrarySyncFinding, LibrarySyncReport, LibrarySyncStatusView } from "../../types";
import { Button, Field, Icon, Note, Seg, Switch } from "../ui/kit";

const INTERVALS = [0, 5, 15, 30, 60];
const CHECKS = [["address", "地址"], ["credentials", "凭据"], ["bucket", "存储桶"]] as const;

function formFrom(status: LibrarySyncStatusView | null): LibrarySyncConfigInput {
  return {
    endpoint: status?.endpoint ?? "",
    bucket: status?.bucket ?? "",
    region: status?.region || "us-east-1",
    encrypt: status?.encrypt ?? false,
    intervalMinutes: status?.intervalMinutes ?? 15,
  };
}

const NO_SECRETS = { accessKeyId: "", secretAccessKey: "", password: "" };

/** 自己的 S3 桶：连接信息、定时、加密，以及先拦下来等你决定的内容。改动要点保存才生效。 */
export function SyncCard() {
  const { wb, sync, toast, openDrawer } = useShell();
  const status = wb.data.sync;
  const [form, setForm] = useState<LibrarySyncConfigInput>(() => formFrom(status));
  const [secrets, setSecrets] = useState(NO_SECRETS);
  const [editing, setEditing] = useState(false);
  const [dirty, setDirtyState] = useState(false);
  const dirtyRef = useRef(false);
  const [busy, setBusy] = useState<"save" | "test" | "sync" | null>(null);
  const [report, setReport] = useState<LibrarySyncConnectionReport | null>(null);
  const [result, setResult] = useState<LibrarySyncReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const configured = status?.configured ?? false;
  const unread = wb.readErrors.find((message) => message.startsWith("同步状态"));
  const summary = syncSummary(wb.data, wb.loading);
  const showConnection = editing || (status !== null && !configured);

  function setDirty(value: boolean) {
    dirtyRef.current = value;
    setDirtyState(value);
  }

  // 后台状态每几秒刷新一次；正在编辑时不覆盖输入。
  useEffect(() => {
    if (!dirtyRef.current) setForm(formFrom(status));
  }, [status]);

  function change(update: Partial<LibrarySyncConfigInput>) {
    setForm((now) => ({ ...now, ...update }));
    setDirty(true);
  }

  async function run(kind: NonNullable<typeof busy>, task: () => Promise<void>) {
    setBusy(kind);
    setError(null);
    try {
      await task();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  }

  const save = () => run("save", async () => {
    await api.saveLibrarySyncConfig({ ...form, ...secrets });
    setSecrets(NO_SECRETS);
    setDirty(false);
    setEditing(false);
    toast("同步设置已保存");
    await wb.reload();
  });
  const test = () => run("test", async () => setReport(await api.testLibrarySyncConnection({ ...form, ...secrets })));
  const syncNow = () => run("sync", async () => {
    setResult(null);
    try {
      setResult(await api.runLibrarySync());
      toast("已同步");
    } finally {
      await wb.reload();
    }
  });

  const secretField = (key: keyof typeof secrets, label: string, saved: boolean, note?: string) => (
    <Field
      label={label}
      note={note}
      onChange={(event) => {
        const { value } = event.target;
        setSecrets((now) => ({ ...now, [key]: value }));
        setDirty(true);
      }}
      placeholder={saved ? "已保存，留空保持不变" : ""}
      type="password"
      value={secrets[key]}
    />
  );
  const interval = form.intervalMinutes ?? 15;
  const running = busy === "sync" || sync.busy;

  return (
    <>
      <div className="sm-kv">
        <span>状态</span>
        <b className={`sm-brk ${running ? "" : { ok: "sm-t-ok", red: "sm-t-red", amber: "sm-t-amber", mute: "" }[summary.tone]}`}>
          {running ? "正在同步…" : [summary.label, summary.detail].filter(Boolean).join(" · ")}
        </b>
        {configured && status && (
          <>
            <span>待补传</span><b>{status.pendingUploadCount ? `${status.pendingUploadCount} 项` : "没有"}</b>
            <span>位置</span><b className="sm-cut" title={status.endpoint ?? undefined}>{status.bucket} / {status.prefix.replace(/\/$/, "")}</b>
            <span>上次</span><b>{status.lastRunAt ? since(status.lastRunAt) : "从未"}</b>
          </>
        )}
      </div>
      {unread && <Note tone="red">{unread}</Note>}
      {(status?.pendingUploads ?? []).filter((item) => item.lastError).map((item) => (
        <Note key={item.revision} tone="amber">{item.skill} v{item.version} 还没传上去，试过 {item.attempts} 次：{item.lastError}</Note>
      ))}
      {(status?.pendingReview ?? []).map((item) => <Blocked item={item} key={item.revision} />)}
      {(result?.mcpBlocked ?? []).map((item) => (
        <Note key={item.server} tone="amber">MCP 服务「{item.server}」有内容像密钥，已先拦下。<Findings list={item.findings} /></Note>
      ))}
      {wb.data.conflicts.length > 0 && (
        <Note tone="amber"><span className="sm-row"><span className="sm-grow">{wb.data.conflicts.length} 处同步冲突要你选，冲突项已暂停</span><Button onClick={() => openDrawer("conflict")} small>去选择</Button></span></Note>
      )}
      {showConnection && (
        <div className="sm-form">
          <Field label="Endpoint" onChange={(event) => change({ endpoint: event.target.value })} placeholder="https://s3.example.com" value={form.endpoint} />
          <Field label="Bucket" onChange={(event) => change({ bucket: event.target.value })} placeholder="my-skills" value={form.bucket} />
          <Field label="Region" onChange={(event) => change({ region: event.target.value })} placeholder="us-east-1" value={form.region} />
          {secretField("accessKeyId", "Access Key ID", status?.hasAccessKeyId ?? false)}
          {secretField("secretAccessKey", "Secret Access Key", status?.hasSecretAccessKey ?? false)}
          {secretField("password", "加密口令", status?.hasPassword ?? false, "只存在本机钥匙串；口令找不回来，忘了就解不开远端内容")}
        </div>
      )}
      <div>
        <div className="sm-opt">
          <b className="sm-grow">定时同步</b>
          <Seg
            label="定时同步"
            onChange={(value) => change({ intervalMinutes: Number(value) })}
            options={[...new Set([...INTERVALS, interval])].sort((a, b) => a - b).map((minutes) => ({ value: String(minutes), label: minutes === 0 ? "关闭" : minutes === 5 ? "5 分钟" : String(minutes) }))}
            value={String(interval)}
          />
        </div>
        <div className="sm-opt">
          <span className="sm-grow"><b>上传前在本机加密</b><span className="sm-t3 sm-block">每台设备要用同一个口令</span></span>
          <Switch checked={form.encrypt} label="上传前在本机加密" onChange={(encrypt) => change({ encrypt })} />
        </div>
      </div>
      {form.encrypt && !status?.hasPassword && !secrets.password && dirty && !showConnection && <Note tone="amber">还没有加密口令，点「修改连接」填写。</Note>}
      {(report || busy === "test") && (
        <div className="sm-steps" role="status">
          {CHECKS.map(([key, label]) => {
            const check = report?.checks[key];
            const waiting = busy === "test";
            return (
              <span className={waiting ? "" : check?.status === "ok" ? "sm-t-ok" : check?.status === "failed" ? "sm-t-red" : ""} key={key} title={check?.message}>
                <Icon className={waiting ? "sm-spin" : undefined} icon={waiting ? LoaderCircle : check?.status === "ok" ? CircleCheck : check?.status === "failed" ? CircleX : CircleSlash2} size={15} />{label}
              </span>
            );
          })}
        </div>
      )}
      {report && busy !== "test" && CHECKS.filter(([key]) => report.checks[key].status === "failed").map(([key, label]) => <Note key={key} tone="red">{label}：{report.checks[key].message}</Note>)}
      {result && <SyncResult report={result} />}
      {error && <Note tone="red">{error}</Note>}
      <div className="sm-wrap">
        {dirty && <Button disabled={busy !== null} kind="main" onClick={() => void save()}>{busy === "save" ? "保存中…" : "保存"}</Button>}
        {configured && <Button disabled={busy !== null || running || dirty} icon={RefreshCw} kind={dirty ? "line" : "main"} onClick={() => void syncNow()} spin={running}>{running ? "正在同步…" : "立即同步"}</Button>}
        <Button disabled={busy !== null || !form.endpoint || !form.bucket} onClick={() => void test()}>{busy === "test" ? "测试中…" : "测试连接"}</Button>
        <span className="sm-grow" />
        {dirty && (
          <Button
            kind="bare"
            onClick={() => {
              setForm(formFrom(status));
              setSecrets(NO_SECRETS);
              setDirty(false);
              setEditing(false);
            }}
          >
            放弃修改
          </Button>
        )}
        {configured && !dirty && <Button aria-expanded={editing} kind="bare" onClick={() => setEditing((now) => !now)}>{editing ? "收起连接信息" : "修改连接"}</Button>}
      </div>
      {!configured && status && <p className="sm-t3">多台电脑通过你自己的 S3 桶同步资源库，只读写其中的 {status.prefix || "skills-manager-v2/"}。密钥和本机路径不会上传。</p>}
    </>
  );
}

function Findings({ list }: { list: LibrarySyncFinding[] }) {
  return (
    <ul className="sm-plain">
      {list.map((finding, index) => (
        <li className="sm-brk" key={index}>{finding.reason}<span className="sm-mono sm-block">{finding.path}{finding.line ? ` 第 ${finding.line} 行` : ""}：{finding.excerpt}</span></li>
      ))}
    </ul>
  );
}

/** 疑似敏感的内容先不上传，由本人决定。 */
function Blocked({ item }: { item: LibrarySyncBlockedItem }) {
  const { wb, attempt } = useShell();
  const [busy, setBusy] = useState(false);
  async function decide(decision: "exclude" | "notSensitive") {
    setBusy(true);
    await attempt(async () => {
      await api.decideLibrarySyncRevision(item.revision, decision);
      await wb.reload();
    }, decision === "exclude" ? "这个版本不再参与同步" : "已记为不敏感，下次同步会上传");
    setBusy(false);
  }
  return (
    <Note tone="amber">
      <b>{item.skill} v{item.version} 有内容像密钥或本机信息，已先拦下</b>
      <span className="sm-t3 sm-block">{item.variant} · {shortRevision(item.revision)}</span>
      <Findings list={item.findings} />
      <div className="sm-wrap">
        <Button disabled={busy} onClick={() => void decide("exclude")} small>不同步这个版本</Button>
        <Button disabled={busy} onClick={() => void decide("notSensitive")} small>不敏感，允许同步</Button>
      </div>
    </Note>
  );
}

const DEFERRED: Record<string, string> = {
  missingRevision: "对应的内容还没到本机，到了会自动应用",
  missingSkill: "本机还没有这个 Skill",
  missingVariant: "本机还没有这个变体",
};

function SyncResult({ report }: { report: LibrarySyncReport }) {
  const parts = [
    ["上传", report.uploaded.length], ["下载", report.downloaded.length], ["待确认", report.blocked.length],
    ["已排除", report.excluded.length], ["跳过", report.skipped.length], ["分类等设置", report.metadataApplied?.length ?? 0],
  ].filter(([, count]) => count).map(([label, count]) => `${label} ${count}`);
  const deferred = report.metadataDeferred ?? [];
  return (
    <Note>
      {parts.length ? `这次同步：${names(parts)}` : "这次没有新的改动"}
      {deferred.length > 0 && (
        <ul className="sm-plain">{deferred.map((item) => <li className="sm-brk" key={`${item.kind}/${item.key}`}>推迟 {decodeURIComponent(item.key)}：{DEFERRED[item.reason ?? ""] ?? item.reason}</li>)}</ul>
      )}
      {report.skipped.length > 0 && <ul className="sm-plain">{report.skipped.map((item) => <li className="sm-brk" key={item.revision}>跳过 {item.skill}：{item.reason}</li>)}</ul>}
    </Note>
  );
}
