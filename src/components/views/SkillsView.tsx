import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import { handleCardActivation, matchesTags } from "../../lib/utils";
import type { AgentProfile, AgentSkillCopy, ConflictPolicy, GroupedSkill, InstallResult, LibraryListing, SkillsFilter, SkillUpdateInfo, SkillUpdateResult } from "../../types";
import { LibrarySkillsPanel } from "./LibrarySkillsPanel";
import { SkillInstallDialog } from "./SkillInstallDialog";
import { InstallUrlDialog } from "./InstallUrlDialog";
import { ConfirmDialog } from "../ui/ConfirmDialog";

interface SkillsViewProps {
  skills: GroupedSkill[];
  agents: AgentProfile[];
  busy: boolean;
  noFullCoverageTitles: Set<string>;
  initialFilter?: SkillsFilter;
  focusSkillTitle?: string | null;
  onFocusedSkill?: () => void;
  onDrop: (event: React.DragEvent<HTMLElement>) => void;
  onFolder: () => void;
  onArchive: () => void;
  onSync: (title: string, targetAgentIds: string[], conflictPolicy: ConflictPolicy, sourceAgentId?: string | null) => Promise<InstallResult[]>;
  onUninstall: (skillId: string, agentIds: string[]) => Promise<void>;
  onLoadReadme: (skillPath: string) => Promise<string | null>;
  onRefresh: () => void;
  onToggleNoFullCoverage: (title: string) => Promise<void>;
  onSetSkillTags: (title: string, tags: string[]) => Promise<string[]>;
  skillUpdates?: SkillUpdateInfo[] | null;
  skillUpdatesChecking?: boolean;
  skillUpdating?: boolean;
  onCheckSkillUpdates?: () => Promise<void>;
  onUpdateSkills?: (dirNames: string[]) => Promise<SkillUpdateResult[]>;
}

export function SkillsView({ skills, agents, busy, noFullCoverageTitles, initialFilter = "all", focusSkillTitle, onFocusedSkill, onDrop, onFolder, onArchive, onSync, onUninstall, onLoadReadme, onRefresh, onToggleNoFullCoverage, onSetSkillTags, skillUpdates = null, skillUpdatesChecking = false, skillUpdating = false, onCheckSkillUpdates, onUpdateSkills }: SkillsViewProps) {
  const [selectedSkill, setSelectedSkill] = useState<GroupedSkill | null>(null);
  const [selectedAgents, setSelectedAgents] = useState<string[]>([]);
  const [selectedSourceAgentId, setSelectedSourceAgentId] = useState<string | null>(null);
  const [conflictPolicy, setConflictPolicy] = useState<ConflictPolicy>("backupOverwrite");
  const [lastResults, setLastResults] = useState<InstallResult[]>([]);

  useEffect(() => {
    if (!focusSkillTitle) return;
    const found = skills.find((skill) => skill.title === focusSkillTitle);
    if (found) { void openSync(found); onFocusedSkill?.(); }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusSkillTitle, skills]);
  const [dragging, setDragging] = useState(false);
  const [filter, setFilter] = useState<SkillsFilter>(initialFilter);
  useEffect(() => {
    setFilter(initialFilter);
  }, [initialFilter]);
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedTagFilters, setSelectedTagFilters] = useState<string[]>([]);
  const [deleteTarget, setDeleteTarget] = useState<GroupedSkill | null>(null);
  const [discardConfirm, setDiscardConfirm] = useState(false);
  const [showUrlDialog, setShowUrlDialog] = useState(false);
  const [updateTargets, setUpdateTargets] = useState<SkillUpdateInfo[] | null>(null);
  const [libraryListing, setLibraryListing] = useState<LibraryListing | null>(null);
  const [skillsSection, setSkillsSection] = useState<"library" | "installed">("library");

  useEffect(() => {
    let cancelled = false;
    api.listLibrarySkills()
      .then((listing) => {
        if (!cancelled && listing.initialized) setLibraryListing(listing);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  function reloadLibraryListing() {
    return api.listLibrarySkills()
      .then((listing) => {
        if (listing.initialized) setLibraryListing(listing);
      })
      .catch(() => undefined);
  }

  const updateByTitle = useMemo(() => {
    const map = new Map<string, SkillUpdateInfo>();
    for (const info of skillUpdates ?? []) map.set(info.title.trim().toLowerCase(), info);
    return map;
  }, [skillUpdates]);
  const availableUpdates = useMemo(() => (skillUpdates ?? []).filter((info) => info.state === "updateAvailable"), [skillUpdates]);

  async function confirmUpdate() {
    if (!updateTargets || !onUpdateSkills) return;
    const dirNames = updateTargets.map((info) => info.dirName);
    setUpdateTargets(null);
    await onUpdateSkills(dirNames);
  }

  const statusFilteredSkills = useMemo(() => {
    if (filter === "covered") return skills.filter((s) => s.missingAgentIds.length === 0);
    if (filter === "partial") return skills.filter((s) => s.missingAgentIds.length > 0 && noFullCoverageTitles.has(s.title));
    if (filter === "needed") return skills.filter((s) => s.missingAgentIds.length > 0 && !noFullCoverageTitles.has(s.title));
    return skills;
  }, [skills, filter, noFullCoverageTitles]);

  const displayedSkills = useMemo(() => {
    return statusFilteredSkills
      .filter((skill) => matchesTagFilters(skill, selectedTagFilters))
      .filter((skill) => matchesSkillSearch(skill, searchQuery));
  }, [statusFilteredSkills, selectedTagFilters, searchQuery]);

  const allUserTags = useMemo(() => {
    const tags = new Map<string, string>();
    for (const skill of skills) {
      for (const tag of skill.userTags ?? []) {
        const key = tag.toLowerCase();
        if (!tags.has(key)) tags.set(key, tag);
      }
    }
    return [...tags.values()].sort((a, b) => a.localeCompare(b));
  }, [skills]);

  const coveredCount = useMemo(() => {
    return skills.filter((s) => s.missingAgentIds.length === 0).length;
  }, [skills]);

  const partialCount = useMemo(() => {
    return skills.filter((s) => s.missingAgentIds.length > 0 && noFullCoverageTitles.has(s.title)).length;
  }, [skills, noFullCoverageTitles]);

  const neededCount = useMemo(() => {
    return skills.filter((s) => s.missingAgentIds.length > 0 && !noFullCoverageTitles.has(s.title)).length;
  }, [skills, noFullCoverageTitles]);

  async function openSync(skill: GroupedSkill) {
    const sourceCopy = preferredSourceCopy(skill);
    setSelectedSkill(skill);
    setSelectedSourceAgentId(sourceCopy.agentId);
    setSelectedAgents(skill.copies.filter((copy) => copy.managedByHub && copy.agentId !== skill.universalAgentId).map((copy) => copy.agentId));
    setConflictPolicy("backupOverwrite");
    setLastResults([]);
    if (!sourceCopy.readme) {
      const readme = await onLoadReadme(sourceCopy.skillPath);
      if (readme) {
        setSelectedSkill((current) =>
          current?.title === skill.title
            ? {
                ...current,
                readme,
                bestCopy: current.bestCopy.agentId === sourceCopy.agentId ? { ...current.bestCopy, readme } : current.bestCopy,
                copies: current.copies.map((copy) => copy.agentId === sourceCopy.agentId ? { ...copy, readme } : copy),
              }
            : current,
        );
      }
    }
  }

  async function selectSourceAgent(agentId: string) {
    if (!selectedSkill) return;
    setSelectedSourceAgentId(agentId);
    const copy = selectedSkill.copies.find((candidate) => candidate.agentId === agentId);
    if (!copy || copy.readme) return;
    const readme = await onLoadReadme(copy.skillPath);
    if (readme) {
      setSelectedSkill((current) =>
        current?.title === selectedSkill.title
          ? {
              ...current,
              readme: current.bestCopy.agentId === agentId ? readme : current.readme,
              bestCopy: current.bestCopy.agentId === agentId ? { ...current.bestCopy, readme } : current.bestCopy,
              copies: current.copies.map((candidate) => candidate.agentId === agentId ? { ...candidate, readme } : candidate),
            }
          : current,
      );
    }
  }

  function toggleAgent(agentId: string) {
    setSelectedAgents((prev) =>
      prev.includes(agentId) ? prev.filter((id) => id !== agentId) : [...prev, agentId],
    );
  }

  async function executeSync() {
    if (!selectedSkill) return;
    const results = await onSync(selectedSkill.title, selectedAgents, conflictPolicy, selectedSourceAgentId);
    setLastResults(results);
    setSelectedSkill(null);
    setSelectedSourceAgentId(null);
  }

  async function confirmDelete() {
    if (!deleteTarget) return;
    const orderedAgentIds = [
      ...deleteTarget.installedAgentIds.filter((id) => !id.startsWith("universal:")),
      ...deleteTarget.installedAgentIds.filter((id) => id.startsWith("universal:")),
    ];
    await onUninstall(deleteTarget.title, orderedAgentIds);
    setDeleteTarget(null);
  }

  async function updateSelectedSkillTags(title: string, tags: string[]) {
    const savedTags = await onSetSkillTags(title, tags);
    setSelectedSkill((current) => current?.title === title ? { ...current, userTags: savedTags } : current);
    return savedTags;
  }

  function toggleTagFilter(tag: string) {
    setSelectedTagFilters((current) => {
      if (tag === "__untagged__") {
        return current.includes("__untagged__") ? [] : ["__untagged__"];
      }
      const withoutUntagged = current.filter((v) => v !== "__untagged__");
      const lower = tag.toLowerCase();
      return withoutUntagged.some((v) => v.toLowerCase() === lower)
        ? withoutUntagged.filter((v) => v.toLowerCase() !== lower)
        : [...withoutUntagged, tag];
    });
  }

  const hasSyncChanges = useMemo(() => {
    if (!selectedSkill) return false;
    const initial = selectedSkill.copies.filter((copy) => copy.managedByHub && copy.agentId !== selectedSkill.universalAgentId).map((copy) => copy.agentId);
    if (selectedAgents.length !== initial.length || selectedAgents.some((id) => !initial.includes(id))) return true;
    if (selectedSourceAgentId && selectedSourceAgentId !== preferredSourceCopy(selectedSkill).agentId) return true;
    if (conflictPolicy !== "backupOverwrite") return true;
    return false;
  }, [selectedSkill, selectedAgents, selectedSourceAgentId, conflictPolicy]);

  function requestClose() {
    if (hasSyncChanges) {
      setDiscardConfirm(true);
    } else {
      setSelectedSkill(null);
      setSelectedSourceAgentId(null);
    }
  }

  const libraryAvailable = libraryListing?.initialized === true;
  const sourceToggle = libraryAvailable ? (
    <div className="transport-tabs" role="tablist" aria-label="Skills 来源" style={{ flexShrink: 0 }}>
      <button
        aria-selected={skillsSection === "library"}
        className={`transport-tab${skillsSection === "library" ? " active" : ""}`}
        onClick={() => setSkillsSection("library")}
        role="tab"
        type="button"
      >
        资源库
      </button>
      <button
        aria-selected={skillsSection === "installed"}
        className={`transport-tab${skillsSection === "installed" ? " active" : ""}`}
        onClick={() => setSkillsSection("installed")}
        role="tab"
        type="button"
      >
        本机安装
      </button>
    </div>
  ) : null;

  if (libraryAvailable && skillsSection === "library" && libraryListing) {
    return (
      <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 16 }}>
        {sourceToggle}
        <LibrarySkillsPanel listing={libraryListing} onImported={reloadLibraryListing} />
      </div>
    );
  }

  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 16 }}>
      {sourceToggle}
      {/* Metrics */}
      <div className="metrics" style={{ flexShrink: 0, marginBottom: 0 }}>
        <div
          className="metric-card"
          onClick={() => setFilter("all")}
          style={{ cursor: filter !== "all" ? "pointer" : "default" }}
        >
          <div className="metric-value">{skills.length}</div>
          <div className="metric-label">技能</div>
        </div>
        <div
          className="metric-card"
          onClick={() => setFilter((f) => f === "covered" ? "all" : "covered")}
          style={{ cursor: "pointer", ...(filter === "covered" ? { borderColor: "var(--success)", background: "var(--success-light)" } : {}) }}
        >
          <div className="metric-value success">{coveredCount}</div>
          <div className="metric-label">完全覆盖</div>
        </div>
        <div
          className="metric-card"
          onClick={() => setFilter((f) => f === "partial" ? "all" : "partial")}
          style={{ cursor: "pointer", ...(filter === "partial" ? { borderColor: "var(--accent)", background: "var(--accent-light)" } : {}) }}
        >
          <div className="metric-value">{partialCount}</div>
          <div className="metric-label">已部分覆盖</div>
        </div>
        <div
          className="metric-card"
          onClick={() => setFilter((f) => f === "needed" ? "all" : "needed")}
          style={{ cursor: "pointer", ...(filter === "needed" ? { borderColor: "var(--warning)", background: "var(--warning-light)" } : {}) }}
        >
          <div className="metric-value warning">{neededCount}</div>
          <div className="metric-label">需同步</div>
        </div>
      </div>

      {/* Import Zone */}
      <div
        className="import-zone"
        onDragOver={(e) => { e.preventDefault(); setDragging(true); }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => { setDragging(false); onDrop(e); }}
        style={{ flexShrink: 0, ...(dragging ? { borderColor: "var(--accent)", background: "var(--accent-soft)" } : {}) }}
      >
        <div className="import-zone-icon">
          <svg className="icon icon-lg" viewBox="0 0 24 24"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" /><polyline points="17 8 12 3 7 8" /><line x1="12" y1="3" x2="12" y2="15" /></svg>
        </div>
        <div className="import-zone-text">
          <div className="import-zone-title">导入 Skill</div>
          <div className="import-zone-desc">拖拽文件夹或 zip 到这里，或选择本地文件</div>
        </div>
        <button className="btn btn-secondary btn-sm" onClick={onFolder} disabled={busy} type="button">
          <svg className="icon icon-sm" viewBox="0 0 24 24"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" /></svg>
          文件夹
        </button>
        <button className="btn btn-secondary btn-sm" onClick={onArchive} disabled={busy} type="button">
          <svg className="icon icon-sm" viewBox="0 0 24 24"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" /><polyline points="7 10 12 15 17 10" /><line x1="12" y1="15" x2="12" y2="3" /></svg>
          zip
        </button>
        <button className="btn btn-secondary btn-sm" onClick={() => setShowUrlDialog(true)} disabled={busy} type="button">
          <svg className="icon icon-sm" viewBox="0 0 24 24">
            <path d="M9 19c-5 1.5-5-2.5-7-3m14 6v-3.87a3.37 3.37 0 0 0-.94-2.61c3.14-.35 6.44-1.54 6.44-7A5.44 5.44 0 0 0 20 4.77 5.07 5.07 0 0 0 19.91 1S18.73.65 16 2.48a13.38 13.38 0 0 0-7 0C6.27.65 5.09 1 5.09 1A5.07 5.07 0 0 0 5 4.77a5.44 5.44 0 0 0-1.5 3.78c0 5.42 3.3 6.61 6.44 7A3.37 3.37 0 0 0 9 18.13V22" />
          </svg>
          Git / URL
        </button>
      </div>

      {/* Skills Panel */}
      <div className="skills-panel">
        <div className="skills-header">
          <div>
            <div className="card-title">Skills 控制台</div>
            <div className="card-desc">点击任意 skill 选择目标 Agent 同步</div>
          </div>
          <div className="skills-header-actions">
            <div className="skills-console-search">
              <svg className="icon icon-sm" viewBox="0 0 24 24"><circle cx="11" cy="11" r="8" /><line x1="21" y1="21" x2="16.65" y2="16.65" /></svg>
              <input
                aria-label="搜索 Skills 控制台"
                value={searchQuery}
                onChange={(event) => setSearchQuery(event.target.value)}
                placeholder="搜索名称、描述、来源、路径或标签"
                type="text"
              />
              {searchQuery.trim() && (
                <button
                  className="skills-console-search-clear"
                  onClick={() => setSearchQuery("")}
                  title="清空搜索"
                  type="button"
                >
                  ×
                </button>
              )}
            </div>
            <span className="skills-header-badge">{displayedSkills.length} 个可见项目</span>
            {onCheckSkillUpdates && (
              <button
                className="btn btn-secondary btn-sm"
                onClick={() => void onCheckSkillUpdates()}
                disabled={busy || skillUpdatesChecking || skillUpdating}
                type="button"
                title="从 Git / URL 来源检查中枢 Skill 是否有新版本"
              >
                {skillUpdatesChecking ? "检查中..." : "检查更新"}
              </button>
            )}
            <button className="btn btn-secondary btn-sm" onClick={onRefresh} disabled={busy} type="button" title="刷新">
              <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="23 4 23 10 17 10" /><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" /></svg>
            </button>
          </div>
        </div>
        {skills.length > 0 && (
          <div className="skills-tag-filter-row">
            <span className="skills-tag-filter-label">标签</span>
            <button
              className={`badge skill-tag-filter untagged${selectedTagFilters.includes("__untagged__") ? " selected" : ""}`}
              onClick={() => toggleTagFilter("__untagged__")}
              type="button"
            >
              无标签
            </button>
            {allUserTags.map((tag) => {
              const selected = selectedTagFilters.some((value) => value.toLowerCase() === tag.toLowerCase());
              return (
                <button
                  className={`badge badge-user-tag skill-tag-filter${selected ? " selected" : ""}`}
                  key={tag}
                  onClick={() => toggleTagFilter(tag)}
                  type="button"
                >
                  {tag}
                </button>
              );
            })}
            {selectedTagFilters.length > 0 && (
              <button className="skills-tag-filter-clear" onClick={() => setSelectedTagFilters([])} type="button">
                清空标签筛选
              </button>
            )}
          </div>
        )}
        {availableUpdates.length > 0 && onUpdateSkills && (
          <div className="skills-tag-filter-row" style={{ background: "var(--accent-light)" }}>
            <span style={{ flex: 1, fontSize: 12 }}>{availableUpdates.length} 个 Skill 有上游更新。更新只覆盖中枢内容，原内容会备份，随后刷新本机已分发的目标并同步到其他设备。</span>
            <button className="btn btn-primary btn-sm" type="button" disabled={busy || skillUpdating} onClick={() => setUpdateTargets(availableUpdates)}>
              {skillUpdating ? "更新中..." : "全部更新"}
            </button>
          </div>
        )}
        <div className="skills-list">
          {displayedSkills.map((skill) => {
            const updateInfo = updateByTitle.get(skill.title.trim().toLowerCase());
            return (
            <div
              key={skill.title}
              className="skill-item"
              onClick={() => openSync(skill)}
              onKeyDown={(e) => handleCardActivation(e, () => openSync(skill))}
              role="button"
              tabIndex={0}
            >
              <div className="skill-icon">
                <svg className="icon" viewBox="0 0 24 24"><polygon points="12 2 2 7 12 12 22 7 12 2" /><polyline points="2 17 12 22 22 17" /><polyline points="2 12 12 17 22 12" /></svg>
              </div>
              <div className="skill-info">
                <div className="skill-name">{skill.title}</div>
                <div className="skill-meta">
                  来源 {skill.bestCopy.agentName} · {skill.copies.length} 个副本
                  {skill.sourceUrl && (
                    <span style={{ marginLeft: 8, color: "var(--text-tertiary)" }}>
                      · Git: {skill.sourceUrl.replace(/^https?:\/\/github\.com\//, "").replace(/\.git$/, "")}
                    </span>
                  )}
                </div>
                {skill.description && <div className="skill-desc">{skill.description}</div>}
                <div className="skill-tags">
                  {skill.isUniversal && (
                    <span className="badge" style={{ background: "rgba(124, 58, 237, 0.12)", color: "#7c3aed", borderColor: "rgba(124, 58, 237, 0.25)" }}>
                      Universal 中枢
                    </span>
                  )}
                  {skill.bestCopy.isSymlink && (
                    <span className="badge" style={{ background: "rgba(59, 130, 246, 0.12)", color: "#2563eb", borderColor: "rgba(59, 130, 246, 0.25)" }}>
                      软链副本
                    </span>
                  )}
                  {!skill.bestCopy.isSymlink && !skill.isUniversal && skill.copies.length > 0 && (
                    <span className="badge badge-muted">实体副本</span>
                  )}
                  <span className="badge badge-version">{skill.bestCopy.version ? `v${skill.bestCopy.version}` : "未声明版本"}</span>
                  {(skill.userTags ?? []).map((tag) => (
                    <span className="badge badge-user-tag" key={tag}>{tag}</span>
                  ))}
                  <span className="badge badge-success">{skill.installedAgentIds.length} 已有</span>
                  {skill.missingAgentIds.length > 0 && !noFullCoverageTitles.has(skill.title) && (
                    <span className="badge badge-warning">{skill.missingAgentIds.length} 缺失</span>
                  )}
                  {noFullCoverageTitles.has(skill.title) && (
                    <span className="badge badge-muted">无需全覆盖</span>
                  )}
                  {updateInfo?.state === "updateAvailable" && (
                    <span className="badge badge-warning" title={updateInfo.message ?? undefined}>{updateInfo.localModified ? "可更新 · 本机已改" : "可更新"}</span>
                  )}
                  {updateInfo?.state === "localModified" && (
                    <span className="badge badge-muted" title={updateInfo.message ?? undefined}>本机已修改</span>
                  )}
                  {updateInfo?.state === "upToDate" && (
                    <span className="badge badge-muted">来源最新</span>
                  )}
                  {updateInfo?.state === "error" && (
                    <span className="badge badge-muted" title={updateInfo.message ?? undefined}>更新检查失败</span>
                  )}
                </div>
              </div>
              <span className={`badge ${skill.missingAgentIds.length > 0 && !noFullCoverageTitles.has(skill.title) ? "badge-syncable" : "badge-synced"}`}>
                {skill.missingAgentIds.length > 0 && !noFullCoverageTitles.has(skill.title)
                  ? "需定向同步"
                  : skill.isUniversal
                  ? "通用覆盖"
                  : noFullCoverageTitles.has(skill.title)
                  ? "已部分覆盖"
                  : "已覆盖"}
              </span>
              {updateInfo?.state === "updateAvailable" && onUpdateSkills && (
                <button
                  className="btn btn-secondary btn-sm"
                  style={{ flexShrink: 0 }}
                  onClick={(e) => { e.stopPropagation(); setUpdateTargets([updateInfo]); }}
                  disabled={busy || skillUpdating}
                  type="button"
                >
                  更新
                </button>
              )}
              <button
                className="btn-icon"
                title={noFullCoverageTitles.has(skill.title) ? "取消无需全覆盖" : "标记无需全覆盖"}
                style={{ width: 32, height: 32, flexShrink: 0, ...(noFullCoverageTitles.has(skill.title) ? { color: "var(--accent)" } : {}) }}
                onClick={(e) => { e.stopPropagation(); onToggleNoFullCoverage(skill.title); }}
                disabled={busy}
                type="button"
              >
                <svg className="icon icon-sm" viewBox="0 0 24 24"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z" /></svg>
              </button>
              <button
                className="btn-icon danger"
                title="删除"
                style={{ width: 32, height: 32, flexShrink: 0 }}
                onClick={(e) => { e.stopPropagation(); setDeleteTarget(skill); }}
                disabled={busy}
                type="button"
              >
                <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6" /><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" /></svg>
              </button>
            </div>
            );
          })}
          {!displayedSkills.length && (
            <div style={{ textAlign: "center", padding: "48px 0", color: "var(--text-secondary)" }}>
              <p style={{ fontSize: 14, fontWeight: 500 }}>没有找到 skills</p>
              <p style={{ fontSize: 12, color: "var(--text-tertiary)", marginTop: 4 }}>
                {skills.length === 0 ? "设置主仓库或导入包含 manifest 的文件夹后会显示在这里" : "当前搜索或筛选条件下没有匹配项"}
              </p>
            </div>
          )}
        </div>
      </div>

      {/* Last results */}
      {lastResults.length > 0 && (
        <div style={{ flexShrink: 0, padding: "12px 16px", background: "var(--surface-raised)", border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", fontSize: 12, color: "var(--text-secondary)" }}>
          <div>最近分发结果</div>
          {lastResults.map((result, index) => <div key={`${result.agentId}-${index}`}>{result.message}</div>)}
        </div>
      )}

      {/* Sync Dialog */}
      {selectedSkill && (
        <SkillInstallDialog
          allowNoTargets
          agents={agents.filter((agent) => agent.type !== "universal")}
          availableUserTags={allUserTags}
          busy={busy}
          conflictPolicy={conflictPolicy}
          description={selectedSourceCopy(selectedSkill, selectedSourceAgentId).description || selectedSkill.description}
          enableAgentTagFilter
          installedAgentIds={selectedSkill.installedAgentIds}
          managedAgentIds={selectedSkill.copies.filter((copy) => copy.managedByHub).map((copy) => copy.agentId)}
          selectedAgentIds={selectedAgents}
          selectedSourceAgentId={selectedSourceAgentId}
          sourceCopies={selectedSkill.copies}
          sourceLabel={`来源 ${selectedSourceCopy(selectedSkill, selectedSourceAgentId).agentName} · ${selectedSkill.copies.length} 个副本`}
          metadata={[
            { label: "来源路径", value: selectedSourceCopy(selectedSkill, selectedSourceAgentId).skillPath },
            { label: "来源 Agent", value: selectedSourceCopy(selectedSkill, selectedSourceAgentId).agentName },
            { label: "中枢状态", value: selectedSkill.isUniversal ? "已托管在 Universal 中枢" : "未在 Universal 中枢" },
            { label: "来源形态", value: selectedSourceCopy(selectedSkill, selectedSourceAgentId).isSymlink ? "软链/Junction" : "实体目录" },
            ...(selectedSkill.sourceUrl ? [{ label: "Git 仓库", value: selectedSkill.sourceUrl }] : []),
            ...(selectedSkill.installedAt ? [{ label: "安装时间", value: selectedSkill.installedAt }] : []),
            { label: "副本数量", value: selectedSkill.copies.length },
          ]}
          primaryLabel={selectedAgents.length === 0 ? "只保存到中枢" : "同步所选 Agent"}
          readme={selectedSourceCopy(selectedSkill, selectedSourceAgentId).readme || selectedSkill.readme || selectedSkill.bestCopy.readme}
          tags={selectedSkill.userTags ?? []}
          title={selectedSkill.title}
          version={selectedSourceCopy(selectedSkill, selectedSourceAgentId).version}
          isNoFullCoverage={noFullCoverageTitles.has(selectedSkill.title)}
          onClose={requestClose}
          onPolicy={setConflictPolicy}
          onSourceAgent={selectSourceAgent}
          onToggleAgent={toggleAgent}
          onConfirm={executeSync}
          onToggleNoFullCoverage={async () => { await onToggleNoFullCoverage(selectedSkill.title); }}
          onUserTagsChange={updateSelectedSkillTags}
        />
      )}

      {/* Delete Confirm Dialog */}
      {deleteTarget && (
        <ConfirmDialog
          title="删除 Skill"
          message={`确定要从所有 ${deleteTarget.installedAgentIds.length} 个 Agent 中删除 "${deleteTarget.title}" 吗？`}
          confirmLabel="删除"
          busy={busy}
          onClose={() => setDeleteTarget(null)}
          onConfirm={confirmDelete}
        />
      )}

      {updateTargets && (
        <ConfirmDialog
          title="从来源更新 Skill"
          message={updateConfirmMessage(updateTargets)}
          confirmLabel="更新"
          busy={busy || skillUpdating}
          onClose={() => setUpdateTargets(null)}
          onConfirm={() => void confirmUpdate()}
        />
      )}

      {discardConfirm && (
        <ConfirmDialog
          title="放弃更改"
          message="当前有未保存的更改，确定要放弃吗？"
          confirmLabel="放弃"
          busy={busy}
          onClose={() => setDiscardConfirm(false)}
          onConfirm={() => { setDiscardConfirm(false); setSelectedSkill(null); setSelectedSourceAgentId(null); }}
        />
      )}

      {showUrlDialog && (
        <InstallUrlDialog
          agents={agents.filter((agent) => agent.type !== "universal")}
          busy={busy}
          onClose={() => setShowUrlDialog(false)}
          onSuccess={onRefresh}
        />
      )}
    </div>
  );
}

function updateConfirmMessage(targets: SkillUpdateInfo[]): string {
  const names = targets.length === 1 ? `「${targets[0].title}」` : `${targets.length} 个 Skill`;
  const modified = targets.filter((info) => info.localModified).length;
  const warning = modified
    ? `其中 ${modified} 个的中枢内容已在本机修改，覆盖后如需保留修改，请从备份中手动合并。`
    : "";
  return `将从来源拉取最新内容覆盖中枢中的${names}，原内容会先备份到数据目录。${warning}`;
}

function preferredSourceCopy(skill: GroupedSkill): AgentSkillCopy {
  return skill.copies.find((copy) => copy.agentId.startsWith("universal:")) || skill.copies.find((copy) => copy.agentId.startsWith("codex:")) || skill.bestCopy;
}

function selectedSourceCopy(skill: GroupedSkill, agentId: string | null): AgentSkillCopy {
  return skill.copies.find((copy) => copy.agentId === agentId) || preferredSourceCopy(skill);
}

function matchesTagFilters(skill: GroupedSkill, selectedTags: string[]): boolean {
  return matchesTags(skill.userTags, selectedTags);
}

function matchesSkillSearch(skill: GroupedSkill, query: string): boolean {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!terms.length) return true;

  const searchableText = [
    skill.title,
    skill.description ?? "",
    skill.bestCopy.version ?? "",
    skill.bestCopy.agentName,
    skill.bestCopy.skillPath,
    ...(skill.userTags ?? []),
    ...skill.copies.flatMap((copy) => [
      copy.agentName,
      copy.version ?? "",
      copy.skillPath,
      copy.description ?? "",
    ]),
  ].join(" ").toLowerCase();

  return terms.every((term) => searchableText.includes(term));
}
