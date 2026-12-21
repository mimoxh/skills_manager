import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import type {
  MaintenanceSkillHarness,
  MaintenanceSkillItem,
  MaintenanceSkillList,
  MaintenanceSkillPreview,
} from "../../types";

const ACTION_LABELS: Record<MaintenanceSkillItem["action"], string> = {
  install: "安装",
  update: "升级",
  replace: "替换",
  register: "登记",
  remove: "移除",
  keep: "不改动",
};

const RESULT_LABELS = { succeeded: "成功", failed: "失败", skipped: "跳过" } as const;
const RESULT_CLASSES = { succeeded: "badge-success", failed: "badge-warning", skipped: "badge-muted" } as const;

interface Request {
  targets: string[];
  removes: string[];
}

function isInstalled(harness: MaintenanceSkillHarness): boolean {
  return ["current", "upgradable", "newer", "modified"].includes(harness.status);
}

function statusText(harness: MaintenanceSkillHarness): string {
  switch (harness.status) {
    case "current":
      return `已安装 ${harness.installedVersion}`;
    case "upgradable":
      return `已安装 ${harness.installedVersion}，可升级`;
    case "newer":
      return `已安装 ${harness.installedVersion}，比本程序自带的新`;
    case "modified":
      return `已安装 ${harness.installedVersion ?? ""}，本机改过`;
    case "occupied":
      return "同名位置已被占用";
    case "unsupported":
      return "暂不支持";
    default:
      return "未安装";
  }
}

/** 内置维护 Skill：按 Harness 勾选安装，升级与移除都先预览。 */
export function MaintenanceSkillsPanel() {
  const [list, setList] = useState<MaintenanceSkillList | null>(null);
  const [wanted, setWanted] = useState<Record<string, boolean>>({});
  const [request, setRequest] = useState<Request | null>(null);
  const [preview, setPreview] = useState<MaintenanceSkillPreview | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = useCallback(async (task: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await task();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }, []);

  const reload = useCallback(async () => {
    setList(await api.listMaintenanceSkills());
    setWanted({});
  }, []);

  useEffect(() => {
    void run(reload);
  }, [reload, run]);

  const changes = useMemo<Request>(() => {
    const next: Request = { targets: [], removes: [] };
    for (const skill of list?.skills ?? []) {
      for (const harness of skill.harnesses) {
        const want = wanted[`${skill.name}@${harness.target}`];
        if (want === undefined || want === isInstalled(harness)) continue;
        (want ? next.targets : next.removes).push(`${skill.name}=${harness.target}`);
      }
    }
    return next;
  }, [list, wanted]);
  const upgradable = (list?.skills ?? []).reduce(
    (count, skill) => count + skill.harnesses.filter((harness) => harness.status === "upgradable").length,
    0,
  );

  const runPreview = (next: Request) =>
    run(async () => {
      setPreview(null);
      const result = await api.previewMaintenanceSkills(next.targets, next.removes);
      setRequest(next);
      setPreview(result);
      setChecked(Object.fromEntries(result.items.map((item) => [item.id, item.defaultSelected])));
    });

  const confirm = () =>
    run(async () => {
      if (!preview || !request) return;
      const ids = (from: boolean) =>
        preview.items
          .filter((item) => item.selectable && item.defaultSelected === from && checked[item.id] !== from)
          .map((item) => item.id);
      setPreview(
        await api.confirmMaintenanceSkills(
          request.targets,
          request.removes,
          preview.previewId,
          ids(false),
          ids(true),
        ),
      );
      await reload();
    });

  const chosen = preview?.items.some((item) => item.selectable && checked[item.id]) ?? false;

  return (
    <section className="library-import harness-links-panel maintenance-skills" aria-label="维护 Skill">
      <div className="harness-links-row-head">
        <span className="card-title">维护 Skill</span>
        <button className="btn btn-secondary btn-sm" disabled={busy} onClick={() => void run(reload)} type="button">
          刷新
        </button>
      </div>
      <div className="harness-links-note">
        随程序提供，教 Agent 通过 Skills Manager 创建变体、导入、更新、分类 Skill 和维护 MCP 服务。它们不进资源库，也不同步。
      </div>
      {error && <div className="library-error" role="alert">{error}</div>}
      {(list?.skills ?? []).map((skill) => (
        <div key={skill.name}>
          <div className="harness-links-group-title">
            {skill.name} {skill.version}
          </div>
          <div className="harness-links-note">{skill.description}</div>
          {skill.harnesses.length === 0 && <div className="harness-links-empty">本机没有可安装的 Harness</div>}
          {skill.harnesses.map((harness) => {
            const id = `${skill.name}@${harness.target}`;
            const blocked = harness.status === "unsupported";
            return (
              <div className="harness-links-item" key={id}>
                <div className="harness-links-item-main">
                  <label className="harness-links-item-main">
                    <input
                      checked={wanted[id] ?? isInstalled(harness)}
                      data-install={id}
                      disabled={busy || blocked}
                      onChange={(event) => setWanted((current) => ({ ...current, [id]: event.target.checked }))}
                      type="checkbox"
                    />
                    <span className="harness-links-target">{harness.targetName}</span>
                  </label>
                  <span className={`badge ${harness.status === "upgradable" ? "badge-warning" : "badge-muted"}`}>
                    {statusText(harness)}
                  </span>
                  {harness.status === "modified" && (
                    <button
                      className="btn btn-secondary btn-sm"
                      disabled={busy}
                      onClick={() => void runPreview({ targets: [`${skill.name}=${harness.target}`], removes: [] })}
                      type="button"
                    >
                      换成自带内容
                    </button>
                  )}
                </div>
                {harness.reason && harness.status !== "modified" && (
                  <div className="harness-links-item-detail">{harness.reason}</div>
                )}
              </div>
            );
          })}
          <details>
            <summary className="harness-links-note">查看正文</summary>
            <pre className="maintenance-skill-content">{skill.content}</pre>
          </details>
        </div>
      ))}
      <div className="harness-links-actions">
        <button
          className="btn btn-primary"
          disabled={busy || changes.targets.length + changes.removes.length === 0}
          onClick={() => void runPreview(changes)}
          type="button"
        >
          预览更改
        </button>
        {upgradable > 0 && (
          <button
            className="btn btn-secondary"
            disabled={busy}
            onClick={() => void runPreview({ targets: [], removes: [] })}
            type="button"
          >
            {`预览升级（${upgradable}）`}
          </button>
        )}
      </div>
      {preview && (
        <div className="harness-links-preview">
          {preview.items.length === 0 && <div className="harness-links-empty">没有可升级的维护 Skill</div>}
          {preview.items.map((item) => (
            <div className="harness-links-item" key={item.id}>
              <label className="harness-links-item-main">
                <input
                  checked={checked[item.id] ?? false}
                  data-item={item.id}
                  disabled={busy || !item.selectable || preview.executed}
                  onChange={(event) => setChecked((current) => ({ ...current, [item.id]: event.target.checked }))}
                  type="checkbox"
                />
                <span className="harness-links-item-skill">{item.cause}</span>
                <span className="badge badge-muted">{ACTION_LABELS[item.action]}</span>
                {item.result && (
                  <span className={`badge ${RESULT_CLASSES[item.result]}`}>{RESULT_LABELS[item.result]}</span>
                )}
              </label>
              <div className="harness-links-item-detail">
                {item.diff && item.diff.added.length > 0 && <span>新增：{item.diff.added.join("、")}</span>}
                {item.diff && item.diff.modified.length > 0 && <span>修改：{item.diff.modified.join("、")}</span>}
                {item.diff && item.diff.removed.length > 0 && <span>删除：{item.diff.removed.join("、")}</span>}
                {item.reason && <span className="harness-links-item-reason">{item.reason}</span>}
                {item.backup && <span>原内容已备份：{item.backup}</span>}
              </div>
            </div>
          ))}
          {preview.executed && preview.summary ? (
            <div className="harness-links-summary">
              汇总：成功 {preview.summary.succeeded}，跳过 {preview.summary.skipped}，失败 {preview.summary.failed}
            </div>
          ) : (
            <div className="harness-links-actions">
              <button className="btn btn-primary" disabled={busy || !chosen} onClick={() => void confirm()} type="button">
                确认执行
              </button>
              <button className="btn btn-secondary" disabled={busy} onClick={() => setPreview(null)} type="button">
                取消
              </button>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
