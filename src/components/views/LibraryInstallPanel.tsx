import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import type {
  InstallItem,
  InstallListing,
  InstallPlan,
  LibraryVariantEntry,
} from "../../types";

function statusText(status: string): string {
  switch (status) {
    case "ready":
      return "可安装";
    case "installed":
      return "已安装";
    case "needsChoice":
      return "需要选择变体";
    case "noMatch":
      return "无匹配变体";
    case "blocked":
      return "未通过验证闸门";
    case "alreadyInstalled":
      return "已安装过";
    case "skipped":
      return "已跳过";
    case "failed":
      return "安装失败";
    default:
      return status;
  }
}

function selectionText(selection: string): string {
  if (selection === "auto") return "自动";
  if (selection === "chosen") return "手动选择";
  if (selection === "trial") return "试用";
  return selection;
}

function statusClass(status: string): string {
  if (status === "ready" || status === "installed") return "badge-success";
  if (status === "blocked" || status === "failed") return "badge-warning";
  return "badge-muted";
}

export function LibraryInstallPanel({
  skillName,
  variants,
}: {
  skillName: string;
  variants: LibraryVariantEntry[];
}) {
  const [listing, setListing] = useState<InstallListing | null>(null);
  const [selectedTargets, setSelectedTargets] = useState<string[]>([]);
  const [choices, setChoices] = useState<Record<string, string>>({});
  const [plan, setPlan] = useState<InstallPlan | null>(null);
  const [loading, setLoading] = useState(false);
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const variantNames = useMemo(() => variants.map((variant) => variant.name), [variants]);
  const harnesses = listing?.harnesses ?? [];
  const records = listing?.installs ?? [];
  const busy = checking || installing;

  async function refresh() {
    setLoading(true);
    try {
      setListing(await api.listLibraryInstalls(skillName));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    setSelectedTargets([]);
    setChoices({});
    setPlan(null);
    setError(null);
    void refresh();
    // 切换 Skill 时重新读取本机 Harness 与安装记录。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [skillName]);

  function toggleTarget(target: string) {
    setPlan(null);
    const removing = selectedTargets.includes(target);
    setSelectedTargets((current) => current.includes(target)
      ? current.filter((entry) => entry !== target)
      : [...current, target]);
    if (removing) {
      setChoices((current) => {
        const next = { ...current };
        delete next[target];
        return next;
      });
    }
  }

  async function planWith(nextChoices: Record<string, string>) {
    if (!selectedTargets.length) return;
    setChecking(true);
    setError(null);
    try {
      setPlan(await api.planLibraryInstall(skillName, selectedTargets, nextChoices));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setChecking(false);
    }
  }

  async function changeChoice(target: string, variant: string) {
    const next = { ...choices };
    if (variant) {
      next[target] = variant;
    } else {
      delete next[target];
    }
    setChoices(next);
    await planWith(next);
  }

  async function install() {
    setInstalling(true);
    setError(null);
    try {
      const result = await api.installLibrarySkill(skillName, selectedTargets, choices);
      setPlan(result);
      await refresh();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setInstalling(false);
    }
  }

  function itemSelect(item: InstallItem) {
    if (item.status === "needsChoice") {
      return (
        <select
          className="library-install-select"
          disabled={busy}
          onChange={(event) => void changeChoice(item.target, event.target.value)}
          value={choices[item.target] ?? ""}
        >
          <option value="">选择变体…</option>
          {(item.candidates ?? []).map((candidate) => (
            <option key={candidate} value={candidate}>{candidate}</option>
          ))}
        </select>
      );
    }
    if (item.status === "noMatch") {
      return (
        <label className="library-install-trial">
          试用变体
          <select
            className="library-install-select"
            disabled={busy}
            onChange={(event) => void changeChoice(item.target, event.target.value)}
            value={choices[item.target] ?? ""}
          >
            <option value="">不试用</option>
            {variantNames.map((variant) => (
              <option key={variant} value={variant}>{variant}</option>
            ))}
          </select>
          <span className="library-muted">试用前必须先对该目标验证通过</span>
        </label>
      );
    }
    return null;
  }

  return (
    <section className="library-install-panel">
      <div className="library-install-header">
        <div className="card-title">安装到本机</div>
        {loading && <span className="library-muted">读取中…</span>}
      </div>
      {error && <div className="library-error">{error}</div>}
      <div className="library-install-targets">
        {harnesses.map((harness) => (
          <label className="library-install-target" key={harness.agentId} title={harness.skillsPath}>
            <input
              checked={selectedTargets.includes(harness.target)}
              disabled={!harness.supported || busy}
              onChange={() => toggleTarget(harness.target)}
              type="checkbox"
            />
            <span>{harness.targetName}</span>
            {!harness.supported && <span className="badge badge-muted">暂不支持</span>}
          </label>
        ))}
        {!loading && harnesses.length === 0 && <div className="library-muted">本机没有可安装目标</div>}
      </div>
      <div className="library-install-actions">
        <button
          className="btn btn-secondary btn-sm"
          disabled={busy || selectedTargets.length === 0}
          onClick={() => void planWith(choices)}
          type="button"
        >
          {checking ? "检查中…" : "检查匹配"}
        </button>
        <button
          className="btn btn-primary btn-sm"
          disabled={busy || !plan?.items.some((item) => item.status === "ready")}
          onClick={() => void install()}
          type="button"
        >
          {installing ? "安装中…" : "安装"}
        </button>
      </div>
      <div className="library-muted library-install-note">
        新安装默认跟随推荐版本；安装记录只保存在本机，不同步
      </div>

      {plan && (
        <div className="library-install-plan">
          {plan.items.map((item) => (
            <div className="library-install-row" key={item.target}>
              <div className="library-install-row-top">
                <span className="library-install-target-name">{item.targetName}</span>
                <span className={`badge ${statusClass(item.status)}`}>{statusText(item.status)}</span>
                {item.variant && (
                  <span className="library-muted">
                    {item.variant}{item.version ? ` · ${item.version}` : ""}
                  </span>
                )}
              </div>
              {itemSelect(item)}
              {item.reason && <div className="library-muted">{item.reason}</div>}
              {(item.hints ?? []).map((hint, index) => (
                <div className="library-install-hint" key={`${item.target}-hint-${index}`}>{hint.message}</div>
              ))}
            </div>
          ))}
        </div>
      )}

      <div className="library-install-records">
        <div className="library-install-subtitle">本机安装记录</div>
        {records.map((record) => (
          <div className="library-install-record" key={`${record.target}:${record.agentId}`}>
            <div className="library-install-row-top">
              <span className="library-install-target-name">{record.targetName}</span>
              <span>{record.variant} · {record.version}</span>
              <span className="library-muted">
                {record.mode === "follow" ? "跟随推荐" : record.mode} · {selectionText(record.selection)}
              </span>
            </div>
            <div className="library-install-path" title={record.path}>{record.path}</div>
            {(record.hints ?? []).map((hint, index) => (
              <div className="library-install-hint" key={`${record.target}-record-hint-${index}`}>
                {hint.message}
              </div>
            ))}
          </div>
        ))}
        {!loading && records.length === 0 && <div className="library-muted">此 Skill 还没有本机安装记录</div>}
      </div>
    </section>
  );
}
