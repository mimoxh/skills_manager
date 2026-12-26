import { useMemo, useState } from "react";
import { Boxes, EyeOff, FolderSymlink, Plus, RefreshCw, TriangleAlert } from "lucide-react";
import { isReadonlyTool } from "../../lib/agentType";
import { names } from "../../lib/text";
import { useShell } from "../../shell";
import type { AgentProfile, HarnessPreset } from "../../types";
import { ReadonlySkills } from "../skills/ReadonlySkills";
import { Button, Choice, Empty, IconButton, Note, Switch, Tag, Tile } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { MaintenanceSkills } from "./MaintenanceSkills";
import { StaleRecords } from "./StaleRecords";
import { HiddenToolCard, ToolCard } from "./ToolCard";
import { ToolForm } from "./ToolForm";

const blank = (type: AgentProfile["type"], name = ""): AgentProfile => ({ id: "", name, type, skillsPath: "", adapterConfig: {}, userTags: [] });

const byName = (a: { name: string; path: string }, b: { name: string; path: string }) =>
  a.name < b.name ? -1 : a.name > b.name ? 1 : a.path < b.path ? -1 : a.path > b.path ? 1 : 0;

/** 每个工具一张卡：直接勾选要安装的分类；下面是随程序提供的维护 Skill。 */
export function HarnessView() {
  const { state, wb, refreshAll } = useShell();
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState<AgentProfile | null>(null);
  const [showHidden, setShowHidden] = useState(false);
  const agents = state.agents.filter((agent) => agent.type !== "universal" && !isReadonlyTool(agent.type));
  const presetOf = useMemo(() => new Map(state.presets.flatMap((preset) => preset.agentIds.map((id) => [id, preset] as const))), [state.presets]);
  const orphans = state.presets.filter((preset) => preset.status === "unreadable" && !agents.some((agent) => preset.agentIds.includes(agent.id)));
  const broken = state.presets.filter((preset) => preset.status === "unreadable").length;
  const total = agents.length + orphans.length;
  const hidden = [
    ...state.hiddenAgents.map((agent) => ({ id: agent.id, name: agent.name, path: agent.skillsPath, type: agent.type })),
    // 隐藏后目录读不出来的预设没有工具设置，只能按预设列出。
    ...state.hiddenPresets
      .filter((preset) => preset.agentIds.length > 0 && !state.hiddenAgents.some((agent) => preset.agentIds.includes(agent.id)))
      .map((preset) => ({ id: preset.agentIds[0], name: preset.name, path: preset.skillsPath ?? "", type: preset.type })),
  ];
  const cards = [
    ...agents.map((agent) => ({ name: agent.name, path: agent.skillsPath, card: <ToolCard agent={agent} key={agent.id} onEdit={() => setDraft(agent)} preset={presetOf.get(agent.id)} /> })),
    ...(showHidden ? hidden.map((item) => ({ ...item, card: <HiddenToolCard {...item} key={item.id} /> })) : []),
  ];
  // 列表本来就按名称排；带上隐藏项时重排一次，让它们回到原来的位置。
  if (showHidden) cards.sort(byName);

  return (
    <div className="sm-page">
      <div className="sm-top">
        <div className="sm-grow">
          <h1 className="sm-title">{total} 个工具</h1>
          <p className="sm-t2">{total > 0 && (broken ? `${broken} 个读取失败，其余都能正常安装。` : "都能正常读取。")}勾选分类只决定应该装什么，确认变更后才会执行。</p>
        </div>
        <div className="sm-row sm-t2 sm-show-hidden">
          <span aria-hidden="true">显示已隐藏{hidden.length > 0 && `（${hidden.length}）`}</span>
          <Switch checked={showHidden} disabled={hidden.length === 0 && !showHidden} label="显示已隐藏" onChange={setShowHidden} />
        </div>
        <IconButton disabled={wb.loading || state.busy} icon={RefreshCw} label="重新检测" onClick={() => void refreshAll()} spin={wb.loading} />
        <Button icon={Plus} kind="main" onClick={() => setAdding(true)}>添加工具</Button>
      </div>
      {total === 0 && !showHidden && (
        <div className="sm-list">
          {hidden.length > 0
            ? <Empty icon={EyeOff} title="工具都已隐藏">打开「显示已隐藏」就能恢复。</Empty>
            : <Empty icon={Boxes} title="没有检测到工具">装好工具后重新检测，或手动添加技能目录。</Empty>}
        </div>
      )}
      <div className="sm-cards">
        {cards.map((item) => item.card)}
      </div>
      {orphans.map((preset) => (
        <div className="sm-gap-top" key={preset.type}><Note icon={TriangleAlert} tone="red">{preset.name} 读取失败：{preset.message ?? "目录不可读"}{preset.skillsPath && <span className="sm-block sm-mono sm-brk">{preset.skillsPath}</span>}</Note></div>
      ))}
      <SharedFolder />
      <ReadOnlyFolders />
      <StaleRecords />
      <MaintenanceSkills />
      {adding && (
        <AddTool
          onClose={() => setAdding(false)}
          onForm={(next) => {
            setAdding(false);
            setDraft(next);
          }}
        />
      )}
      {draft && <ToolForm initial={draft} onClose={() => setDraft(null)} preset={presetOf.get(draft.id)} />}
    </div>
  );
}

/** 多个工具共用的 ~/.agents/skills：装在这里的，下面这些工具都读得到。 */
function SharedFolder() {
  const { wb } = useShell();
  const { installs } = wb.data;
  const root = installs?.roots.find((item) => item.kind === "shared");
  const readers = installs?.harnesses.filter((harness) => harness.readRoots.some((item) => item.rootId === root?.id)) ?? [];
  if (!installs || !root || !readers.length) return null;
  const count = new Set([...installs.installs, ...installs.localCopies].filter((item) => item.rootId === root.id).map((item) => item.path)).size;
  return (
    <section aria-label="共享目录" data-shared-root="">
      <div className="sm-sect"><h2>共享目录</h2><span className="sm-t3 sm-cut">装在这里的，读取它的工具都能用；改动前会逐个列出受影响的工具</span></div>
      <ul className="sm-list">
        <li className="sm-li-tall">
          <Tile icon={FolderSymlink} large />
          <span className="sm-grow">
            <strong className="sm-mono sm-block sm-brk">{root.path}</strong>
            <span className="sm-t3 sm-block sm-brk">{count} 个 Skill · 供 {names(readers.map((harness) => harness.targetName))} 读取</span>
            {root.readError && <span className="sm-t-red sm-block sm-brk">读取失败：{root.readError}</span>}
          </span>
          {!root.exists && <Tag>还没有创建</Tag>}
        </li>
      </ul>
    </section>
  );
}

/** 桌面应用内置、Bot 私有和没有技能目录的应用：只说明，不写入。 */
function ReadOnlyFolders() {
  const { wb } = useShell();
  const { installs } = wb.data;
  const notices = installs?.notices ?? [];
  if (!installs?.readonlyCopies.length && !notices.length) return null;
  return (
    <section aria-label="只读目录" data-readonly="">
      <div className="sm-sect"><h2>系统与应用内置</h2><span className="sm-t3 sm-cut">只供查看：不计入 Skill 总数，不写入，也不接管</span></div>
      <ReadonlySkills each />
      {notices.map((notice) => <div className="sm-gap" key={notice.target}><Note><strong>{notice.targetName}</strong>：{notice.message}</Note></div>)}
    </section>
  );
}

/** 常见工具有默认目录，选了就能加；Cowork 和自定义工具要自己填目录。 */
function AddTool({ onClose, onForm }: { onClose: () => void; onForm: (draft: AgentProfile) => void }) {
  const { state, wb } = useShell();
  const [choice, setChoice] = useState<string>("custom");
  const presets = state.presets.filter((preset) => !preset.inMainList && !isReadonlyTool(preset.type));
  const preset = presets.find((item) => item.type === choice);

  async function next(chosen: HarnessPreset | undefined) {
    if (!chosen) return onForm(blank("custom"));
    if (!chosen.skillsPath) return onForm(blank(chosen.type, chosen.name));
    if (await state.addPreset(chosen)) {
      await wb.reload();
      onClose();
    }
  }

  return (
    <Dialog
      footer={
        <>
          <Button disabled={state.busy} onClick={onClose}>取消</Button>
          <Button disabled={state.busy} kind="main" onClick={() => void next(preset)}>{preset?.skillsPath ? "添加" : "下一步"}</Button>
        </>
      }
      icon={Plus}
      onClose={onClose}
      sub="装好的常见工具会自动识别；没识别到的在这里添加。"
      title="添加工具"
    >
      <div aria-label="要添加的工具" className="sm-opts" role="radiogroup">
        {presets.map((item) => (
          <Choice
            checked={choice === item.type}
            detail={item.skillsPath ? <span className="sm-mono sm-brk">{item.skillsPath}</span> : item.type === "claudeCowork" ? "需要选择插件的 skills 目录" : "没有发现技能目录，要自己选择已有的目录"}
            key={item.type}
            onSelect={() => setChoice(item.type)}
            title={item.name}
          />
        ))}
        <Choice checked={choice === "custom"} detail="填写名称和技能目录，MCP 配置可以不填" onSelect={() => setChoice("custom")} title="自定义工具" />
      </div>
    </Dialog>
  );
}
