import { useEffect, useMemo, useState } from "react";
import { api } from "../../api";
import type { AgentProfile, AgentType, GroupedSkill, HarnessPreset, HarnessVerification } from "../../types";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { Dialog } from "../ui/Dialog";
import { Menu, type MenuEntry } from "../ui/Menu";
import { HarnessCategoryLinksPanel } from "./HarnessCategoryLinksPanel";
import { MaintenanceSkillsPanel } from "./MaintenanceSkillsPanel";

const mcpAgentTypes: AgentType[] = ["codex", "claudeCode", "opencode", "trae"];

type McpFormat = "generic" | "claude" | "opencode" | "codex" | "trae";
const mcpFormatOptions: Array<{ value: McpFormat; label: string }> = [
  { value: "generic", label: "通用 JSON" },
  { value: "claude", label: "Claude（JSON）" },
  { value: "opencode", label: "OpenCode（JSON）" },
  { value: "codex", label: "Codex（TOML）" },
  { value: "trae", label: "Trae（JSON）" },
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

function adapterText(agent: AgentProfile, key: string): string {
  const value = agent.adapterConfig?.[key];
  return typeof value === "string" ? value : "";
}

interface AgentsViewProps {
  agents: AgentProfile[];
  skills: GroupedSkill[];
  presets: HarnessPreset[];
  busy: boolean;
  onAddPreset: (preset: HarnessPreset) => Promise<void>;
  onSave: (agent: AgentProfile) => Promise<boolean>;
  onDelete: (agentId: string) => Promise<void>;
  onRepairCowork: (agentId: string) => Promise<void>;
  onRefresh: () => Promise<void>;
}

/** 本机的 Harness：只列检测到的和手动添加的，其余预设收在「添加」里。 */
export function AgentsView({ agents, skills, presets, busy, onAddPreset, onSave, onDelete, onRepairCowork, onRefresh }: AgentsViewProps) {
  const [detailId, setDetailId] = useState<string | null>(null);
  const [draft, setDraft] = useState<AgentProfile | null>(null);
  const [deleting, setDeleting] = useState<AgentProfile | null>(null);
  // 目标增减后，关联与维护 Skill 两块要按新的 Harness 重读。
  const [round, setRound] = useState(0);

  const harnesses = agents.filter((agent) => agent.type !== "universal");
  const presetOf = useMemo(() => {
    const map = new Map<string, HarnessPreset>();
    for (const preset of presets) for (const id of preset.agentIds) map.set(id, preset);
    return map;
  }, [presets]);
  const unreadable = presets.filter(
    (preset) => preset.status === "unreadable" && !harnesses.some((agent) => preset.agentIds.includes(agent.id)),
  );
  const installedIn = (id: string) => skills.filter((skill) => skill.installedAgentIds.includes(id));
  const detail = harnesses.find((agent) => agent.id === detailId) ?? null;

  const entries: MenuEntry[] = presets
    .filter((preset) => !preset.inMainList)
    .map((preset) => ({
      label: preset.name,
      hint: preset.skillsPath ?? "需要选择插件的 skills 目录",
      onSelect: () => {
        if (preset.skillsPath) {
          void onAddPreset(preset).then(() => setRound((value) => value + 1));
        } else {
          setDraft({ id: "", name: preset.name, type: preset.type, skillsPath: "", adapterConfig: {}, userTags: [] });
        }
      },
    }));
  entries.push({
    label: "自定义 Harness…",
    hint: "填写名称和技能目录",
    onSelect: () => setDraft({ id: "", name: "", type: "custom", skillsPath: "", adapterConfig: {}, userTags: [] }),
  });

  return (
    <div className="hz">
      <header className="page-head">
        <h1>Harness</h1>
        <div className="page-head-space" />
        <button
          className="btn btn-secondary btn-sm"
          disabled={busy}
          onClick={() => void onRefresh().then(() => setRound((value) => value + 1))}
          type="button"
        >
          刷新
        </button>
        <Menu disabled={busy} entries={entries} label="添加" primary />
      </header>

      <section className="wb-section" aria-label="本机 Harness">
        {harnesses.length + unreadable.length === 0 && (
          <div className="wb-empty">没有检测到 Harness。用右上角的「添加」选择预设，或填写自己的技能目录。</div>
        )}
        <ul className="hz-list">
          {harnesses.map((agent) => {
            const preset = presetOf.get(agent.id);
            const mcp = preset?.mcpConfigPath || adapterText(agent, "mcpConfigPath");
            const broken = preset?.status === "unreadable";
            return (
              <li data-harness={agent.id} key={agent.id}>
                <button className="hz-row" onClick={() => setDetailId(agent.id)} type="button">
                  <span className="hz-main">
                    <strong>{agent.name}</strong>
                    <span className="hz-path">{agent.skillsPath}</span>
                    {broken && <span className="hz-broken">{preset?.message ?? "目录不可读"}</span>}
                  </span>
                  {(agent.userTags ?? []).map((tag) => <span className="wb-tag" key={`tag-${tag}`} title="本机标签">{tag}</span>)}
                  {agent.type === "custom" && <span className="wb-tag">自定义</span>}
                  {mcp && <span className="wb-tag">MCP</span>}
                  <span className="hz-count">{installedIn(agent.id).length} 个 Skill</span>
                </button>
              </li>
            );
          })}
          {unreadable.map((preset) => (
            <li key={preset.type}>
              <div className="hz-row">
                <span className="hz-main">
                  <strong>{preset.name}</strong>
                  {preset.skillsPath && <span className="hz-path">{preset.skillsPath}</span>}
                  <span className="hz-broken">{preset.message ?? "目录不可读"}</span>
                </span>
              </div>
            </li>
          ))}
        </ul>
      </section>

      <section className="wb-section" aria-label="分类关联">
        <div className="wb-section-head"><h2>分类关联</h2></div>
        <HarnessCategoryLinksPanel key={`links-${round}`} />
      </section>

      <MaintenanceSkillsPanel key={`maintenance-${round}`} />

      {detail && (
        <HarnessDetail
          agent={detail}
          busy={busy}
          installed={installedIn(detail.id)}
          onClose={() => setDetailId(null)}
          onDelete={() => { setDetailId(null); setDeleting(detail); }}
          onEdit={() => { setDetailId(null); setDraft(detail); }}
          onRepairCowork={() => void onRepairCowork(detail.id)}
        />
      )}
      {draft && (
        <HarnessForm
          agent={draft}
          busy={busy}
          onChange={setDraft}
          onClose={() => setDraft(null)}
          onSave={() => {
            void onSave(draft).then((saved) => {
              if (!saved) return;
              setDraft(null);
              setRound((value) => value + 1);
            });
          }}
        />
      )}
      {deleting && (
        <ConfirmDialog
          busy={busy}
          confirmLabel="确认删除"
          message={`从列表里删除「${deleting.name}」。只删除这条设置，不会删除 ${deleting.skillsPath} 里的文件${installedIn(deleting.id).length ? `；其中已装的 ${installedIn(deleting.id).length} 个 Skill 会留在原处` : ""}。`}
          onClose={() => setDeleting(null)}
          onConfirm={() => {
            void onDelete(deleting.id).then(() => {
              setDeleting(null);
              setRound((value) => value + 1);
            });
          }}
          title="删除 Harness"
        />
      )}
    </div>
  );
}

function HarnessDetail({ agent, installed, busy, onClose, onEdit, onDelete, onRepairCowork }: {
  agent: AgentProfile;
  installed: GroupedSkill[];
  busy: boolean;
  onClose: () => void;
  onEdit: () => void;
  onDelete: () => void;
  onRepairCowork: () => void;
}) {
  const facts = [
    ["Skills 目录", agent.skillsPath],
    ["MCP 配置", adapterText(agent, "mcpConfigPath")],
    ["插件包", adapterText(agent, "pluginRoot")],
    ["Cowork 清单", adapterText(agent, "manifestPath")],
    ["标签", (agent.userTags ?? []).join("、")],
  ].filter(([, value]) => value);
  const copyOf = (skill: GroupedSkill) => skill.copies.find((copy) => copy.agentId === agent.id);
  const unregistered = installed.some((skill) => copyOf(skill)?.isRegistered === false);

  return (
    <Dialog label={agent.name} large maxWidth={680} onClose={onClose}>
      <div className="hz-dialog-head"><h2>{agent.name}</h2></div>
      <div className="hz-dialog-body">
        <dl className="hz-facts">
          {facts.map(([label, value]) => (
            <div key={label}><dt>{label}</dt><dd>{value}</dd></div>
          ))}
        </dl>
        <h3>已安装的 Skill（{installed.length}）</h3>
        {installed.length === 0 && <p className="wb-muted">这里还没有 Skill。</p>}
        <ul className="hz-skills">
          {installed.map((skill) => {
            const copy = copyOf(skill);
            return (
              <li key={skill.title} title={copy?.description ?? undefined}>
                <span>{skill.title}</span>
                {copy?.isRegistered === false && <span className="wb-tag">未注册</span>}
                {copy?.version && <small>v{copy.version}</small>}
              </li>
            );
          })}
        </ul>
        <p className="wb-muted">安装、更新和移除在 Skills 页或工作台里先预览再执行。</p>
        {agent.type === "custom" && <HarnessVerificationSection agent={agent} busy={busy} installedSkills={installed} />}
      </div>
      <div className="hz-dialog-foot">
        <button className="btn btn-danger" disabled={busy} onClick={onDelete} type="button">删除</button>
        <div className="page-head-space" />
        {agent.type === "claudeCowork" && unregistered && (
          <button className="btn btn-secondary" disabled={busy} onClick={onRepairCowork} type="button">修复 Cowork 清单</button>
        )}
        <button className="btn btn-secondary" disabled={busy} onClick={onEdit} type="button">编辑</button>
        <button className="btn btn-primary" onClick={onClose} type="button">关闭</button>
      </div>
    </Dialog>
  );
}

function HarnessForm({ agent, busy, onChange, onClose, onSave }: {
  agent: AgentProfile;
  busy: boolean;
  onChange: (agent: AgentProfile) => void;
  onClose: () => void;
  onSave: () => void;
}) {
  const [tagText, setTagText] = useState((agent.userTags ?? []).join("、"));
  const custom = agent.type === "custom";
  const format = adapterText(agent, "mcpFormat");
  const mcpPath = adapterText(agent, "mcpConfigPath");
  const showMcpPath = mcpAgentTypes.includes(agent.type) || (custom && format !== "");
  const setAdapter = (patch: Record<string, unknown>) =>
    onChange({ ...agent, adapterConfig: { ...agent.adapterConfig, ...patch } });
  const incomplete = !agent.name.trim() || !agent.skillsPath.trim() || (custom && format !== "" && !mcpPath.trim());

  return (
    <Dialog label={agent.id ? "编辑 Harness" : "添加 Harness"} large maxWidth={560} onClose={onClose}>
      <div className="hz-dialog-head"><h2>{agent.id ? `编辑 ${agent.name}` : custom ? "添加自定义 Harness" : `添加 ${agent.name}`}</h2></div>
      <div className="hz-dialog-body">
        <label className="hz-field">
          <span>名称</span>
          <input aria-label="名称" className="input" onChange={(event) => onChange({ ...agent, name: event.target.value })} value={agent.name} />
        </label>
        <div className="hz-field">
          <span>Skills 目录</span>
          <div className="hz-pick">
            <input aria-label="Skills 安装目录" className="input" onChange={(event) => onChange({ ...agent, skillsPath: event.target.value })} placeholder="C:\\Users\\you\\.tool\\skills" value={agent.skillsPath} />
            <button
              className="btn btn-secondary"
              disabled={busy}
              onClick={() => void pickFolder().then((path) => path && onChange({ ...agent, skillsPath: path }))}
              type="button"
            >
              浏览
            </button>
          </div>
        </div>
        {custom && (
          <label className="hz-field">
            <span>MCP 配置格式（选填）</span>
            <select
              aria-label="MCP 配置格式"
              className="input"
              onChange={(event) => setAdapter({ mcpFormat: event.target.value || undefined, mcpConfigPath: "" })}
              value={format}
            >
              <option value="">不使用 MCP</option>
              {mcpFormatOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
            </select>
          </label>
        )}
        {showMcpPath && (
          <div className="hz-field">
            <span>{custom ? "MCP 配置文件" : "MCP 配置文件（选填）"}</span>
            <div className="hz-pick">
              <input
                aria-label="MCP 配置文件"
                className="input"
                onChange={(event) => setAdapter({ mcpConfigPath: event.target.value })}
                placeholder={mcpPlaceholder(agent.type, format)}
                value={mcpPath}
              />
              <button
                className="btn btn-secondary"
                disabled={busy}
                onClick={() => void pickFile(mcpFileFilter(agent.type, format)).then((path) => path && setAdapter({ mcpConfigPath: path }))}
                type="button"
              >
                浏览
              </button>
            </div>
            <small>{mcpHint(agent.type, format)}</small>
          </div>
        )}
        <label className="hz-field">
          <span>标签（选填）</span>
          <input
            aria-label="标签"
            className="input"
            onChange={(event) => {
              setTagText(event.target.value);
              onChange({ ...agent, userTags: [...new Set(event.target.value.split(/[,，、]/).map((tag) => tag.trim()).filter(Boolean))] });
            }}
            placeholder="例如：工作、试用"
            value={tagText}
          />
          <small>只留在这台电脑，不同步，也不影响按分类分发</small>
        </label>
      </div>
      <div className="hz-dialog-foot">
        <div className="page-head-space" />
        <button className="btn btn-secondary" disabled={busy} onClick={onClose} type="button">取消</button>
        <button className="btn btn-primary" disabled={busy || incomplete} onClick={onSave} type="button">保存</button>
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
    <section className="hz-verify">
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
