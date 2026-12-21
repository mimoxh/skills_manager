import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import type {
  CategoryListing,
  HarnessCategoryLink,
  HarnessCategoryLinkListing,
  InstallListing,
  LinkDistributionItem,
  LinkDistributionPreview,
} from "../../types";

function actionLabel(item: LinkDistributionItem): string {
  if (item.status === "kept") return "已手动保留";
  switch (item.action) {
    case "install":
      return "新安装";
    case "update":
      return "更新";
    case "remove":
      return "卸载建议";
    case "keep":
      return "保持";
    default:
      return item.action;
  }
}

function resultLabel(result: string): string {
  if (result === "succeeded") return "成功";
  if (result === "failed") return "失败";
  return "跳过";
}

function resultClass(result: string): string {
  if (result === "succeeded") return "badge-success";
  if (result === "failed") return "badge-warning";
  return "badge-muted";
}

export function HarnessCategoryLinksPanel() {
  const [links, setLinks] = useState<HarnessCategoryLinkListing | null>(null);
  const [installs, setInstalls] = useState<InstallListing | null>(null);
  const [categories, setCategories] = useState<CategoryListing | null>(null);
  const [adding, setAdding] = useState<Record<string, string>>({});
  const [preview, setPreview] = useState<LinkDistributionPreview | null>(null);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [conflictChoices, setConflictChoices] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(false);
  const [previewing, setPreviewing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [stale, setStale] = useState(false);

  const busy = loading || previewing || confirming;

  const reload = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [nextLinks, nextInstalls, nextCategories] = await Promise.all([
        api.listHarnessCategoryLinks(),
        api.listLibraryInstalls(),
        api.listLibraryCategories(),
      ]);
      setLinks(nextLinks);
      setInstalls(nextInstalls);
      setCategories(nextCategories);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const linkByTarget = useMemo(() => {
    const map = new Map<string, HarnessCategoryLink>();
    for (const link of links?.links ?? []) map.set(link.target, link);
    return map;
  }, [links]);

  const itemById = useMemo(
    () => new Map((preview?.items ?? []).map((item) => [item.id, item])),
    [preview],
  );

  const conflictPathByItem = useMemo(() => {
    const map = new Map<string, string>();
    for (const conflict of preview?.conflicts ?? []) {
      for (const id of conflict.items) map.set(id, conflict.path);
    }
    return map;
  }, [preview]);

  function applyPreview(next: LinkDistributionPreview, preserveSelection = false) {
    setPreview(next);
    if (!preserveSelection) {
      setChecked(Object.fromEntries(next.items.map((item) => [item.id, item.defaultSelected])));
      setConflictChoices({});
    }
  }

  async function runPreview() {
    setPreviewing(true);
    setError(null);
    setStale(false);
    try {
      applyPreview(await api.previewLinkDistribution([]));
    } catch (cause) {
      setPreview(null);
      setError(String(cause));
    } finally {
      setPreviewing(false);
    }
  }

  async function mutate(action: () => Promise<unknown>) {
    setError(null);
    try {
      await action();
      await reload();
      if (preview && !preview.executed) await runPreview();
    } catch (cause) {
      setError(String(cause));
    }
  }

  function isItemChecked(item: LinkDistributionItem): boolean {
    const conflictPath = conflictPathByItem.get(item.id);
    if (conflictPath) return conflictChoices[conflictPath] === item.id;
    return checked[item.id] ?? item.defaultSelected;
  }

  function setItemChecked(item: LinkDistributionItem, value: boolean) {
    setChecked((current) => ({ ...current, [item.id]: value }));
  }

  const conflictsResolved = (preview?.conflicts ?? []).every((conflict) => {
    const choice = conflictChoices[conflict.path];
    return choice != null && conflict.items.includes(choice);
  });

  async function confirm() {
    if (!preview) return;
    const select: string[] = [];
    const deselect: string[] = [];
    for (const item of preview.items) {
      if (!item.selectable) continue;
      const wanted = isItemChecked(item);
      if (wanted && !item.defaultSelected) select.push(item.id);
      if (!wanted && item.defaultSelected) deselect.push(item.id);
    }
    setConfirming(true);
    setError(null);
    setStale(false);
    try {
      const result = await api.confirmLinkDistribution([], preview.previewId, select, deselect);
      applyPreview(result, true);
      await reload();
    } catch (cause) {
      const message = String(cause);
      setError(message);
      if (message.includes("预览编号已失效")) setStale(true);
    } finally {
      setConfirming(false);
    }
  }

  const harnesses = installs?.harnesses ?? [];
  const categoryNames = useMemo(
    () => (categories?.categories ?? []).map((category) => category.name),
    [categories],
  );

  return (
    <div className="harness-links-panel">
      <div className="harness-links-note">
        关联只保存在本机（harness-tags.json，不随同步传播）；关联变更不会直接修改 Harness，只有确认后的预览才会执行安装或卸载。
      </div>
      {error && (
        <div className="library-error">
          {error}
          {stale && (
            <button className="btn btn-secondary" onClick={() => void runPreview()} type="button">
              重新预览
            </button>
          )}
        </div>
      )}
      <div className="harness-links-rows">
        {harnesses.map((harness) => {
          const link = linkByTarget.get(harness.target);
          const linked = link?.categories ?? [];
          const linkedNames = new Set(linked.map((category) => category.name));
          const available = categoryNames.filter((name) => !linkedNames.has(name));
          const chosen = adding[harness.target] ?? "";
          return (
            <div className="harness-links-row" key={harness.target}>
              <div className="harness-links-row-head">
                <span className="harness-links-target">{harness.targetName}</span>
                <span className="harness-links-chips">
                  {linked.length === 0 && <span className="harness-links-empty">未关联分类</span>}
                  {linked.map((category) => (
                    <span
                      className={`harness-links-chip${category.exists ? "" : " harness-links-chip-missing"}`}
                      key={category.name}
                      title={category.exists ? undefined : "分类已不存在"}
                    >
                      {category.name}
                      {!category.exists && "（已删除）"}
                      <button
                        aria-label={`移除 ${harness.targetName} 的 ${category.name} 关联`}
                        className="harness-links-chip-remove"
                        disabled={busy}
                        onClick={() => void mutate(() => api.unlinkHarnessCategories(harness.target, [category.name]))}
                        type="button"
                      >
                        ×
                      </button>
                    </span>
                  ))}
                </span>
                <span className="harness-links-add">
                  <select
                    aria-label={`为 ${harness.targetName} 选择要关联的分类`}
                    className="library-install-select"
                    disabled={busy || available.length === 0}
                    onChange={(event) =>
                      setAdding((current) => ({ ...current, [harness.target]: event.target.value }))
                    }
                    value={chosen}
                  >
                    <option value="">选择分类…</option>
                    {available.map((name) => (
                      <option key={name} value={name}>{name}</option>
                    ))}
                  </select>
                  <button
                    className="btn btn-secondary"
                    disabled={busy || !chosen}
                    onClick={() => void mutate(() => api.linkHarnessCategories(harness.target, [chosen]))}
                    type="button"
                  >
                    关联
                  </button>
                </span>
              </div>
            </div>
          );
        })}
      </div>
      <div className="harness-links-actions">
        <button className="btn btn-primary" disabled={busy} onClick={() => void runPreview()} type="button">
          {previewing ? "预览中…" : "预览关联分发"}
        </button>
      </div>
      {preview && (
        <div className="harness-links-preview">
          {(preview.groups ?? []).map((group) => (
            <div className="harness-links-group" key={group.target}>
              <div className="harness-links-group-title">
                {group.targetName}（{group.target}）
              </div>
              {group.items.map((id) => {
                const item = itemById.get(id);
                if (!item) return null;
                const conflictPath = conflictPathByItem.get(item.id);
                const installed = item.action === "keep" || item.action === "remove" || item.status === "kept";
                const isKept = item.kept || item.status === "kept";
                return (
                  <div className="harness-links-item" key={item.id}>
                    <label className="harness-links-item-main">
                      <input
                        checked={isItemChecked(item)}
                        disabled={busy || !item.selectable || preview.executed || conflictPath != null}
                        onChange={(event) => setItemChecked(item, event.target.checked)}
                        type={conflictPath ? "radio" : "checkbox"}
                      />
                      <span className="harness-links-item-skill">{item.skill}</span>
                      <span className="badge badge-muted">{actionLabel(item)}</span>
                      {item.linkedBy.length > 0 && (
                        <span className="harness-links-item-linkedby">关联：{item.linkedBy.join("、")}</span>
                      )}
                    </label>
                    <div className="harness-links-item-detail">
                      <span>{item.cause}</span>
                      {item.reason && <span className="harness-links-item-reason">原因：{item.reason}</span>}
                      {item.result && (
                        <span className={`badge ${resultClass(item.result)}`}>{resultLabel(item.result)}</span>
                      )}
                      {installed && !preview.executed && (
                        <button
                          className="btn btn-secondary harness-links-keep"
                          disabled={busy}
                          onClick={() =>
                            void mutate(() =>
                              isKept
                                ? api.unkeepLibraryInstall(item.skill, item.target)
                                : api.keepLibraryInstall(item.skill, item.target),
                            )
                          }
                          type="button"
                        >
                          {isKept ? "取消保留" : "保留"}
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          ))}
          {(preview.conflicts ?? []).length > 0 && (
            <div className="harness-links-conflicts">
              {preview.conflicts.map((conflict) => (
                <div className="harness-links-conflict" key={conflict.path}>
                  <div>目录 {conflict.path} 有多个来源，请选择其一：</div>
                  {conflict.items.map((id) => {
                    const item = itemById.get(id);
                    return (
                      <label key={id}>
                        <input
                          checked={conflictChoices[conflict.path] === id}
                          disabled={busy || preview.executed}
                          name={`harness-links-conflict-${conflict.path}`}
                          onChange={() =>
                            setConflictChoices((current) => ({ ...current, [conflict.path]: id }))
                          }
                          type="radio"
                        />
                        {item?.skill ?? id}
                      </label>
                    );
                  })}
                </div>
              ))}
            </div>
          )}
          {!preview.executed && (
            <div className="harness-links-actions">
              <button
                className="btn btn-primary"
                disabled={busy || !conflictsResolved || preview.items.length === 0}
                onClick={() => void confirm()}
                type="button"
              >
                {confirming ? "确认中…" : "确认"}
              </button>
            </div>
          )}
          {preview.executed && preview.summary && (
            <div className="harness-links-summary">
              汇总：成功 {preview.summary.succeeded}，跳过 {preview.summary.skipped}，失败 {preview.summary.failed}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
