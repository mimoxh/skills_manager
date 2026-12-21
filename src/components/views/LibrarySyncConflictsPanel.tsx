import { useState } from "react";
import { api } from "../../api";
import type { LibrarySyncConflict, LibrarySyncConflictSide } from "../../types";

interface Props {
  conflicts: LibrarySyncConflict[];
  onResolved: () => void;
}

const KIND_LABELS: Record<string, string> = {
  recommended: "推荐版本",
  skillCategories: "分类",
  variantTargets: "目标",
  verification: "验证结果",
  mcpServer: "MCP 服务",
  category: "分类清单",
  skillTombstone: "Skill 删除",
  sameName: "同名 Skill",
};

const CATEGORY_LABELS: Record<string, string> = { modify: "两边都改了", deleteModify: "一边删除、一边修改", sameName: "同名" };
const RESOLUTION_LABELS: Record<string, string> = { local: "用本机", remote: "用其他设备", keep: "保留", delete: "删除", decide: "已决定归并方式" };

/** 冲突针对的 Skill：后端没单独给出时从 skill/<名称>/… 或 variant/<名称>/… 取。 */
function subject(conflict: LibrarySyncConflict): string | null {
  if (conflict.skill) return conflict.skill;
  const [scope, name] = (conflict.key ?? "").split("/");
  return name && (scope === "skill" || scope === "variant") ? decodeURIComponent(name) : null;
}

function kindLabel(conflict: LibrarySyncConflict): string {
  const base = KIND_LABELS[conflict.kind] ?? conflict.kind;
  if (conflict.kind === "recommended" && conflict.key) {
    const parts = conflict.key.split("/");
    if (parts.length >= 4) {
      return `${base} ${decodeURIComponent(parts[1])}/${decodeURIComponent(parts[2])}`;
    }
  }
  return base;
}

function shortRevision(revision: unknown): string {
  if (typeof revision !== "string") return "";
  const hex = revision.startsWith("sha256:") ? revision.slice(7) : revision;
  return hex.slice(0, 12);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function valueSummary(conflict: LibrarySyncConflict, side: LibrarySyncConflictSide | null | undefined): string {
  if (!side) return "—";
  const value = side.value;
  if (value === null) return conflict.kind === "skillCategories" ? "没有分类" : "已删除";
  if (!isRecord(value)) return String(value);
  if (conflict.kind === "recommended") {
    const revision = typeof value.revision === "string" ? shortRevision(value.revision) : "";
    const version = typeof value.version === "string" ? value.version : "";
    return [version, revision].filter(Boolean).join(" / ") || "（有值）";
  }
  if (conflict.kind === "skillTombstone") {
    const entries = Array.isArray(value.entries) ? value.entries.length : 0;
    const added = Array.isArray(value.addedEntries) ? value.addedEntries.length : 0;
    const modified = isRecord(value.modifiedKeys) ? Object.keys(value.modifiedKeys).length : 0;
    const parts = [`修订 ${entries}`];
    if (added > 0) parts.push(`新增 ${added}`);
    if (modified > 0) parts.push(`改动键 ${modified}`);
    return parts.join(" · ");
  }
  if (conflict.kind === "sameName" || Array.isArray(value.revisions)) {
    const revisions = Array.isArray(value.revisions) ? value.revisions.length : 0;
    return `修订 ${revisions} 个`;
  }
  if (conflict.kind === "skillCategories" && Array.isArray(value.categories)) {
    return value.categories.length > 0 ? `分类：${value.categories.join("、")}` : "没有分类";
  }
  if (conflict.kind === "variantTargets" && Array.isArray(value.targets)) {
    return `目标：${value.targets.join("、") || "无"}`;
  }
  if (conflict.kind === "mcpServer") {
    return typeof value.name === "string" ? value.name : "（服务配置）";
  }
  return "（有值）";
}

function deviceLabel(device: string): string {
  return device.length > 8 ? device.slice(0, 8) : device;
}

export function LibrarySyncConflictsPanel({ conflicts, onResolved }: Props) {
  const [messages, setMessages] = useState<Record<string, string>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [decideChoice, setDecideChoice] = useState<Record<string, string>>({});
  const [decideName, setDecideName] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<Record<string, boolean>>({});

  const resolve = (conflict: LibrarySyncConflict, resolution: string, device?: string, decide?: string) => {
    setBusy((prev) => ({ ...prev, [conflict.id]: true }));
    setErrors((prev) => ({ ...prev, [conflict.id]: "" }));
    setMessages((prev) => ({ ...prev, [conflict.id]: "" }));
    api.resolveLibrarySyncConflict(conflict.id, resolution, device, decide)
      .then((result) => {
        const extra = result.choice
          ? `（${result.choice}${result.name ? `:${result.name}` : ""}，下次同步生效）`
          : "";
        setMessages((prev) => ({ ...prev, [conflict.id]: `已解决：${RESOLUTION_LABELS[result.resolution] ?? result.resolution}${extra}` }));
        onResolved();
      })
      .catch((error: unknown) => {
        const message = error instanceof Error ? error.message : String(error);
        setErrors((prev) => ({ ...prev, [conflict.id]: message }));
      })
      .finally(() => {
        setBusy((prev) => ({ ...prev, [conflict.id]: false }));
      });
  };

  return (
    <div className="card library-sync-conflict-panel">
      <div className="card-header">
        <div className="card-title">同步冲突待处理 {conflicts.length} 项（冲突项已暂停，其他内容照常同步）</div>
      </div>
      <div className="card-body">
        {conflicts.map((conflict) => (
          <div className="library-sync-conflict-item" key={conflict.id}>
            <div className="library-sync-conflict-heading">
              <span className="badge">{CATEGORY_LABELS[conflict.category] ?? conflict.category}</span>
              <strong>{kindLabel(conflict)}</strong>
              {subject(conflict) ? <span>{subject(conflict)}</span> : conflict.key && <code>{conflict.key}</code>}
            </div>
            <div className="library-sync-conflict-sides">
              {conflict.local && (
                <div className="library-sync-conflict-side">
                  <span className="library-sync-conflict-device">本机</span>
                  <span>{valueSummary(conflict, conflict.local)}</span>
                </div>
              )}
              {conflict.remote.map((side) => (
                <div className="library-sync-conflict-side" key={side.device}>
                  <span className="library-sync-conflict-device">设备 {deviceLabel(side.device)}</span>
                  <span>{valueSummary(conflict, side)}</span>
                </div>
              ))}
            </div>
            <details className="library-sync-conflict-raw">
              <summary>原始 JSON</summary>
              <pre>{JSON.stringify({ local: conflict.local, remote: conflict.remote }, null, 2)}</pre>
            </details>
            <div className="library-sync-conflict-actions">
              {conflict.resolutions.includes("local") && (
                <button className="btn btn-secondary btn-sm" type="button" disabled={busy[conflict.id]} onClick={() => resolve(conflict, "local")}>
                  用本机
                </button>
              )}
              {conflict.resolutions.includes("remote") &&
                conflict.remote.map((side) => (
                  <button
                    className="btn btn-secondary btn-sm"
                    type="button"
                    key={side.device}
                    disabled={busy[conflict.id]}
                    onClick={() => resolve(conflict, "remote", side.device)}
                  >
                    用此设备 {deviceLabel(side.device)}
                  </button>
                ))}
              {conflict.resolutions.includes("keep") && (
                <button className="btn btn-secondary btn-sm" type="button" disabled={busy[conflict.id]} onClick={() => resolve(conflict, "keep")}>
                  保留
                </button>
              )}
              {conflict.resolutions.includes("delete") && (
                <button className="btn btn-secondary btn-sm" type="button" disabled={busy[conflict.id]} onClick={() => resolve(conflict, "delete")}>
                  删除
                </button>
              )}
              {conflict.kind === "sameName" && (
                <span className="library-sync-conflict-decide">
                  <select className="library-install-select"
                    value={decideChoice[conflict.id] ?? "history"}
                    onChange={(event) =>
                      setDecideChoice((prev) => ({ ...prev, [conflict.id]: event.target.value }))
                    }
                  >
                    <option value="history">历史版本</option>
                    <option value="variant">新变体</option>
                    <option value="separate">独立 Skill</option>
                  </select>
                  <input className="library-search"
                    type="text"
                    placeholder="名称（可空）"
                    value={decideName[conflict.id] ?? ""}
                    onChange={(event) =>
                      setDecideName((prev) => ({ ...prev, [conflict.id]: event.target.value }))
                    }
                  />
                  <button
                    className="btn btn-secondary btn-sm"
                    type="button"
                    disabled={busy[conflict.id]}
                    onClick={() => {
                      const choice = decideChoice[conflict.id] ?? "history";
                      const name = (decideName[conflict.id] ?? "").trim();
                      resolve(conflict, "decide", undefined, name ? `${choice}:${name}` : choice);
                    }}
                  >
                    确认
                  </button>
                </span>
              )}
            </div>
            {messages[conflict.id] && <div className="library-sync-conflict-message">{messages[conflict.id]}</div>}
            {errors[conflict.id] && <div className="library-sync-conflict-error">{errors[conflict.id]}</div>}
          </div>
        ))}
      </div>
    </div>
  );
}
