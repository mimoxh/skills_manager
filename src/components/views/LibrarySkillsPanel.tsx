import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../../api";
import { handleCardActivation, formatTime } from "../../lib/utils";
import { verificationTargetOptions } from "../../lib/verificationTargets";
import { LibraryDraftsPanel } from "./LibraryDraftsPanel";
import { LibraryInstallPanel } from "./LibraryInstallPanel";
import { LibraryTrashPanel } from "./LibraryTrashPanel";
import { Menu, type MenuEntry } from "../ui/Menu";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { AiClassifyReviewPanel } from "./AiClassifyReviewPanel";
import { LocalEditsPanel } from "./LocalEditsPanel";
import { LibraryUpstreamPanel } from "./LibraryUpstreamPanel";
import type { LibraryDraftsHandle } from "./LibraryDraftsPanel";
import type {
  AgentProfile,
  CategoryListing,
  CompareItem,
  HarnessScan,
  HarnessSkill,
  ImportScan,
  LibraryHistory,
  LibraryListing,
  LibraryOrigin,
  LibraryRevisionEntry,
  LibraryRevisionVerification,
  LibrarySkillEntry,
  LibraryVerificationOutcome,
  RevisionFileText,
} from "../../types";
import { LibraryCategoryColumn, type CategoryFilter } from "./LibraryCategoryColumn";

const DETAIL_COLLAPSED_KEY = "skills-manager.skills.detailCollapsed";

type FilePreviewState =
  | { status: "loading" }
  | { status: "loaded"; content: RevisionFileText }
  | { status: "error"; error: string };

type SameNameChoiceState = {
  choice: "history" | "variant" | "separate" | null;
  historyVariant: string;
  variantName: string;
  separateName: string;
};

function readDetailCollapsed(): boolean {
  if (typeof window === "undefined") return false;
  return window.localStorage.getItem(DETAIL_COLLAPSED_KEY) === "1";
}

async function pickImportFolder(): Promise<string | null> {
  if (!("__TAURI_INTERNALS__" in window)) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const selected = await open({ directory: true, multiple: false });
  return typeof selected === "string" ? selected : null;
}

async function pickImportZip(): Promise<string | null> {
  if (!("__TAURI_INTERNALS__" in window)) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const selected = await open({
    multiple: false,
    filters: [{ name: "ZIP", extensions: ["zip"] }],
  });
  return typeof selected === "string" ? selected : null;
}

function allRevisions(skill: LibrarySkillEntry): LibraryRevisionEntry[] {
  return skill.variants.flatMap((variant) =>
    variant.versions.flatMap((version) => version.revisions),
  );
}

function revisionWarning(revisions: LibraryRevisionEntry[]): string | null {
  if (revisions.some((revision) => revision.integrity === "mismatch")) return "指纹不符";
  if (revisions.some((revision) => revision.integrity === "missing")) return "修订缺失";
  return null;
}

function originLabel(origin: LibraryOrigin): string {
  const legacy = origin.legacyDir ? `旧版目录 ${origin.legacyDir}` : null;
  let git: string | null = null;
  if (origin.source) {
    const relative = origin.source.relativePath ?? ".";
    git = `Git ${origin.source.sourceUrl} · ${relative}`;
    if (origin.source.ref || origin.source.commit) {
      const reference = origin.source.ref ?? "默认分支";
      const commit = origin.source.commit ? origin.source.commit.slice(0, 12) : "未知提交";
      git += `（${reference} @ ${commit}）`;
    }
  }
  const zip = origin.archive ? `ZIP ${origin.archive.path} · ${origin.archive.entry ?? "."}` : null;
  const derived = origin.derivedFrom ? `改自修订 ${origin.derivedFrom.replace(/^sha256:/, "").slice(0, 12)}` : null;
  const parts = [legacy, origin.folder ? `文件夹 ${origin.folder}` : null, git, zip, derived].filter(Boolean);
  return parts.length ? parts.join("、") : "来源未知";
}

function integrityBadge(revision: LibraryRevisionEntry) {
  if (revision.integrity === "ok") return <span className="badge badge-success">完整</span>;
  if (revision.integrity === "mismatch") {
    return <span className="badge badge-warning">指纹不符 · 不可分发</span>;
  }
  return <span className="badge badge-warning">修订缺失 · 不可分发</span>;
}

function protectionBadge(revision: LibraryRevisionEntry) {
  if (revision.writeProtected !== false || revision.integrity === "missing") return null;
  return (
    <span
      className="badge badge-warning"
      title="有文件或目录没能设为只读（例如所在磁盘不支持权限，或文件另有硬链接）。请不要直接修改，要改请新建草稿。"
    >
      未完全受只读保护
    </span>
  );
}

function verificationStatusBadge(status: string) {
  if (status === "passed") return <span className="badge badge-success">通过</span>;
  if (status === "failed") return <span className="badge badge-warning">未通过</span>;
  if (status === "pending") return <span className="badge badge-muted">待人工验收</span>;
  return <span className="badge badge-muted">未验证</span>;
}

function verificationKindLabel(kind: string) {
  if (kind === "sensitive") return "敏感文件";
  if (kind === "outsideLink") return "越界符号链接";
  return "可执行文件";
}

function verificationLoadText(verification: LibraryRevisionVerification): string | null {
  if (verification.load.reason) return verification.load.reason;
  if (verification.load.status === "recognized") {
    return `已识别 ${verification.load.skills.join("、") || verification.targetName}`;
  }
  if (verification.load.status === "notRecognized") return "未识别";
  return null;
}

function RevisionVerificationBlock({
  revision,
  skillName,
  customAgents,
  onDetailReloaded,
}: {
  revision: LibraryRevisionEntry;
  skillName: string;
  customAgents: AgentProfile[];
  onDetailReloaded: (skill: LibrarySkillEntry) => void;
}) {
  const [target, setTarget] = useState("codex");
  const [running, setRunning] = useState(false);
  const [outcome, setOutcome] = useState<LibraryVerificationOutcome | null>(null);
  const [note, setNote] = useState("");
  const [error, setError] = useState<string | null>(null);
  const verifications = revision.verifications ?? [];
  const targetOptions = useMemo(() => verificationTargetOptions(customAgents), [customAgents]);

  async function runVerification(manualResult?: "passed" | "failed", verificationTarget = target) {
    setRunning(true);
    setError(null);
    try {
      const result = await api.verifyLibraryRevision(
        revision.revision,
        verificationTarget,
        manualResult,
        manualResult && note.trim() ? note.trim() : undefined,
      );
      setOutcome(result);
      const refreshed = await api.getLibrarySkill(skillName);
      onDetailReloaded(refreshed);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setRunning(false);
    }
  }

  return (
    <div className="library-verification">
      <div className="library-verification-title">验证</div>
      {verifications.map((verification) => {
        const loadText = verificationLoadText(verification);
        return (
          <div className="library-verification-entry" key={verification.target}>
            <div className="library-verification-line">
              {verificationStatusBadge(verification.status)}
              <span>{verification.targetName}</span>
              <span className="library-muted">{verification.target}</span>
              <span className="badge badge-muted">{verification.method === "manual" ? "人工" : "自动"}</span>
              {!verification.targetConfigured && <span className="badge badge-warning">本机未配置</span>}
              <span className="library-muted">{formatTime(verification.recordedAt)}</span>
            </div>
            {!verification.structure.ok && (
              <ul className="library-verification-list">
                {verification.structure.reasons.map((reason) => <li key={reason}>{reason}</li>)}
              </ul>
            )}
            {verification.content.flags.length > 0 && (
              <ul className="library-verification-list">
                {verification.content.flags.map((flag) => (
                  <li key={`${flag.path}-${flag.change}`}>
                    [{flag.change === "added" ? "新增" : "变化"}] {flag.path} · {flag.kinds.map(verificationKindLabel).join("、")}
                  </li>
                ))}
              </ul>
            )}
            {loadText && <div className="library-muted">{loadText}</div>}
            {verification.note && <div className="library-muted">备注：{verification.note}</div>}
          </div>
        );
      })}
      {!verifications.length && <div className="library-muted">还没有验证记录</div>}
      <div className="library-verification-controls">
        <select
          aria-label="验证目标"
          className="library-verification-select"
          disabled={running}
          onChange={(event) => setTarget(event.target.value)}
          value={target}
        >
          {targetOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
        </select>
        <button
          className="btn btn-secondary btn-sm"
          disabled={running}
          onClick={() => void runVerification()}
          type="button"
        >
          {running ? "验证中…" : "发起验证"}
        </button>
      </div>
      {error && <div className="library-error">{error}</div>}
      {outcome && (
        <div className="library-verification-outcome">
          <div className="library-verification-line">
            <span className="library-muted">本次结果</span>
            {verificationStatusBadge(outcome.status)}
            <span>{outcome.targetName}</span>
            {outcome.recorded && <span className="badge badge-muted">已记录</span>}
          </div>
          {outcome.status === "pending" && outcome.steps && (
            <div className="library-verification-manual">
              <ol className="library-verification-steps">
                {outcome.steps.map((step) => <li key={step}>{step}</li>)}
              </ol>
              <input
                aria-label="人工验证备注"
                className="library-verification-note"
                disabled={running}
                onChange={(event) => setNote(event.target.value)}
                placeholder="备注（可选）"
                type="text"
                value={note}
              />
              <div className="library-verification-controls">
                <button
                  className="btn btn-secondary btn-sm"
                  disabled={running}
                  onClick={() => void runVerification("passed", outcome.target)}
                  type="button"
                >
                  记录通过
                </button>
                <button
                  className="btn btn-secondary btn-sm"
                  disabled={running}
                  onClick={() => void runVerification("failed", outcome.target)}
                  type="button"
                >
                  记录未通过
                </button>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function SameNameDiffView({
  diff,
  choice,
  radioName,
  onChoice,
}: {
  diff: CompareItem;
  choice: SameNameChoiceState | undefined;
  radioName: string;
  onChoice: (update: Partial<SameNameChoiceState>) => void;
}) {
  const variants = [...new Set(diff.comparisons.map((comparison) => comparison.variant))];
  return (
    <div className="library-import-diff">
      <div className="library-import-location">候选来源 {diff.location}</div>
      {diff.identical ? (
        <div className="library-import-notice">
          内容与变体 {diff.identical.variant} 的版本 {diff.identical.version} 相同，导入不会新增修订（只追加来源）
        </div>
      ) : (
        <>
          <div className="library-import-choices">
            <label>
              <input
                checked={choice?.choice === "history"}
                name={radioName}
                onChange={() => onChoice({ choice: "history" })}
                type="radio"
              />
              作为已有变体的历史版本
              <select
                onChange={(event) => onChoice({ historyVariant: event.target.value })}
                value={choice?.historyVariant ?? (variants.includes("general") ? "general" : variants[0] ?? "general")}
              >
                {variants.map((variant) => (
                  <option key={variant} value={variant}>{variant}</option>
                ))}
              </select>
            </label>
            <label>
              <input
                checked={choice?.choice === "variant"}
                name={radioName}
                onChange={() => onChoice({ choice: "variant" })}
                type="radio"
              />
              作为新变体
              <input
                onChange={(event) => onChoice({ variantName: event.target.value })}
                placeholder={diff.suggested.variant}
                type="text"
                value={choice?.variantName ?? ""}
              />
            </label>
            <label>
              <input
                checked={choice?.choice === "separate"}
                name={radioName}
                onChange={() => onChoice({ choice: "separate" })}
                type="radio"
              />
              作为独立 Skill
              <input
                onChange={(event) => onChoice({ separateName: event.target.value })}
                placeholder={diff.suggested.separate}
                type="text"
                value={choice?.separateName ?? ""}
              />
            </label>
          </div>
          {diff.comparisons.map((comparison) => (
            <div className="library-import-comparison" key={comparison.variant}>
              <div>
                变体 {comparison.variant}
                {comparison.targets.length > 0 && `（目标：${comparison.targets.join("、")}）`}
                {" "}最新修订 {comparison.version} · {comparison.revision.replace(/^sha256:/, "").slice(0, 12)} ·{" "}
                {formatTime(comparison.importedAt)}
              </div>
              <div className="library-muted">
                已有来源 {comparison.origins.map(originLabel).join("、") || "来源未知"}
              </div>
              <div className="library-import-diff-list">
                <div>新增 {comparison.added.map((path) => <code key={path}>{path}</code>)}</div>
                <div>删除 {comparison.removed.map((path) => <code key={path}>{path}</code>)}</div>
                {comparison.modified.map((modified) => (
                  <div key={modified.path}>
                    修改 <code>{modified.path}</code>（{modified.summary}）
                    {modified.lineDiff && <pre className="library-import-diff-lines">{modified.lineDiff}</pre>}
                  </div>
                ))}
              </div>
            </div>
          ))}
        </>
      )}
    </div>
  );
}

/** 占用整页的单项任务；关闭后回到三栏列表。 */
type Tool = "import" | "takeover" | "upstream" | "drafts" | "ai" | "edits" | "trash";

const TOOL_TITLES: Record<Tool, string> = {
  import: "导入 Skill",
  takeover: "接管 Harness 里已有的 Skill",
  upstream: "检查上游更新",
  drafts: "草稿",
  ai: "AI 分类待审",
  edits: "本机修改",
  trash: "回收站与历史",
};

export function LibrarySkillsPanel({
  listing,
  initialTool,
  onImported,
}: {
  listing: LibraryListing;
  initialTool?: "add" | "ai" | "edits" | null;
  onImported: () => Promise<void> | void;
}) {
  const [tool, setTool] = useState<Tool | null>(initialTool === "add" ? "import" : initialTool ?? null);
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedName, setSelectedName] = useState<string | null>(null);
  const [detail, setDetail] = useState<LibrarySkillEntry | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailCollapsed, setDetailCollapsedState] = useState(readDetailCollapsed);
  const [filePreviews, setFilePreviews] = useState<Record<string, FilePreviewState>>({});
  const [agents, setAgents] = useState<AgentProfile[]>([]);
  const [currentListing, setCurrentListing] = useState(listing);
  const [removal, setRemoval] = useState<{ variant?: string; version?: string } | null>(null);
  const [removing, setRemoving] = useState(false);
  const [removalError, setRemovalError] = useState<string | null>(null);
  const [copyingDraftRevision, setCopyingDraftRevision] = useState<string | null>(null);
  const [draftCopyError, setDraftCopyError] = useState<string | null>(null);
  const draftPanelRef = useRef<LibraryDraftsHandle | null>(null);
  const [history, setHistory] = useState<LibraryHistory | null>(null);
  const [recommendError, setRecommendError] = useState<string | null>(null);
  const [recommending, setRecommending] = useState<string | null>(null);
  const [detailReloadToken, setDetailReloadToken] = useState(0);
  const [aiReviewCount, setAiReviewCount] = useState(0);
  const [importSource, setImportSource] = useState("");
  const [importScan, setImportScan] = useState<ImportScan | null>(null);
  const [selectedImportPaths, setSelectedImportPaths] = useState<string[]>([]);
  const [scanningImport, setScanningImport] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [importNotice, setImportNotice] = useState<string | null>(null);
  const [importDiffs, setImportDiffs] = useState<Record<string, CompareItem>>({});
  const [importDiffLoading, setImportDiffLoading] = useState<string | null>(null);
  const [sameNameChoices, setSameNameChoices] = useState<Record<string, SameNameChoiceState>>({});
  const [pendingImportPaths, setPendingImportPaths] = useState<string[]>([]);
  const [takeoverScan, setTakeoverScan] = useState<HarnessScan | null>(null);
  const [selectedTakeoverIds, setSelectedTakeoverIds] = useState<string[]>([]);
  const [scanningTakeover, setScanningTakeover] = useState(false);
  const [takingOver, setTakingOver] = useState(false);
  const [takeoverError, setTakeoverError] = useState<string | null>(null);
  const [takeoverNotice, setTakeoverNotice] = useState<string | null>(null);
  const [takeoverDiffs, setTakeoverDiffs] = useState<Record<string, CompareItem>>({});
  const [takeoverDiffLoading, setTakeoverDiffLoading] = useState<string | null>(null);
  const [takeoverChoices, setTakeoverChoices] = useState<Record<string, SameNameChoiceState>>({});
  const [pendingTakeoverIds, setPendingTakeoverIds] = useState<string[]>([]);
  const [categoryListing, setCategoryListing] = useState<CategoryListing | null>(null);
  const [categoryFilter, setCategoryFilter] = useState<CategoryFilter>({ kind: "all" });
  const [categoryEditing, setCategoryEditing] = useState(false);
  const [categoryChecked, setCategoryChecked] = useState<string[]>([]);
  const [categoryError, setCategoryError] = useState<string | null>(null);
  const [categoryBusy, setCategoryBusy] = useState(false);

  useEffect(() => {
    setCurrentListing(listing);
  }, [listing]);

  function reloadCategories() {
    return api.listLibraryCategories()
      .then((result) => setCategoryListing(result))
      .catch(() => setCategoryListing(null));
  }

  function reloadAiReviewCount() {
    return api.listAiClassifyReviews()
      .then((result) => setAiReviewCount(result.items.length))
      .catch(() => setAiReviewCount(0));
  }

  useEffect(() => {
    void reloadCategories();
    void reloadAiReviewCount();
  }, []);

  useEffect(() => {
    if (categoryFilter.kind !== "category" || !categoryListing) return;
    const exists = categoryListing.categories.some(
      (category) => category.name.trim().toLowerCase() === categoryFilter.name.trim().toLowerCase(),
    );
    if (!exists) setCategoryFilter({ kind: "all" });
  }, [categoryListing, categoryFilter]);

  useEffect(() => {
    setCategoryEditing(false);
    setCategoryError(null);
  }, [selectedName]);

  async function afterCategoryChange() {
    await Promise.all([reloadCategories(), Promise.resolve(onImported())]);
    setDetailReloadToken((token) => token + 1);
  }

  function followRename(from: string, to: string) {
    setCategoryFilter((current) => (
      current.kind === "category" && current.name.trim().toLowerCase() === from.trim().toLowerCase()
        ? { kind: "category", name: to }
        : current
    ));
  }

  const filteredSkills = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    let skills = currentListing.skills;
    if (categoryFilter.kind === "uncategorized") {
      skills = skills.filter((skill) => skill.categories.length === 0);
    } else if (categoryFilter.kind === "category") {
      const wanted = categoryFilter.name.trim().toLowerCase();
      skills = skills.filter((skill) => (
        skill.categories.some((category) => category.name.trim().toLowerCase() === wanted)
      ));
    }
    if (!query) return skills;
    return skills.filter((skill) => skill.name.toLowerCase().includes(query));
  }, [currentListing.skills, searchQuery, categoryFilter]);

  useEffect(() => {
    let cancelled = false;
    api.listAgents()
      .then((profiles) => {
        if (!cancelled) setAgents(profiles);
      })
      .catch(() => {
        if (!cancelled) setAgents([]);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  function startCategoryEdit() {
    if (!detail) return;
    setCategoryChecked(detail.categories.map((category) => category.name));
    setCategoryEditing(true);
    setCategoryError(null);
  }

  function toggleCategoryChecked(name: string, checked: boolean) {
    setCategoryChecked((current) => (
      checked ? [...current, name] : current.filter((item) => item !== name)
    ));
  }

  function saveCategories() {
    if (!detail) return;
    setCategoryBusy(true);
    setCategoryError(null);
    api.setLibrarySkillCategories(detail.name, categoryChecked)
      .then(async () => {
        setCategoryEditing(false);
        await afterCategoryChange();
      })
      .catch((error) => setCategoryError(String(error)))
      .finally(() => setCategoryBusy(false));
  }

  function unlockCategories() {
    if (!detail) return;
    setCategoryBusy(true);
    setCategoryError(null);
    api.unlockLibrarySkillCategories(detail.name)
      .then(afterCategoryChange)
      .catch((error) => setCategoryError(String(error)))
      .finally(() => setCategoryBusy(false));
  }

  useEffect(() => {
    if (!selectedName) return;
    let cancelled = false;
    setDetailLoading(true);
    setDetailError(null);
    setDetail(null);
    setHistory(null);
    setRecommendError(null);
    setFilePreviews({});
    api.getLibrarySkill(selectedName)
      .then((skill) => {
        if (!cancelled) setDetail(skill);
      })
      .catch((error) => {
        if (!cancelled) setDetailError(String(error));
      })
      .finally(() => {
        if (!cancelled) setDetailLoading(false);
      });
    api.getLibrarySkillHistory(selectedName)
      .then((result) => {
        if (!cancelled) setHistory(result);
      })
      .catch(() => {
        if (!cancelled) setHistory(null);
      });
    return () => {
      cancelled = true;
    };
  }, [selectedName, detailReloadToken]);

  function setRecommended(variantName: string, version: string, revision: string) {
    if (!selectedName) return;
    setRecommendError(null);
    setRecommending(revision);
    api.setLibraryRecommended(selectedName, variantName, version, revision)
      .then(() => {
        setDetailReloadToken((token) => token + 1);
      })
      .catch((error) => {
        setRecommendError(String(error));
      })
      .finally(() => {
        setRecommending(null);
      });
  }

  function selectSkill(name: string) {
    setSelectedName(name);
  }

  function replaceDetail(skill: LibrarySkillEntry) {
    if (selectedName === skill.name) setDetail(skill);
  }

  function setDetailCollapsed(collapsed: boolean) {
    setDetailCollapsedState(collapsed);
    window.localStorage.setItem(DETAIL_COLLAPSED_KEY, collapsed ? "1" : "0");
  }

  async function refreshLibraryData() {
    const freshListing = await api.listLibrarySkills();
    setCurrentListing(freshListing);
    if (selectedName) {
      const freshDetail = await api.getLibrarySkill(selectedName);
      setDetail(freshDetail);
    }
  }

  async function confirmRemoval() {
    if (!detail || !removal) return;
    setRemoving(true);
    setRemovalError(null);
    try {
      await api.deleteLibraryItem(detail.name, removal.variant, removal.version);
      if (removal.variant) {
        await refreshLibraryData();
      } else {
        setSelectedName(null);
        setDetail(null);
        setCurrentListing(await api.listLibrarySkills());
      }
      setRemoval(null);
      await reloadCategories();
      await onImported();
    } catch (error) {
      setRemovalError(String(error));
    } finally {
      setRemoving(false);
    }
  }

  async function copyRevisionAsDraft(revision: LibraryRevisionEntry) {
    setCopyingDraftRevision(revision.revision);
    setDraftCopyError(null);
    try {
      const draft = await api.createDraft(revision.revision);
      setTool("drafts");
      await draftPanelRef.current?.refreshAndSelect(draft.id);
    } catch (cause) {
      setDraftCopyError(String(cause));
    } finally {
      setCopyingDraftRevision(null);
    }
  }

  function resetImportScan() {
    setImportScan(null);
    setSelectedImportPaths([]);
    setImportDiffs({});
    setImportDiffLoading(null);
    setSameNameChoices({});
    setPendingImportPaths([]);
  }

  function changeImportSource(source: string) {
    setImportSource(source);
    resetImportScan();
    setImportError(null);
    setImportNotice(null);
  }

  async function chooseImport(pick: () => Promise<string | null>) {
    setTool("import");
    const selected = await pick();
    if (!selected) return;
    changeImportSource(selected);
    scanImportSource(selected);
  }

  function scanImportSource(chosen?: string) {
    const source = (chosen ?? importSource).trim();
    if (!source) {
      setImportError("请输入文件夹路径、ZIP 文件或 Git URL");
      return;
    }
    setScanningImport(true);
    setImportError(null);
    setImportNotice(null);
    api.scanLibraryImport(source)
      .then((scan) => {
        setImportScan(scan);
        setSelectedImportPaths([]);
        setImportDiffs({});
        setSameNameChoices({});
        setPendingImportPaths([]);
      })
      .catch((error) => {
        resetImportScan();
        setImportError(String(error));
      })
      .finally(() => {
        setScanningImport(false);
      });
  }

  function toggleImportPath(path: string, checked: boolean) {
    setSelectedImportPaths((current) => (
      checked ? [...current, path] : current.filter((item) => item !== path)
    ));
  }

  function updateSameNameChoice(path: string, update: Partial<SameNameChoiceState>) {
    setSameNameChoices((current) => {
      const existing = current[path] ?? {
        choice: null,
        historyVariant: "general",
        variantName: "",
        separateName: "",
      };
      return { ...current, [path]: { ...existing, ...update } };
    });
  }

  function loadImportDiff(path: string) {
    const source = importSource.trim();
    if (!source) return;
    setImportDiffLoading(path);
    setImportError(null);
    api.compareLibraryImport(source, [path])
      .then((outcome) => {
        const item = outcome.items.find((entry) => entry.path === path);
        if (!item) {
          setImportError(`比较结果中没有 ${path}`);
          return;
        }
        setImportDiffs((current) => ({ ...current, [path]: item }));
        const variants = item.comparisons.map((comparison) => comparison.variant);
        updateSameNameChoice(path, {
          historyVariant: variants.includes("general") ? "general" : variants[0] ?? "general",
        });
      })
      .catch((error) => {
        setImportError(String(error));
      })
      .finally(() => {
        setImportDiffLoading(null);
      });
  }

  function importSelectedSkills() {
    const source = importSource.trim();
    if (!source || !selectedImportPaths.length) return;
    const decisions = selectedImportPaths.flatMap((path) => {
      const state = sameNameChoices[path];
      if (!state?.choice) return [];
      const name = state.choice === "history"
        ? state.historyVariant || null
        : state.choice === "variant"
          ? state.variantName.trim() || null
          : state.separateName.trim() || null;
      return [{ path, choice: state.choice, name }];
    });
    setImporting(true);
    setImportError(null);
    setImportNotice(null);
    api.importLibrarySkills(source, selectedImportPaths, decisions)
      .then(async (outcome) => {
        const pendingPaths = outcome.pending.map((item) => item.path);
        let notice = `已导入 ${outcome.imported.length} 个技能`;
        if (outcome.pending.length > 0) {
          notice += `；${outcome.pending.length} 个同名项等待确认：${pendingPaths.join("、")}（未入库）`;
        }
        setImportNotice(notice);
        setSelectedImportPaths(pendingPaths);
        setPendingImportPaths(pendingPaths);
        setImportDiffs({});
        setSameNameChoices({});
        await onImported();
        // 全部入库就收起扫描结果；还有同名项等决定时才留在这一页。
        if (pendingPaths.length === 0) {
          setImportScan(null);
          return;
        }
        try {
          setImportScan(await api.scanLibraryImport(source));
        } catch {
          resetImportScan();
        }
      })
      .catch((error) => {
        setImportError(String(error));
      })
      .finally(() => {
        setImporting(false);
      });
  }

  function importKindLabel(kind: string): string {
    if (kind === "folder") return "文件夹";
    if (kind === "zip") return "ZIP";
    if (kind === "git") return "Git";
    return kind;
  }

  function scanHarnesses() {
    setScanningTakeover(true);
    setTakeoverError(null);
    setTakeoverNotice(null);
    api.scanHarnessSkills()
      .then((scan) => {
        setTakeoverScan(scan);
        setSelectedTakeoverIds([]);
        setTakeoverDiffs({});
        setTakeoverChoices({});
        setPendingTakeoverIds([]);
      })
      .catch((error) => {
        setTakeoverScan(null);
        setTakeoverError(String(error));
      })
      .finally(() => {
        setScanningTakeover(false);
      });
  }

  function toggleTakeoverId(id: string, checked: boolean) {
    setSelectedTakeoverIds((current) => (
      checked ? [...current, id] : current.filter((item) => item !== id)
    ));
  }

  function updateTakeoverChoice(id: string, update: Partial<SameNameChoiceState>) {
    setTakeoverChoices((current) => {
      const existing = current[id] ?? {
        choice: null,
        historyVariant: "general",
        variantName: "",
        separateName: "",
      };
      return { ...current, [id]: { ...existing, ...update } };
    });
  }

  function loadTakeoverDiff(skill: HarnessSkill) {
    const source = skill.copies[0]?.path;
    if (!source) return;
    setTakeoverDiffLoading(skill.id);
    setTakeoverError(null);
    api.compareLibraryImport(source, ["."])
      .then((outcome) => {
        const item = outcome.items.find((entry) => entry.path === ".") ?? outcome.items[0];
        if (!item) {
          setTakeoverError(`比较结果中没有 ${source}`);
          return;
        }
        setTakeoverDiffs((current) => ({ ...current, [skill.id]: item }));
        const variants = item.comparisons.map((comparison) => comparison.variant);
        updateTakeoverChoice(skill.id, {
          historyVariant: variants.includes("general") ? "general" : variants[0] ?? "general",
        });
      })
      .catch((error) => {
        setTakeoverError(String(error));
      })
      .finally(() => {
        setTakeoverDiffLoading(null);
      });
  }

  function takeOverSelectedSkills() {
    if (!selectedTakeoverIds.length) return;
    const decisions = selectedTakeoverIds.flatMap((id) => {
      const state = takeoverChoices[id];
      if (!state?.choice) return [];
      const name = state.choice === "history"
        ? state.historyVariant || null
        : state.choice === "variant"
          ? state.variantName.trim() || null
          : state.separateName.trim() || null;
      return [{ path: id, choice: state.choice, name }];
    });
    setTakingOver(true);
    setTakeoverError(null);
    setTakeoverNotice(null);
    api.takeOverHarnessSkills(selectedTakeoverIds, decisions)
      .then(async (outcome) => {
        const pendingIds = outcome.pending.map((item) => item.id);
        let notice = `已接管 ${outcome.imported.length} 个技能；Harness 中的原件保持不变，需在分发预览中确认后才登记为本程序管理`;
        if (outcome.pending.length > 0) {
          notice += `；${outcome.pending.length} 个同名项等待确认`;
        }
        setTakeoverNotice(notice);
        setSelectedTakeoverIds(pendingIds);
        setPendingTakeoverIds(pendingIds);
        setTakeoverDiffs({});
        setTakeoverChoices({});
        await onImported();
        try {
          setTakeoverScan(await api.scanHarnessSkills());
        } catch {
          setTakeoverScan(null);
        }
      })
      .catch((error) => {
        setTakeoverError(String(error));
      })
      .finally(() => {
        setTakingOver(false);
      });
  }

  function loadFilePreview(revision: string, path: string) {
    const key = `${revision}\n${path}`;
    if (filePreviews[key]?.status === "loading" || filePreviews[key]?.status === "loaded") return;
    setFilePreviews((current) => ({ ...current, [key]: { status: "loading" } }));
    api.readLibraryRevisionFile(revision, path)
      .then((content) => {
        setFilePreviews((current) => ({ ...current, [key]: { status: "loaded", content } }));
      })
      .catch((error) => {
        setFilePreviews((current) => ({ ...current, [key]: { status: "error", error: String(error) } }));
      });
  }

  /** 面板里可能恢复、入库或改过分类，回到列表时重新读取。 */
  function closeTool() {
    setTool(null);
    setDetailReloadToken((token) => token + 1);
    void Promise.all([refreshLibraryData(), reloadCategories(), reloadAiReviewCount()]).catch((error) => setDetailError(String(error)));
  }

  const addEntries: MenuEntry[] = [
    { label: "从文件夹导入", hint: "扫描后勾选，保留多个技能各自的目录", onSelect: () => void chooseImport(pickImportFolder) },
    { label: "从 ZIP 导入", onSelect: () => void chooseImport(pickImportZip) },
    { label: "从 Git 网址导入", hint: "可指定分支和子目录", onSelect: () => setTool("import") },
    {
      label: "接管 Harness 里已有的 Skill",
      hint: "复制进资源库，原件保持不变",
      onSelect: () => {
        setTool("takeover");
        scanHarnesses();
      },
    },
  ];
  const moreEntries: MenuEntry[] = [
    { label: "检查上游更新", onSelect: () => setTool("upstream") },
    { label: "草稿", onSelect: () => setTool("drafts") },
    { label: `AI 分类待审（${aiReviewCount}）`, onSelect: () => setTool("ai") },
    { label: "本机修改", onSelect: () => setTool("edits") },
    { label: "回收站与历史", onSelect: () => setTool("trash") },
  ];

  return (
    <div className="skills-page">
      <header className="page-head">
        {tool && (
          <button className="btn btn-secondary btn-sm" onClick={closeTool} type="button">返回列表</button>
        )}
        <h1>{tool ? TOOL_TITLES[tool] : "Skills"}</h1>
        <span className="page-head-space" />
        {!tool && (
          <input
            aria-label="搜索资源库 Skill"
            className="library-search"
            onChange={(event) => setSearchQuery(event.target.value)}
            placeholder="按名称搜索"
            type="search"
            value={searchQuery}
          />
        )}
        <Menu entries={moreEntries} label="更多" />
        <Menu entries={addEntries} label="添加" primary />
      </header>
      <div className={`library-tool${tool ? "" : " hidden"}`}>
      {tool === "upstream" && (
        <LibraryUpstreamPanel
          onChanged={async () => {
            await refreshLibraryData();
            await onImported();
          }}
        />
      )}
      {tool === "import" && (
        <section className="library-import" aria-label="导入技能">
          <div className="library-import-controls">
            <input
              aria-label="导入来源"
              className="library-import-input"
              onChange={(event) => changeImportSource(event.target.value)}
              placeholder="文件夹路径、ZIP 文件或 Git URL（可用 …/tree/<分支>/<子目录> 指定仓库子目录）"
              type="text"
              value={importSource}
            />
            <button className="btn btn-secondary" onClick={() => void chooseImport(pickImportFolder)} type="button">
              选择文件夹
            </button>
            <button className="btn btn-secondary" onClick={() => void chooseImport(pickImportZip)} type="button">
              选择 ZIP
            </button>
            <button
              className="btn btn-primary"
              disabled={scanningImport || !importSource.trim()}
              onClick={() => scanImportSource()}
              type="button"
            >
              {scanningImport ? "扫描中…" : "扫描"}
            </button>
          </div>
          {importError && <div className="library-error">{importError}</div>}
          {importNotice && <div className="library-import-notice">{importNotice}</div>}
          {importScan && (
            <div className="library-import-result">
              <div className="library-import-source">
                来源：{importKindLabel(importScan.source.kind)} · {importScan.source.location}
                {importScan.source.kind === "git" && (
                  <span>
                    {" · "}{importScan.source.ref ?? "默认分支"} · {importScan.source.subpath ?? "仓库根"} ·{" "}
                    {(importScan.source.commit ?? "").slice(0, 12) || "未知提交"}
                  </span>
                )}
              </div>
              <div className="library-import-items">
                {importScan.skills.map((skill) => {
                  const checked = selectedImportPaths.includes(skill.path);
                  const pending = pendingImportPaths.includes(skill.path);
                  const diff = importDiffs[skill.path];
                  const choice = sameNameChoices[skill.path];
                  return (
                    <div className={`library-import-item${pending ? " pending" : ""}`} key={skill.path}>
                      <label className="library-import-summary">
                        <input
                          checked={checked}
                          onChange={(event) => toggleImportPath(skill.path, event.target.checked)}
                          type="checkbox"
                        />
                        <span className="library-import-name">{skill.name}</span>
                        <span className="library-muted">{skill.description ?? "无简介"}</span>
                        <span className="library-import-location">{skill.location}</span>
                      </label>
                      {skill.existingSkill && (
                        <span className="library-import-existing">
                          资源库已有同名 Skill「{skill.existingSkill}」：需确认处理方式（不会自动合并）
                        </span>
                      )}
                      {skill.existingSkill && (
                        <button
                          className="btn btn-secondary library-import-compare"
                          disabled={importDiffLoading === skill.path}
                          onClick={() => loadImportDiff(skill.path)}
                          type="button"
                        >
                          {importDiffLoading === skill.path ? "比较中…" : "查看差异"}
                        </button>
                      )}
                      {diff && (
                        <SameNameDiffView
                          diff={diff}
                          choice={choice}
                          radioName={`decision-${skill.path}`}
                          onChoice={(update) => updateSameNameChoice(skill.path, update)}
                        />
                      )}
                    </div>
                  );
                })}
              </div>
              <button
                className="btn btn-primary"
                disabled={importing || selectedImportPaths.length === 0}
                onClick={importSelectedSkills}
                type="button"
              >
                {importing ? "导入中…" : `导入所选（${selectedImportPaths.length}）`}
              </button>
            </div>
          )}
        </section>
      )}
      {tool === "takeover" && (
        <section className="library-import" aria-label="发现已有技能">
          <div className="library-import-controls">
            <button
              className="btn btn-primary"
              disabled={scanningTakeover}
              onClick={scanHarnesses}
              type="button"
            >
              {scanningTakeover ? "扫描中…" : "扫描 Harness"}
            </button>
            <span className="library-muted">扫描各 Harness 中尚未管理的技能；接管不会改动原件</span>
          </div>
          {takeoverError && <div className="library-error">{takeoverError}</div>}
          {takeoverNotice && <div className="library-import-notice">{takeoverNotice}</div>}
          {takeoverScan && (
            <div className="library-import-result">
              {takeoverScan.harnesses.map((harness) => (
                <div className="library-import-harness" key={harness.id}>
                  <span className="library-import-name">{harness.name}</span>
                  <span className="library-import-location">{harness.skillsPath}</span>
                  <span className="library-muted">
                    未管理 {harness.unmanaged} · 已管理 {harness.managed}
                  </span>
                  {harness.message && (
                    <span className="library-import-existing">异常：{harness.message}</span>
                  )}
                </div>
              ))}
              {!takeoverScan.skills.length && (
                <div className="library-empty">没有发现未管理的技能</div>
              )}
              <div className="library-import-items">
                {takeoverScan.skills.map((skill) => {
                  const checked = selectedTakeoverIds.includes(skill.id);
                  const pending = pendingTakeoverIds.includes(skill.id);
                  const diff = takeoverDiffs[skill.id];
                  const choice = takeoverChoices[skill.id];
                  const sameName = !!skill.existingSkill && !skill.inLibrary;
                  const pendingConfirmation = skill.copies.some((copy) => copy.status === "pendingConfirmation");
                  return (
                    <div className={`library-import-item${pending ? " pending" : ""}`} key={skill.id}>
                      <label className="library-import-summary">
                        <input
                          checked={checked}
                          onChange={(event) => toggleTakeoverId(skill.id, event.target.checked)}
                          type="checkbox"
                        />
                        <span className="library-import-name">{skill.name}</span>
                        <span className="library-muted">{skill.description ?? "无简介"}</span>
                      </label>
                      <div className="library-import-location">
                        所在 Harness：{skill.harnesses.map((harness) => harness.name).join("、")}
                      </div>
                      {skill.copies.map((copy) => (
                        <div className="library-import-location" key={`${copy.harness}-${copy.path}`}>
                          位置 {copy.path}
                          {copy.link ? `（链接 → ${copy.link}）` : ""}
                        </div>
                      ))}
                      {skill.inLibrary && (
                        <span className="badge badge-success">资源库已有相同内容</span>
                      )}
                      {sameName && (
                        <span className="library-import-existing">同名，需确认处理方式（不会自动合并）</span>
                      )}
                      {pendingConfirmation && (
                        <span className="badge badge-warning">已接管，待在分发预览中确认登记</span>
                      )}
                      {sameName && (
                        <button
                          className="btn btn-secondary library-import-compare"
                          disabled={takeoverDiffLoading === skill.id}
                          onClick={() => loadTakeoverDiff(skill)}
                          type="button"
                        >
                          {takeoverDiffLoading === skill.id ? "比较中…" : "查看差异"}
                        </button>
                      )}
                      {diff && (
                        <SameNameDiffView
                          diff={diff}
                          choice={choice}
                          radioName={`decision-takeover-${skill.id}`}
                          onChoice={(update) => updateTakeoverChoice(skill.id, update)}
                        />
                      )}
                    </div>
                  );
                })}
              </div>
              <button
                className="btn btn-primary"
                disabled={takingOver || selectedTakeoverIds.length === 0}
                onClick={takeOverSelectedSkills}
                type="button"
              >
                {takingOver ? "接管中…" : `接管所选（${selectedTakeoverIds.length}）`}
              </button>
              {takeoverScan.warnings.length > 0 && (
                <div className="library-import-warnings">
                  {takeoverScan.warnings.map((warning) => (
                    <div className="library-muted" key={warning}>! {warning}</div>
                  ))}
                </div>
              )}
            </div>
          )}
        </section>
      )}
      {tool === "trash" && <LibraryTrashPanel />}
      {tool === "ai" && (
        <section className="library-import" aria-label="AI 自动分类待审">
          <AiClassifyReviewPanel
            onLibraryChanged={async () => {
              await refreshLibraryData();
              await reloadAiReviewCount();
              await Promise.resolve(onImported());
            }}
          />
        </section>
      )}
      {tool === "edits" && (
        <section className="library-import" aria-label="本机修改与目录冲突保护">
          <LocalEditsPanel />
        </section>
      )}
        {/* 一直挂着：过期清理提醒和「复制为草稿」都要用到它 */}
        <div className={tool === "drafts" ? "" : "hidden"}>
          <LibraryDraftsPanel
            customAgents={agents.filter((agent) => agent.type === "custom")}
            onLibraryChanged={refreshLibraryData}
            ref={draftPanelRef}
          />
        </div>
      </div>
      <div className={`library-body${detailCollapsed ? " detail-collapsed" : ""}${tool ? " hidden" : ""}`}>
        <LibraryCategoryColumn
          filter={categoryFilter}
          listing={categoryListing}
          onChanged={afterCategoryChange}
          onRenamed={followRename}
          onSelectFilter={setCategoryFilter}
        />
        <div className="library-list" aria-label="资源库 Skill 列表">
          {filteredSkills.map((skill) => {
            const revisions = allRevisions(skill);
            const variantCount = skill.variants.length;
            const versionCount = skill.variants.reduce((count, variant) => count + variant.versions.length, 0);
            const warning = revisionWarning(revisions);
            return (
              <div
                className={`library-row${selectedName === skill.name ? " selected" : ""}`}
                key={skill.name}
                onClick={() => selectSkill(skill.name)}
                onKeyDown={(event) => handleCardActivation(event, () => selectSkill(skill.name))}
                role="button"
                tabIndex={0}
              >
                <div className="library-row-main">
                  <span className="library-row-name">{skill.name}</span>
                  {skill.categories.map((category) => (
                    <span className="badge badge-user-tag" key={category.name}>
                      {category.name}{category.locked ? " · 锁定" : ""}
                    </span>
                  ))}
                  {warning && <span className="badge badge-warning">{warning}</span>}
                </div>
                <div className="library-row-counts" title={`${variantCount} 变体 · ${versionCount} 版本 · ${revisions.length} 修订`}>
                  {skill.variants.find((variant) => variant.recommended)?.recommended?.version ?? "未推荐"}
                </div>
              </div>
            );
          })}
          {!currentListing.skills.length && <div className="library-empty">资源库还是空的。点右上角「添加」，从文件夹、ZIP、Git 网址导入，或接管 Harness 里已有的 Skill。</div>}
          {!!currentListing.skills.length && !filteredSkills.length && (
            <div className="library-empty">没有匹配的资源库 Skill</div>
          )}
        </div>
        {detailCollapsed ? (
          <div className="library-detail-collapsed">
            <button className="btn btn-secondary btn-sm" onClick={() => setDetailCollapsed(false)} type="button">
              展开详情
            </button>
          </div>
        ) : (
          <aside className="library-detail" aria-label="资源库 Skill 详情">
            <div className="library-detail-header">
              <div>
                <div className="card-title">{detail?.name ?? selectedName ?? "Skill 详情"}</div>
                {detail && (
                  <div className="library-detail-categories">
                    {detail.categories.length ? detail.categories.map((category) => (
                      <span className="badge badge-user-tag" key={category.name}>
                        {category.name}{category.locked ? " · 锁定" : ""}
                      </span>
                    )) : <span className="library-muted">无分类</span>}
                    <span className={`badge ${detail.categoriesLocked ? "badge-warning" : "badge-muted"}`}>
                      {detail.categoriesLocked ? "已锁定（手动设置）" : "未锁定"}
                    </span>
                    <button
                      className="btn btn-secondary btn-sm"
                      disabled={categoryBusy}
                      onClick={startCategoryEdit}
                      type="button"
                    >
                      编辑分类
                    </button>
                    {detail.categoriesLocked && (
                      <button
                        className="btn btn-secondary btn-sm"
                        disabled={categoryBusy}
                        onClick={unlockCategories}
                        type="button"
                      >
                        解锁
                      </button>
                    )}
                  </div>
                )}
                {detail && categoryEditing && (
                  <div className="library-category-editor">
                    {(categoryListing?.categories ?? []).map((category) => (
                      <label className="library-category-checkbox" key={category.name}>
                        <input
                          checked={categoryChecked.includes(category.name)}
                          onChange={(event) => toggleCategoryChecked(category.name, event.target.checked)}
                          type="checkbox"
                        />
                        {category.name}
                      </label>
                    ))}
                    <div className="library-category-editor-actions">
                      <button className="btn btn-primary btn-sm" disabled={categoryBusy} onClick={saveCategories} type="button">
                        {categoryChecked.length ? "保存并锁定" : "清空为待分类"}
                      </button>
                      <button
                        className="btn btn-secondary btn-sm"
                        disabled={categoryBusy}
                        onClick={() => setCategoryEditing(false)}
                        type="button"
                      >
                        取消
                      </button>
                    </div>
                    {categoryError && <div className="library-error">{categoryError}</div>}
                  </div>
                )}
                {detail && !categoryEditing && categoryError && (
                  <div className="library-error">{categoryError}</div>
                )}
              </div>
              <div className="library-detail-actions">
                {detail && !detailLoading && (
                  <button className="btn btn-secondary btn-sm" onClick={() => setRemoval({})} type="button">
                    删除 Skill
                  </button>
                )}
                <button className="btn btn-secondary btn-sm" onClick={() => setDetailCollapsed(true)} type="button">
                  收起详情
                </button>
              </div>
            </div>
            {!selectedName && <div className="library-empty">选择一个 Skill 查看详情</div>}
            {detailLoading && <div className="library-empty">加载详情中…</div>}
            {detailError && <div className="library-error">{detailError}</div>}
            {draftCopyError && <div className="library-error">{draftCopyError}</div>}
            {detail && !detailLoading && (
              <div className="library-detail-content">
                <LibraryInstallPanel skillName={detail.name} variants={detail.variants} />
                {detail.variants.map((variant) => (
                  <section className="library-variant" key={variant.name}>
                    <div className="library-variant-title">
                      变体 {variant.name} · {variant.targets.length ? variant.targets.join("、") : "通用"}
                      {detail.variants.length > 1 && (
                        <button className="btn btn-secondary btn-sm" onClick={() => setRemoval({ variant: variant.name })} type="button">
                          删除变体
                        </button>
                      )}
                    </div>
                    {variant.recommended && (
                      <div className="library-recommend-line">
                        推荐 {variant.recommended.version} · {variant.recommended.revision.replace(/^sha256:/, "").slice(0, 12)} ·{" "}
                        {variant.recommended.mode === "auto"
                          ? "首个版本自动推荐"
                          : `手动改选于 ${formatTime(variant.recommended.setAt)}`}
                      </div>
                    )}
                    {recommendError && <div className="library-error">{recommendError}</div>}
                    {variant.versions.map((version) => (
                      <div className="library-version" key={version.version}>
                        <div className="library-version-title">
                          版本 {version.version}
                          {version.versionInferred && <span className="badge badge-muted">推断</span>}
                          {!version.revisions.some((revision) => revision.revision === variant.recommended?.revision) && (
                            <button
                              className="btn btn-secondary btn-sm"
                              onClick={() => setRemoval({ variant: variant.name, version: version.version })}
                              type="button"
                            >
                              删除版本
                            </button>
                          )}
                        </div>
                        {version.revisions.map((revision) => (
                          <article className="library-revision" key={revision.revision}>
                            <div className="library-revision-top">
                              {integrityBadge(revision)}
                              {protectionBadge(revision)}
                              <span className="library-muted" title={revision.importedAt}>
                                入库 {formatTime(revision.importedAt)}
                              </span>
                              {variant.recommended?.revision === revision.revision ? (
                                <span className="badge badge-success">推荐</span>
                              ) : (
                                <button
                                  className="btn btn-secondary btn-sm"
                                  disabled={recommending !== null}
                                  onClick={() => setRecommended(variant.name, version.version, revision.revision)}
                                  type="button"
                                >
                                  设为推荐
                                </button>
                              )}
                            </div>
                            <div className="library-fingerprint">{revision.revision}</div>
                            <div className="library-origins">
                              {revision.origins.map((origin, index) => (
                                <div key={`${originLabel(origin)}-${index}`}>{originLabel(origin)}</div>
                              ))}
                            </div>
                            {!!revision.pendingTargets?.length && (
                              <div className="library-muted">
                                待补验：{revision.pendingTargets.map((pending) =>
                                  `${pending.targetName}（${pending.target}）${pending.targetConfigured ? "" : "（本机未配置）"}`,
                                ).join("、")}
                              </div>
                            )}
                            {revision.distributableTo && (
                              <div className="library-muted">
                                可分发到：{revision.distributableTo.length ? revision.distributableTo.join("、") : "无（尚无通过验证的目标）"}
                              </div>
                            )}
                            <div className="library-revision-actions">
                              <button
                                className="btn btn-secondary btn-sm"
                                disabled={copyingDraftRevision === revision.revision}
                                onClick={() => void copyRevisionAsDraft(revision)}
                                type="button"
                              >
                                {copyingDraftRevision === revision.revision ? "复制中…" : "复制为草稿"}
                              </button>
                            </div>
                            <RevisionVerificationBlock
                              customAgents={agents.filter((agent) => agent.type === "custom")}
                              onDetailReloaded={replaceDetail}
                              revision={revision}
                              skillName={detail.name}
                            />
                            {revision.files && revision.files.length > 0 && (
                              <div className="library-files">
                                {revision.files.map((file) => {
                                  const key = `${revision.revision}\n${file.path}`;
                                  const preview = filePreviews[key];
                                  return (
                                    <div className="library-file" key={file.path}>
                                      <button
                                        className="library-file-button"
                                        onClick={() => loadFilePreview(revision.revision, file.path)}
                                        type="button"
                                      >
                                        {file.path}
                                      </button>
                                      <span className="library-muted">{file.size} 字节</span>
                                      {preview?.status === "loading" && <span className="library-muted">读取中…</span>}
                                      {preview?.status === "error" && <div className="library-error">{preview.error}</div>}
                                      {preview?.status === "loaded" && (
                                        <>
                                          {preview.content.truncated && (
                                            <div className="library-muted">只显示前 256 KiB</div>
                                          )}
                                          <pre className="library-file-preview">{preview.content.text}</pre>
                                        </>
                                      )}
                                    </div>
                                  );
                                })}
                              </div>
                            )}
                          </article>
                        ))}
                      </div>
                    ))}
                    {(() => {
                      const variantHistory = history?.variants.find((entry) => entry.name === variant.name);
                      if (!variantHistory || !variantHistory.history.length) return null;
                      return (
                        <div className="library-history">
                          <div className="library-version-title">历史版本</div>
                          {variantHistory.history.map((entry) => (
                            <div className="library-history-row" key={entry.revision}>
                              <span className="library-muted" title={entry.importedAt}>
                                {formatTime(entry.importedAt)}
                              </span>
                              <span>
                                版本 {entry.version}
                                {entry.versionInferred && <span className="badge badge-muted">推断</span>}
                              </span>
                              <span className="library-fingerprint-inline" title={entry.revision}>
                                {entry.revision.replace(/^sha256:/, "").slice(0, 12)}
                              </span>
                              <span className="library-muted">
                                {entry.origins.map(originLabel).join("、") || "来源未知"}
                              </span>
                              {verificationStatusBadge(entry.verification.status)}
                              {(entry.verification.targets ?? []).map((target) => (
                                <span className="library-history-target" key={target.target}>
                                  <span className="library-muted">{target.targetName}</span>
                                  {verificationStatusBadge(target.status)}
                                </span>
                              ))}
                              {entry.recommended && <span className="badge badge-success">推荐</span>}
                            </div>
                          ))}
                        </div>
                      );
                    })()}
                  </section>
                ))}
              </div>
            )}
          </aside>
        )}
      </div>
      {detail && removal && (
        <ConfirmDialog
          title={`删除 ${[detail.name, removal.variant, removal.version].filter(Boolean).join(" / ")}？`}
          message="会移入资源库回收站，30 天内可以恢复。各 Harness 里已安装的内容不变，要卸载需另外确认。"
          confirmLabel={removing ? "删除中…" : "移入回收站"}
          busy={removing}
          onClose={() => {
            setRemoval(null);
            setRemovalError(null);
          }}
          onConfirm={() => void confirmRemoval()}
        >
          {removalError && <div className="library-error" role="alert">{removalError}</div>}
        </ConfirmDialog>
      )}
    </div>
  );
}
