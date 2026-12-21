import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import { handleCardActivation, matchesTags } from "../../lib/utils";
import type { AgentProfile, AgentType, ConflictPolicy, GroupedSkill, HarnessPreset, HarnessVerification, InstallResult } from "../../types";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { Dialog } from "../ui/Dialog";
import { MaintenanceSkillsPanel } from "./MaintenanceSkillsPanel";
import { UserTagEditor } from "./UserTagEditor";

const agentTypeOptions: Array<{ value: AgentType; label: string }> = [
  { value: "custom", label: "自定义" },
  { value: "opencode", label: "OpenCode" },
  { value: "codex", label: "Codex" },
  { value: "claudeCode", label: "Claude Code" },
  { value: "claudeCowork", label: "Claude Desktop Cowork" },
  { value: "cursor", label: "Cursor" },
  { value: "trae", label: "Trae" },
];

const mcpAgentTypes: AgentType[] = ["codex", "claudeCode", "opencode", "trae"];
function isMcpAgent(type: AgentType, adapterConfig?: Record<string, unknown> | null): boolean {
  if (mcpAgentTypes.includes(type)) return true;
  if (type === "custom" && adapterConfig?.mcpFormat) return true;
  return false;
}

type McpFormat = "generic" | "claude" | "opencode" | "codex" | "trae";
const mcpFormatOptions: Array<{ value: McpFormat; label: string }> = [
  { value: "generic", label: "通用 JSON 格式" },
  { value: "claude", label: "Claude 格式 (JSON)" },
  { value: "opencode", label: "OpenCode 格式 (JSON)" },
  { value: "codex", label: "Codex 格式 (TOML)" },
  { value: "trae", label: "Trae 格式 (JSON)" },
];

async function pickFolder(): Promise<string | null> {
  if (!("__TAURI_INTERNALS__" in window)) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const selected = await open({ directory: true, multiple: false });
  return typeof selected === "string" ? selected : null;
}

async function pickFile(filters?: Array<{ name: string; extensions: string[] }>): Promise<string | null> {
  if (!("__TAURI_INTERNALS__" in window)) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const selected = await open({ multiple: false, filters });
  return typeof selected === "string" ? selected : null;
}

interface AgentsViewProps {
  agents: AgentProfile[];
  skills: GroupedSkill[];
  presets: HarnessPreset[];
  customAgent: AgentProfile;
  busy: boolean;
  onAddPreset: (preset: HarnessPreset) => Promise<void> | void;
  onCustomChange: (agent: AgentProfile) => void;
  onSaveCustom: () => Promise<boolean | void> | boolean | void;
  onSaveAgent?: (agent: AgentProfile) => Promise<boolean | void> | boolean | void;
  onSetAgentTags: (agentId: string, tags: string[]) => Promise<string[]>;
  onDelete: (agentId: string) => void;
  onSync: (title: string, targetAgentIds: string[], conflictPolicy: ConflictPolicy) => Promise<InstallResult[]>;
  onUninstall: (skillId: string, agentIds: string[]) => Promise<void>;
  onRepairCowork?: (agentId: string) => Promise<unknown>;
  onRefresh: () => void;
}

export function AgentsView({ agents, skills, presets, customAgent, busy, onAddPreset, onCustomChange, onSaveCustom, onSaveAgent, onSetAgentTags, onDelete, onSync, onUninstall, onRepairCowork, onRefresh }: AgentsViewProps) {
  const [previewAgent, setPreviewAgent] = useState<AgentProfile | null>(null);
  const [editAgent, setEditAgent] = useState<AgentProfile | null>(null);
  const [deleteAgent, setDeleteAgent] = useState<AgentProfile | null>(null);
  const [selectedMissing, setSelectedMissing] = useState<string[]>([]);
  const [selectedInstalled, setSelectedInstalled] = useState<string[]>([]);
  const [deleteSkillsConfirm, setDeleteSkillsConfirm] = useState(false);
  const [selectedTagFilters, setSelectedTagFilters] = useState<string[]>([]);
  const [presetMenuOpen, setPresetMenuOpen] = useState(false);
  const [presetHint, setPresetHint] = useState<string | null>(null);

  const previewInstalled = previewAgent ? skills.filter((s) => s.installedAgentIds.includes(previewAgent.id)) : [];
  const previewMissing = previewAgent ? skills.filter((s) => s.missingAgentIds.includes(previewAgent.id)) : [];
  const displayedAgents = useMemo(() => {
    return agents.filter((agent) => matchesAgentTagFilters(agent, selectedTagFilters));
  }, [agents, selectedTagFilters]);
  const addablePresets = useMemo(() => presets.filter((preset) => !preset.inMainList), [presets]);
  const unreadablePresets = useMemo(() => presets.filter((preset) => preset.status === "unreadable"), [presets]);
  const presetByAgentId = useMemo(() => {
    const map = new Map<string, HarnessPreset>();
    for (const preset of presets) {
      for (const agentId of preset.agentIds) {
        if (!map.has(agentId)) map.set(agentId, preset);
      }
    }
    return map;
  }, [presets]);

  const allUserTags = useMemo(() => {
    const tags = new Map<string, string>();
    for (const agent of agents) {
      for (const tag of agent.userTags ?? []) {
        const key = tag.toLowerCase();
        if (!tags.has(key)) tags.set(key, tag);
      }
    }
    return [...tags.values()].sort((a, b) => a.localeCompare(b));
  }, [agents]);

  function handleAgentClick(agentId: string) {
    const agent = agents.find((a) => a.id === agentId);
    if (agent) {
      setPreviewAgent(agent);
      setSelectedMissing([]);
      setSelectedInstalled([]);
      setDeleteSkillsConfirm(false);
    }
  }

  function handleEditFromPreview() {
    if (!previewAgent) return;
    setEditAgent({ ...previewAgent, userTags: [...(previewAgent.userTags ?? [])] });
    setPreviewAgent(null);
  }

  async function handleSaveEdit() {
    if (!editAgent) return;
    try {
      if (onSaveAgent) {
        const ok = await onSaveAgent(editAgent);
        if (ok === false) return;
      } else {
        onCustomChange(editAgent);
        const ok = await onSaveCustom();
        if (ok === false) return;
      }
      if (editAgent.id) {
        await onSetAgentTags(editAgent.id, editAgent.userTags ?? []);
      }
      setEditAgent(null);
    } catch {
      // 保存失败时保持弹窗打开
    }
  }

  function handlePresetSelect(preset: HarnessPreset) {
    setPresetMenuOpen(false);
    if (preset.type === "claudeCowork" && !preset.skillsPath) {
      onCustomChange({
        ...customAgent,
        id: "",
        type: "claudeCowork",
        name: preset.name,
        skillsPath: "",
        adapterConfig: {},
      });
      setPresetHint("请在右侧表单中选择 Cowork 插件的 skills 目录。");
      return;
    }
    setPresetHint(null);
    void onAddPreset(preset);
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

  async function handleAddMissing() {
    if (!previewAgent || !selectedMissing.length) return;
    for (const title of selectedMissing) {
      try {
        await onSync(title, [previewAgent.id], "backupOverwrite");
      } catch {
        // 单条失败已提示，继续处理后续项
      }
    }
    setSelectedMissing([]);
  }

  async function handleDeleteInstalled() {
    if (!previewAgent || !selectedInstalled.length) return;
    for (const title of selectedInstalled) { await onUninstall(title, [previewAgent.id]); }
    setSelectedInstalled([]);
    setDeleteSkillsConfirm(false);
  }

  function closePreview() {
    setPreviewAgent(null);
    setSelectedMissing([]);
    setSelectedInstalled([]);
    setDeleteSkillsConfirm(false);
  }

  const deleteInstalled = deleteAgent
    ? skills.filter((skill) => skill.installedAgentIds.includes(deleteAgent.id))
    : [];
  const deleteMessage = deleteAgent?.type === "custom"
    ? `是否确定删除「${deleteAgent.name}」？${deleteInstalled.length ? `已有 ${deleteInstalled.length} 个安装：${deleteInstalled.map((skill) => skill.title).join("、")}。` : "该 Harness 当前没有已安装技能。"}删除 Harness 设置不会删除 ${deleteAgent.skillsPath} 中的文件。`
    : `是否确定删除「${deleteAgent?.name ?? ""}」？此操作不可撤销。`;

  return (
    <div className="grid-main-side" style={{ flex: 1, minHeight: 0 }}>
      {/* Agent List */}
      <div className="card flex-col" style={{ minHeight: 0 }}>
        <div className="card-header" style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", gap: 8 }}>
          <div>
            <div className="card-title">Agent</div>
            <div className="card-desc">主列表只显示检测到或手动添加的 Harness，其余预设可从「添加」菜单加入。{displayedAgents.length} / {agents.length} 个本地 Agent 配置</div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <div style={{ position: "relative" }}>
              <button className="btn btn-primary btn-sm" onClick={() => setPresetMenuOpen((open) => !open)} disabled={busy} type="button">
                添加
              </button>
              {presetMenuOpen && (
                <div style={{ position: "absolute", right: 0, top: "calc(100% + 4px)", zIndex: 20, minWidth: 260, padding: 4, border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", background: "var(--surface-raised)", boxShadow: "var(--shadow-md)" }}>
                  {addablePresets.length ? addablePresets.map((preset) => (
                    <button
                      key={preset.type}
                      type="button"
                      onClick={() => handlePresetSelect(preset)}
                      style={{ display: "block", width: "100%", padding: "8px 10px", border: 0, borderRadius: 4, background: "transparent", color: "var(--text)", textAlign: "left", cursor: "pointer" }}
                    >
                      <div style={{ fontSize: 13, fontWeight: 500 }}>{preset.name}</div>
                      <div style={{ marginTop: 2, fontSize: 11, color: "var(--text-tertiary)", wordBreak: "break-all" }}>{preset.skillsPath ?? "选择插件的 skills 目录"}</div>
                    </button>
                  )) : (
                    <div style={{ padding: "8px 10px", fontSize: 12, color: "var(--text-secondary)" }}>全部预设都已在列表中</div>
                  )}
                </div>
              )}
            </div>
            <button className="btn btn-secondary btn-sm" onClick={onRefresh} disabled={busy} type="button" title="刷新">
              <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="23 4 23 10 17 10" /><path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" /></svg>
            </button>
          </div>
        </div>
        <div className="card-body flex-1 overflow-auto" style={{ padding: 8 }}>
          {presetHint && (
            <div style={{ marginBottom: 8, padding: "8px 10px", borderRadius: "var(--radius-sm)", background: "var(--accent-light)", color: "var(--accent)", fontSize: 12 }}>
              {presetHint}
            </div>
          )}
          {agents.length > 0 && (
            <div className="skills-tag-filter-row" style={{ padding: "0 0 8px" }}>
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
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {displayedAgents.map((agent) => {
              const installedCount = skills.filter((s) => s.installedAgentIds.includes(agent.id)).length;
              const missingCount = skills.filter((s) => s.missingAgentIds.includes(agent.id)).length;
              const preset = presetByAgentId.get(agent.id);
              return (
                <div key={agent.id} className="agent-item" onClick={() => handleAgentClick(agent.id)} onKeyDown={(e) => handleCardActivation(e, () => handleAgentClick(agent.id))} role="button" tabIndex={0}>
                  <div className="agent-icon">
                    <svg className="icon" viewBox="0 0 24 24"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2" /><circle cx="12" cy="7" r="4" /></svg>
                  </div>
                  <div className="agent-info">
                    <div className="agent-name">
                      {agent.name}
                      <span className="badge" style={{ marginLeft: 6, fontSize: 10 }}>{agentTypeLabel(agent.type)}</span>
                      {agent.type === "universal" && (
                        <span className="badge" style={{ marginLeft: 6, fontSize: 10, background: "rgba(124, 58, 237, 0.15)", color: "#7c3aed", borderColor: "rgba(124, 58, 237, 0.3)" }}>
                          ★ 基准中枢
                        </span>
                      )}
                    </div>
                    <div className="agent-path">{agent.skillsPath}</div>
                    {preset?.mcpConfigPath && <div className="agent-path">MCP 配置：{preset.mcpConfigPath}</div>}
                    <div className="agent-tags">
                      {(agent.userTags ?? []).map((tag) => (
                        <span className="badge badge-user-tag" key={tag}>{tag}</span>
                      ))}
                      <span className="badge badge-success">{installedCount} 已有</span>
                      {missingCount > 0 && <span className="badge badge-warning">{missingCount} 缺失</span>}
                    </div>
                  </div>
                  {agent.type !== "universal" && (
                    <button className="btn-icon" onClick={(e) => { e.stopPropagation(); setDeleteAgent(agent); }} disabled={busy} title="删除" type="button">
                      <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6" /><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" /></svg>
                    </button>
                  )}
                </div>
              );
            })}
            {unreadablePresets.map((preset) => (
              <div key={`unreadable-${preset.type}`} className="agent-item" style={{ cursor: "default", opacity: 0.88 }}>
                <div className="agent-icon">
                  <svg className="icon" viewBox="0 0 24 24"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2" /><circle cx="12" cy="7" r="4" /></svg>
                </div>
                <div className="agent-info">
                  <div className="agent-name">
                    {preset.name}
                    <span className="badge" style={{ marginLeft: 6, fontSize: 10 }}>{agentTypeLabel(preset.type)}</span>
                    <span className="badge" style={{ marginLeft: 6, fontSize: 10, background: "var(--danger-light)", color: "var(--danger)", borderColor: "var(--danger)" }}>异常</span>
                  </div>
                  {preset.skillsPath && <div className="agent-path">{preset.skillsPath}</div>}
                  <div className="agent-path">{preset.message ?? "目录不可读"}</div>
                </div>
              </div>
            ))}
            {!displayedAgents.length && (
              <div style={{ textAlign: "center", padding: "40px 0", color: "var(--text-secondary)" }}>
                <p style={{ fontSize: 14, fontWeight: 500 }}>{agents.length === 0 ? "没有发现 Agent" : "没有匹配的 Agent"}</p>
                <p style={{ fontSize: 12, color: "var(--text-tertiary)", marginTop: 4 }}>
                  {agents.length === 0 ? "可以添加自定义 Agent，把普通目录纳入管理" : "当前标签筛选条件下没有匹配项"}
                </p>
              </div>
            )}
          </div>
          <MaintenanceSkillsPanel />
        </div>
      </div>

      {/* Right Side: Add Agent Panel (always visible) */}
      <AddAgentPanel customAgent={customAgent} hubPath={agents.find((agent) => agent.type === "universal")?.skillsPath ?? ""} busy={busy} onCustomChange={onCustomChange} onSaveCustom={onSaveCustom} pickFolder={pickFolder} pickFile={pickFile} />

      {/* Preview Dialog */}
      {previewAgent && (
        <AgentPreviewDialog
          agent={previewAgent}
          installedSkills={previewInstalled}
          missingSkills={previewMissing}
          selectedMissing={selectedMissing}
          selectedInstalled={selectedInstalled}
          busy={busy}
          onClose={closePreview}
          onEdit={handleEditFromPreview}
          onDelete={() => { setDeleteAgent(previewAgent); setPreviewAgent(null); }}
          onToggleInstalled={(t) => setSelectedInstalled((p) => p.includes(t) ? p.filter((x) => x !== t) : [...p, t])}
          onToggleMissing={(t) => setSelectedMissing((p) => p.includes(t) ? p.filter((x) => x !== t) : [...p, t])}
          onAddMissing={handleAddMissing}
          onRequestDeleteInstalled={() => setDeleteSkillsConfirm(true)}
          onRepairCowork={onRepairCowork}
        />
      )}

      {/* Edit Dialog */}
      {editAgent && (
        <AgentEditDialog
          agent={editAgent}
          availableUserTags={allUserTags}
          busy={busy}
          onChange={setEditAgent}
          onClose={() => setEditAgent(null)}
          onSave={handleSaveEdit}
          pickFolder={pickFolder}
          pickFile={pickFile}
        />
      )}

      {/* Delete Confirm */}
      {deleteAgent && (
        <ConfirmDialog
          title="确认删除"
          message={deleteMessage}
          confirmLabel="确认删除"
          busy={busy}
          onClose={() => setDeleteAgent(null)}
          onConfirm={() => { onDelete(deleteAgent.id); setDeleteAgent(null); }}
        />
      )}

      {previewAgent && deleteSkillsConfirm && (
        <ConfirmDialog
          title="删除已安装 Skills"
          message={`确定要从「${previewAgent.name}」删除已选的 ${selectedInstalled.length} 个 Skills 吗？其他 Agent 中的同名 Skill 不会被删除。`}
          confirmLabel="确认删除"
          busy={busy}
          onClose={() => setDeleteSkillsConfirm(false)}
          onConfirm={handleDeleteInstalled}
        />
      )}
    </div>
  );
}

// ── 预览弹窗 ──────────────────────────────────────────────────────

function AgentPreviewDialog({ agent, installedSkills, missingSkills, selectedMissing, selectedInstalled, busy, onClose, onEdit, onDelete, onToggleInstalled, onToggleMissing, onAddMissing, onRequestDeleteInstalled, onRepairCowork }: {
  agent: AgentProfile; installedSkills: GroupedSkill[]; missingSkills: GroupedSkill[];
  selectedMissing: string[]; selectedInstalled: string[]; busy: boolean;
  onClose: () => void; onEdit: () => void; onDelete: () => void;
  onToggleInstalled: (title: string) => void;
  onToggleMissing: (title: string) => void; onAddMissing: () => void;
  onRequestDeleteInstalled: () => void;
  onRepairCowork?: (agentId: string) => Promise<unknown>;
}) {
  const adapterConfig = (agent.adapterConfig as Record<string, unknown>) ?? {};
  const mcpPath = adapterConfig.mcpConfigPath as string | undefined;
  const coworkPluginRoot = adapterConfig.pluginRoot as string | undefined;
  const coworkManifestPath = adapterConfig.manifestPath as string | undefined;
  const unregisteredSkills = installedSkills.filter((skill) => {
    const copy = skill.copies.find((item) => item.agentId === agent.id);
    return copy && copy.isRegistered === false;
  });

  return (
    <Dialog maxWidth={980} large fillHeight onClose={onClose}>
        {/* Header */}
        <div style={{ display: "flex", alignItems: "flex-start", gap: 12, borderBottom: "1px solid var(--border)", padding: "20px 24px" }}>
          <div style={{ width: 40, height: 40, background: "var(--accent-light)", borderRadius: "var(--radius-sm)", display: "flex", alignItems: "center", justifyContent: "center", color: "var(--accent)", flexShrink: 0 }}>
            <svg className="icon" viewBox="0 0 24 24"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2" /><circle cx="12" cy="7" r="4" /></svg>
          </div>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <h2 style={{ fontSize: 16, fontWeight: 600, color: "var(--text)" }}>{agent.name}</h2>
              <span className="badge" style={{ fontSize: 10 }}>{agentTypeLabel(agent.type)}</span>
              {(agent.userTags ?? []).length > 0 ? (
                (agent.userTags ?? []).map((tag) => (
                  <span className="badge badge-user-tag" key={tag}>{tag}</span>
                ))
              ) : (
                <span className="badge badge-muted">未标注</span>
              )}
            </div>
          </div>
          <button className="btn-icon" onClick={onClose} type="button" title="关闭" style={{ width: 36, height: 36 }}>
            <svg className="icon" viewBox="0 0 24 24"><line x1="18" y1="6" x2="6" y2="18" /><line x1="6" y1="6" x2="18" y2="18" /></svg>
          </button>
        </div>

        {/* Body */}
        <div style={{ flex: 1, minHeight: 0, overflow: "hidden", padding: "20px 24px", display: "flex", flexDirection: "column" }}>
          {/* 路径信息 */}
          <div style={{ display: "flex", flexDirection: "column", gap: 10, marginBottom: 20, flexShrink: 0 }}>
            <div className="detail-item">
              <span style={{ fontSize: 12, color: "var(--text-secondary)", minWidth: 80 }}>自定义标签</span>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {(agent.userTags ?? []).length > 0 ? (
                  (agent.userTags ?? []).map((tag) => (
                    <span className="badge badge-user-tag" key={tag}>{tag}</span>
                  ))
                ) : (
                  <span className="badge badge-muted">未标注</span>
                )}
              </div>
            </div>
            <div className="detail-item">
              <span style={{ fontSize: 12, color: "var(--text-secondary)", minWidth: 80 }}>Skills 目录</span>
              <code style={{ fontFamily: "var(--font-mono)", fontSize: 12, wordBreak: "break-all" }}>{agent.skillsPath}</code>
            </div>
            {mcpPath && (
              <div className="detail-item">
                <span style={{ fontSize: 12, color: "var(--text-secondary)", minWidth: 80 }}>MCP 配置</span>
                <code style={{ fontFamily: "var(--font-mono)", fontSize: 12, wordBreak: "break-all" }}>{mcpPath}</code>
              </div>
            )}
            {coworkPluginRoot && (
              <div className="detail-item">
                <span style={{ fontSize: 12, color: "var(--text-secondary)", minWidth: 80 }}>插件包</span>
                <code style={{ fontFamily: "var(--font-mono)", fontSize: 12, wordBreak: "break-all" }}>{coworkPluginRoot}</code>
              </div>
            )}
            {coworkManifestPath && (
              <div className="detail-item">
                <span style={{ fontSize: 12, color: "var(--text-secondary)", minWidth: 80 }}>Cowork 清单</span>
                <code style={{ fontFamily: "var(--font-mono)", fontSize: 12, wordBreak: "break-all" }}>{coworkManifestPath}</code>
              </div>
            )}
          </div>

          {/* 概览指标 */}
          <div style={{ display: "flex", gap: 8, marginBottom: 20, flexShrink: 0 }}>
            <div style={{ flex: 1, padding: "10px 12px", border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", background: "var(--surface)", textAlign: "center" }}>
              <div style={{ fontSize: 18, fontWeight: 600, color: "var(--success)" }}>{installedSkills.length}</div>
              <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>已安装</div>
            </div>
            <div style={{ flex: 1, padding: "10px 12px", border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", background: "var(--surface)", textAlign: "center" }}>
              <div style={{ fontSize: 18, fontWeight: 600, color: "var(--warning)" }}>{missingSkills.length}</div>
              <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>缺失</div>
            </div>
          </div>

          {agent.type === "custom" && (
            <HarnessVerificationSection agent={agent} installedSkills={installedSkills} busy={busy} />
          )}

          {/* Skills 对照 */}
          <div className="agent-skill-columns agent-skill-columns-fill">
            <section className="agent-skill-column">
              <div className="agent-skill-column-title">已安装 Skills ({installedSkills.length})</div>
              <div className="agent-skill-list">
                {installedSkills.map((skill) => (
                  <AgentSkillCard
                    key={skill.title}
                    agentId={agent.id}
                    skill={skill}
                    kind="installed"
                    selected={selectedInstalled.includes(skill.title)}
                    onToggle={() => onToggleInstalled(skill.title)}
                  />
                ))}
                {!installedSkills.length && <div className="agent-skill-empty">暂无已安装 skills</div>}
              </div>
            </section>

            <section className="agent-skill-column">
              <div className="agent-skill-column-title">缺失 Skills ({missingSkills.length})</div>
              <div className="agent-skill-list">
                {missingSkills.map((skill) => (
                  <AgentSkillCard
                    key={skill.title}
                    agentId={agent.id}
                    skill={skill}
                    kind="missing"
                    selected={selectedMissing.includes(skill.title)}
                    onToggle={() => onToggleMissing(skill.title)}
                  />
                ))}
                {!missingSkills.length && <div className="agent-skill-empty">暂无缺失 skills</div>}
              </div>
            </section>
          </div>
        </div>

        {/* Footer */}
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, borderTop: "1px solid var(--border)", padding: "16px 24px" }}>
          {agent.type !== "universal" ? (
            <button className="btn btn-secondary" onClick={onDelete} disabled={busy} type="button" style={{ color: "var(--danger)" }}>
              <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6" /><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" /></svg>
              删除
            </button>
          ) : <div />}
          <div style={{ display: "flex", gap: 8 }}>
            {agent.type === "claudeCowork" && unregisteredSkills.length > 0 && onRepairCowork && (
              <button className="btn btn-secondary" onClick={() => onRepairCowork(agent.id)} disabled={busy} type="button">
                <svg className="icon icon-sm" viewBox="0 0 24 24"><path d="M21 12a9 9 0 0 1-9 9" /><path d="M3 12a9 9 0 0 1 9-9" /><polyline points="16 16 12 12 8 16" /><line x1="12" y1="12" x2="12" y2="21" /></svg>
                修复 Cowork 清单
              </button>
            )}
            {selectedMissing.length > 0 && (
              <button className="btn btn-primary" onClick={onAddMissing} disabled={busy} type="button">
                <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="20 6 9 17 4 12" /></svg>
                添加 {selectedMissing.length} 个 Skills
              </button>
            )}
            {selectedInstalled.length > 0 && (
              <button className="btn btn-danger" onClick={onRequestDeleteInstalled} disabled={busy} type="button">
                <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="3 6 5 6 21 6" /><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" /></svg>
                删除 {selectedInstalled.length} 个 Skills
              </button>
            )}
            <button className="btn btn-primary" onClick={onEdit} disabled={busy} type="button">
              <svg className="icon icon-sm" viewBox="0 0 24 24"><path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" /><path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z" /></svg>
              编辑
            </button>
          </div>
        </div>
    </Dialog>
  );
}

function HarnessVerificationSection({ agent, installedSkills, busy }: {
  agent: AgentProfile;
  installedSkills: GroupedSkill[];
  busy: boolean;
}) {
  const [selectedSkill, setSelectedSkill] = useState("");
  const [note, setNote] = useState("");
  const [verification, setVerification] = useState<HarnessVerification | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [recording, setRecording] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    api.getHarnessVerification(agent.id, selectedSkill || null)
      .then((value) => {
        if (!cancelled) setVerification(value);
      })
      .catch((reason) => {
        if (!cancelled) {
          setVerification(null);
          setError(String(reason));
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [agent.id, selectedSkill]);

  async function record(result: "passed" | "failed") {
    setRecording(true);
    setError(null);
    try {
      const value = await api.recordHarnessVerification(
        agent.id,
        selectedSkill || null,
        result,
        note.trim() || null,
      );
      setVerification(value);
      setNote("");
    } catch (reason) {
      setError(String(reason));
    } finally {
      setRecording(false);
    }
  }

  const disabled = busy || loading || recording;

  return (
    <section style={{ marginBottom: 20, padding: "12px 14px", border: "1px solid var(--border)", borderRadius: "var(--radius-sm)", background: "var(--surface)", flexShrink: 0, maxHeight: 260, overflow: "auto" }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, marginBottom: 10 }}>
        <div>
          <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text)" }}>人工验收</div>
          <div style={{ marginTop: 2, fontSize: 11, color: "var(--text-tertiary)" }}>按步骤在本机 Harness 中人工确认后记录结果</div>
        </div>
        {loading && <span className="badge badge-muted">加载中</span>}
      </div>

      <ol style={{ margin: "0 0 12px 18px", padding: 0, fontSize: 12, lineHeight: 1.7, color: "var(--text-secondary)" }}>
        {(verification?.steps ?? []).map((step) => <li key={step}>{step}</li>)}
      </ol>

      <div style={{ display: "grid", gridTemplateColumns: "minmax(150px, 1fr) minmax(180px, 2fr)", gap: 8, marginBottom: 10 }}>
        <select className="input" value={selectedSkill} onChange={(event) => setSelectedSkill(event.target.value)} disabled={disabled}>
          <option value="">全部 / 未指定技能</option>
          {installedSkills.map((skill) => <option key={skill.title} value={skill.title}>{skill.title}</option>)}
        </select>
        <input className="input" value={note} onChange={(event) => setNote(event.target.value)} placeholder="验收备注（可选）" disabled={disabled} />
      </div>
      <div style={{ display: "flex", gap: 8, marginBottom: 10 }}>
        <button className="btn btn-secondary" onClick={() => void record("passed")} disabled={disabled} type="button">记录通过</button>
        <button className="btn btn-secondary" onClick={() => void record("failed")} disabled={disabled} type="button" style={{ color: "var(--danger)" }}>记录未通过</button>
      </div>
      {error && <div style={{ marginBottom: 10, fontSize: 12, color: "var(--danger)" }}>{error}</div>}

      <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
        <div style={{ marginBottom: 6, fontWeight: 600, color: "var(--text)" }}>历史记录</div>
        {verification?.records.length ? verification.records.map((record) => (
          <div key={`${record.recordedAt}-${record.result}-${record.skill ?? "all"}`} style={{ display: "flex", gap: 8, alignItems: "baseline", padding: "4px 0", borderTop: "1px solid var(--border)" }}>
            <span className={record.result === "passed" ? "badge badge-success" : "badge badge-warning"}>{record.result === "passed" ? "通过" : "未通过"}</span>
            <span style={{ color: "var(--text-tertiary)", whiteSpace: "nowrap" }}>{record.recordedAt}</span>
            <span>{record.skill ?? "全部技能"}</span>
            {record.note && <span style={{ color: "var(--text-tertiary)" }}>{record.note}</span>}
          </div>
        )) : <div style={{ color: "var(--text-tertiary)" }}>暂无验收记录</div>}
      </div>
    </section>
  );
}

function AgentSkillCard({ agentId, skill, kind, selected = false, onToggle }: {
  agentId: string;
  skill: GroupedSkill;
  kind: "installed" | "missing";
  selected?: boolean;
  onToggle?: () => void;
}) {
  const agentCopy = skill.copies.find((copy) => copy.agentId === agentId);
  const description = skillDescription(skill, agentId);
  const isMissing = kind === "missing";
  const className = [
    "agent-skill-card",
    isMissing ? "missing" : "installed",
    selected ? "selected" : "",
  ].filter(Boolean).join(" ");

  return (
    <div
      className={className}
      onClick={onToggle}
      role={onToggle ? "button" : undefined}
      tabIndex={onToggle ? 0 : undefined}
      onKeyDown={onToggle ? (event) => handleCardActivation(event, onToggle) : undefined}
      title={description}
    >
      <div className="agent-skill-card-main">
        <div className="agent-skill-card-name">{skill.title}</div>
        <div className="agent-skill-card-desc">{description}</div>
      </div>
      <div className="agent-skill-card-badges">
        {!isMissing && agentCopy?.isRegistered === false && <span className="badge badge-warning">未注册</span>}
        {isMissing ? (
          <span className={selected ? "badge badge-syncable" : "badge badge-warning"}>{selected ? "已选" : "缺失"}</span>
        ) : selected ? (
          <span className="badge badge-warning">待删除</span>
        ) : (
          <span className="badge badge-version">{skill.bestCopy.version ? `v${skill.bestCopy.version}` : "-"}</span>
        )}
      </div>
    </div>
  );
}

function skillDescription(skill: GroupedSkill, agentId: string): string {
  const agentCopyDescription = skill.copies
    .find((copy) => copy.agentId === agentId)
    ?.description
    ?.trim();
  const description = agentCopyDescription || skill.description?.trim() || skill.bestCopy.description?.trim();
  return description || "暂无描述";
}

function matchesAgentTagFilters(agent: AgentProfile, selectedTags: string[]): boolean {
  return matchesTags(agent.userTags, selectedTags);
}

// ── 编辑弹窗 ──────────────────────────────────────────────────────

function AgentEditDialog({ agent, availableUserTags, busy, onChange, onClose, onSave, pickFolder, pickFile }: {
  agent: AgentProfile; busy: boolean;
  availableUserTags: string[];
  onChange: (agent: AgentProfile) => void; onClose: () => void; onSave: () => void;
  pickFolder: () => Promise<string | null>;
  pickFile: (filters?: Array<{ name: string; extensions: string[] }>) => Promise<string | null>;
}) {
  const mcpFormat = (agent.adapterConfig as Record<string, unknown>)?.mcpFormat as string | undefined;
  const showMcpPath = isMcpAgent(agent.type, agent.adapterConfig as Record<string, unknown> | null | undefined);
  const showMcpFormat = agent.type === "custom";

  return (
    <Dialog maxWidth={540} large onClose={onClose}>
        {/* Header */}
        <div style={{ display: "flex", alignItems: "center", gap: 12, borderBottom: "1px solid var(--border)", padding: "20px 24px" }}>
          <div style={{ width: 40, height: 40, background: "var(--accent-light)", borderRadius: "var(--radius-sm)", display: "flex", alignItems: "center", justifyContent: "center", color: "var(--accent)", flexShrink: 0 }}>
            <svg className="icon" viewBox="0 0 24 24"><path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" /><path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z" /></svg>
          </div>
          <h2 style={{ fontSize: 16, fontWeight: 600, color: "var(--text)" }}>编辑 Agent</h2>
          <div style={{ flex: 1 }} />
          <button className="btn-icon" onClick={onClose} type="button" title="关闭" style={{ width: 36, height: 36 }}>
            <svg className="icon" viewBox="0 0 24 24"><line x1="18" y1="6" x2="6" y2="18" /><line x1="6" y1="6" x2="18" y2="18" /></svg>
          </button>
        </div>

        {/* Body */}
        <div style={{ flex: 1, overflow: "auto", padding: "20px 24px" }}>
          <div className="input-group">
            <label className="input-label">类型</label>
            <select className="input" value={agent.type} disabled={agent.type === "universal"} onChange={(e) => {
              const newType = e.target.value as AgentType;
              const newAdapterConfig: Record<string, unknown> = isMcpAgent(newType, {}) ? { mcpConfigPath: "" } : {};
              onChange({ ...agent, type: newType, adapterConfig: newAdapterConfig });
            }}>
              {agent.type === "universal" && <option value="universal">Universal 通用中枢</option>}
              {agentTypeOptions.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
            </select>
          </div>
          <div className="input-group">
            <label className="input-label">名称</label>
            <input className="input" value={agent.name} onChange={(e) => onChange({ ...agent, name: e.target.value })} placeholder="Agent 名称" />
          </div>
          <div className="input-group">
            <label className="input-label">Skills 安装目录</label>
            <div style={{ display: "flex", gap: 8 }}>
              <input className="input" value={agent.skillsPath} onChange={(e) => onChange({ ...agent, skillsPath: e.target.value })} placeholder="C:\Users\you\.agent\skills" readOnly={agent.type === "universal"} style={{ flex: 1 }} />
              {agent.type !== "universal" && <button className="btn btn-secondary" onClick={async () => { const p = await pickFolder(); if (p) onChange({ ...agent, skillsPath: p }); }} disabled={busy} type="button">浏览</button>}
            </div>
          </div>
          {showMcpFormat && (
            <div className="input-group">
              <label className="input-label">MCP 配置格式</label>
              <select className="input" value={mcpFormat ?? ""} onChange={(e) => {
                const newFormat = e.target.value || undefined;
                onChange({ ...agent, adapterConfig: { ...agent.adapterConfig, mcpFormat: newFormat, mcpConfigPath: "" } });
              }}>
                <option value="">不使用 MCP</option>
                {mcpFormatOptions.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
              </select>
              <p style={{ fontSize: 11, color: "var(--text-tertiary)", marginTop: 4 }}>选择你的自定义 Agent 使用的 MCP 配置文件格式</p>
            </div>
          )}
          {showMcpPath && (
            <div className="input-group">
              <label className="input-label">{agent.type === "custom" ? "MCP 配置文件路径（选择格式后必填）" : "MCP 配置文件路径（可选）"}</label>
              <div style={{ display: "flex", gap: 8 }}>
                <input className="input" value={(agent.adapterConfig as Record<string, unknown>)?.mcpConfigPath as string ?? ""} onChange={(e) => onChange({ ...agent, adapterConfig: { ...agent.adapterConfig, mcpConfigPath: e.target.value } })} placeholder={mcpPlaceholder(agent.type, mcpFormat)} style={{ flex: 1 }} />
                <button className="btn btn-secondary" onClick={async () => { const p = await pickFile(mcpFileFilter(agent.type, mcpFormat)); if (p) onChange({ ...agent, adapterConfig: { ...agent.adapterConfig, mcpConfigPath: p } }); }} disabled={busy} type="button">浏览</button>
              </div>
              <p style={{ fontSize: 11, color: "var(--text-tertiary)", marginTop: 4 }}>{mcpHint(agent.type, mcpFormat)}</p>
            </div>
          )}
          <div className="input-group">
            <label className="input-label">自定义标签</label>
            <UserTagEditor
              availableTags={availableUserTags}
              busy={busy}
              onChange={(userTags) => onChange({ ...agent, userTags })}
              tags={agent.userTags ?? []}
            />
          </div>
        </div>

        {/* Footer */}
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, borderTop: "1px solid var(--border)", padding: "16px 24px" }}>
          <button className="btn btn-secondary" onClick={onClose} disabled={busy} type="button">取消</button>
          <button className="btn btn-primary" onClick={onSave} disabled={busy || !agent.name.trim() || !agent.skillsPath.trim()} type="button">保存</button>
        </div>
    </Dialog>
  );
}

// ── 添加 Agent 面板 (右侧常驻) ──────────────────────────────────────

function AddAgentPanel({ customAgent, hubPath, busy, onCustomChange, onSaveCustom, pickFolder, pickFile }: {
  customAgent: AgentProfile; busy: boolean;
  hubPath: string;
  onCustomChange: (agent: AgentProfile) => void; onSaveCustom: () => void;
  pickFolder: () => Promise<string | null>;
  pickFile: (filters?: Array<{ name: string; extensions: string[] }>) => Promise<string | null>;
}) {
  const mcpFormat = (customAgent.adapterConfig as Record<string, unknown>)?.mcpFormat as string | undefined;
  const showMcpPath = isMcpAgent(customAgent.type, customAgent.adapterConfig as Record<string, unknown> | null | undefined);
  const showMcpFormat = customAgent.type === "custom";

  return (
    <div className="card">
      <div className="card-header">
        <div className="card-title">添加 Agent</div>
        <div className="card-desc">添加一个本地目录作为 Agent 配置</div>
      </div>
      <div className="card-body">
        <div className="input-group">
          <label className="input-label">类型</label>
          <select className="input" value={customAgent.type} onChange={(e) => {
            const t = e.target.value as AgentType;
            onCustomChange({
              ...customAgent,
              type: t,
              name: defaultAgentName(t),
              skillsPath: defaultAgentSkillsPath(t, hubPath),
              adapterConfig: isMcpAgent(t, {}) ? { mcpConfigPath: "" } : {},
            });
          }}>
            {agentTypeOptions.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
          </select>
        </div>
        <div className="input-group">
          <label className="input-label">名称</label>
          <input className="input" value={customAgent.name} onChange={(e) => onCustomChange({ ...customAgent, name: e.target.value })} placeholder={agentPlaceholder(customAgent.type)} />
        </div>
        <div className="input-group">
          <label className="input-label">Skills 安装目录</label>
          <div style={{ display: "flex", gap: 8 }}>
            <input className="input" value={customAgent.skillsPath} onChange={(e) => onCustomChange({ ...customAgent, skillsPath: e.target.value })} placeholder={skillsPlaceholder(customAgent.type)} readOnly={customAgent.type === "universal"} style={{ flex: 1 }} />
            {customAgent.type !== "universal" && <button className="btn btn-secondary" onClick={async () => { const p = await pickFolder(); if (p) onCustomChange({ ...customAgent, skillsPath: p }); }} disabled={busy} type="button">浏览</button>}
          </div>
        </div>
        {showMcpFormat && (
          <div className="input-group">
            <label className="input-label">MCP 配置格式</label>
            <select className="input" value={mcpFormat ?? ""} onChange={(e) => {
              const newFormat = e.target.value || undefined;
              onCustomChange({ ...customAgent, adapterConfig: { ...customAgent.adapterConfig, mcpFormat: newFormat, mcpConfigPath: "" } });
            }}>
              <option value="">不使用 MCP</option>
              {mcpFormatOptions.map((opt) => <option key={opt.value} value={opt.value}>{opt.label}</option>)}
            </select>
            <p style={{ fontSize: 11, color: "var(--text-tertiary)", marginTop: 4 }}>选择你的自定义 Agent 使用的 MCP 配置文件格式</p>
          </div>
        )}
        {showMcpPath && (
          <div className="input-group">
            <label className="input-label">{customAgent.type === "custom" ? "MCP 配置文件路径（选择格式后必填）" : "MCP 配置文件路径（可选）"}</label>
            <div style={{ display: "flex", gap: 8 }}>
              <input className="input" value={(customAgent.adapterConfig as Record<string, unknown>)?.mcpConfigPath as string ?? ""} onChange={(e) => onCustomChange({ ...customAgent, adapterConfig: { ...customAgent.adapterConfig, mcpConfigPath: e.target.value } })} placeholder={mcpPlaceholder(customAgent.type, mcpFormat)} style={{ flex: 1 }} />
              <button className="btn btn-secondary" onClick={async () => { const p = await pickFile(mcpFileFilter(customAgent.type, mcpFormat)); if (p) onCustomChange({ ...customAgent, adapterConfig: { ...customAgent.adapterConfig, mcpConfigPath: p } }); }} disabled={busy} type="button">浏览</button>
            </div>
            <p style={{ fontSize: 11, color: "var(--text-tertiary)", marginTop: 4 }}>{mcpHint(customAgent.type, mcpFormat)}</p>
          </div>
        )}
        <button className="btn btn-primary" onClick={() => onSaveCustom()} disabled={busy} type="button" style={{ marginTop: 4 }}>
          <svg className="icon icon-sm" viewBox="0 0 24 24"><polyline points="20 6 9 17 4 12" /></svg>
          添加 Agent
        </button>
      </div>
    </div>
  );
}

// ── 辅助函数 ──────────────────────────────────────────────────────

function agentTypeLabel(type: AgentType): string {
  const map: Record<AgentType, string> = { universal: "Universal 通用中枢", codex: "Codex", claude: "Claude", claudeCode: "Claude Code", claudeCowork: "Claude Desktop Cowork", cursor: "Cursor", trae: "Trae", custom: "自定义", cherryStudio: "Cherry Studio", opencode: "OpenCode" };
  return map[type] ?? type;
}

function agentPlaceholder(type: AgentType): string {
  const map: Partial<Record<AgentType, string>> = { universal: "Skills Manager 中枢", opencode: "OpenCode", codex: "Codex", claudeCode: "Claude Code", claudeCowork: "Claude Desktop Cowork", cursor: "Cursor", trae: "Trae" };
  return map[type] ?? "例如 My Agent";
}

function skillsPlaceholder(type: AgentType): string {
  const map: Partial<Record<AgentType, string>> = { universal: "<程序目录>\\skills", opencode: "~/.opencode/skills", codex: "~/.codex/skills", claudeCode: "~/.claude/skills", claudeCowork: "%LOCALAPPDATA%\\Claude-3p\\...\\skills", cursor: "~/.cursor/skills", trae: "~/.trae/skills" };
  return map[type] ?? "C:\\path\\to\\skills";
}

/// 选择内置类型时预填默认名称；自定义类型留空由用户填写。
function defaultAgentName(type: AgentType): string {
  return type === "custom" ? "" : agentPlaceholder(type);
}

/// 选择内置类型时预填默认 Skills 目录；`~` 由后端展开为用户主目录。
function defaultAgentSkillsPath(type: AgentType, hubPath: string): string {
  if (type === "universal") return hubPath;
  return type === "custom" ? "" : skillsPlaceholder(type);
}

function mcpPlaceholder(type: AgentType, format?: string): string {
  if (type === "custom" && format) {
    const map: Partial<Record<McpFormat, string>> = { generic: "mcp_config.json", claude: "~/.claude.json", opencode: "~/.opencode.json", codex: "~/.codex/config.toml", trae: "~/.trae/mcp.json" };
    return map[format as McpFormat] ?? "MCP 配置文件路径";
  }
  const map: Partial<Record<AgentType, string>> = { opencode: "~/.opencode.json", codex: "~/.codex/config.toml", claudeCode: "~/.claude.json", trae: "~/.trae/mcp.json" };
  return map[type] ?? "MCP 配置文件路径";
}

function mcpHint(type: AgentType, format?: string): string {
  if (type === "custom" && format) {
    return "自定义 Harness 需要同时填写 MCP 配置路径和格式";
  }
  const map: Partial<Record<AgentType, string>> = { opencode: "留空使用默认 ~/.opencode.json", codex: "留空使用默认 ~/.codex/config.toml", claudeCode: "留空使用默认 ~/.claude.json", trae: "留空使用默认 ~/.trae/mcp.json" };
  return map[type] ?? "留空则使用默认路径";
}

function mcpFileFilter(type: AgentType, format?: string): Array<{ name: string; extensions: string[] }> | undefined {
  if (type === "custom" && format) {
    const map: Partial<Record<McpFormat, Array<{ name: string; extensions: string[] }>>> = { generic: [{ name: "JSON", extensions: ["json"] }], claude: [{ name: "JSON", extensions: ["json"] }], opencode: [{ name: "JSON", extensions: ["json"] }], codex: [{ name: "TOML", extensions: ["toml"] }], trae: [{ name: "JSON", extensions: ["json"] }] };
    return map[format as McpFormat];
  }
  const map: Partial<Record<AgentType, Array<{ name: string; extensions: string[] }>>> = { opencode: [{ name: "JSON", extensions: ["json"] }], codex: [{ name: "TOML", extensions: ["toml"] }], claudeCode: [{ name: "JSON", extensions: ["json"] }], trae: [{ name: "JSON", extensions: ["json"] }] };
  return map[type];
}
