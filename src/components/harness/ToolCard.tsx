import { useState } from "react";
import { Folder, Layers, PencilLine, RefreshCw, Trash2 } from "lucide-react";
import { api } from "../../api";
import { adapterText } from "./adapter";
import { mcpAccess, targetOf } from "../../lib/text";
import { cx } from "../../lib/utils";
import { useShell } from "../../shell";
import type { AgentProfile, HarnessPreset } from "../../types";
import { Button, Icon, Pick, Tag, Tile } from "../ui/kit";
import { DangerDialog } from "../ui/Layer";
import { Menu } from "../ui/Menu";
import { toolIcon } from "../ui/toolIcon";
import { useFlash } from "../ui/useFlash";
import { ToolDetail } from "./ToolDetail";

export function ToolCard({ agent, preset, onEdit }: { agent: AgentProfile; preset?: HarnessPreset; onEdit: () => void }) {
  const { wb, state, attempt, refreshAll, openDrawer } = useShell();
  const [dialog, setDialog] = useState<"detail" | "delete" | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const { ref, className } = useFlash(agent.id);
  const target = targetOf(agent);
  const installed = state.skills.filter((skill) => skill.installedAgentIds.includes(agent.id));
  const unregistered = agent.type === "claudeCowork" && installed.some((skill) => skill.copies.some((copy) => copy.agentId === agent.id && copy.isRegistered === false));
  const mcp = wb.data.mcpInstalls.filter((install) => install.target === target);
  const access = mcpAccess(agent, preset);
  const linked = wb.data.links.find((entry) => entry.target === target)?.categories ?? [];
  const names = [...(wb.data.categories?.categories.map((category) => category.name) ?? []), ...linked.filter((category) => !category.exists).map((category) => category.name)];
  const supported = wb.data.installs?.harnesses.find((harness) => harness.agentId === agent.id)?.supported ?? true;
  const waiting = wb.changes.filter((change) => change.target === target).length;
  const broken = preset?.status === "unreadable" ? preset.message ?? "目录不可读" : null;
  const linkedNow = (name: string) => linked.some((category) => category.name === name);

  async function toggle(name: string) {
    setSaving(name);
    await attempt(async () => {
      await (linkedNow(name) ? api.unlinkHarnessCategories(target, [name]) : api.linkHarnessCategories(target, [name]));
      await wb.reload();
    });
    setSaving(null);
  }

  const mcpText = access === "writable" ? `${mcp.length} 个 MCP` : access === "readonly" ? "MCP 暂不可写" : "不支持 MCP";
  return (
    <article className={cx("sm-c", className)} data-harness={agent.id} ref={ref}>
      <div className="sm-row sm-card-head">
        <Tile icon={toolIcon(target)} large />
        <div className="sm-grow">
          <h2 className="sm-cut" title={agent.name}>{agent.name}</h2>
          <p className="sm-t3 sm-cut">{installed.length} 个 Skill · {mcpText}{agent.type === "custom" ? " · 自定义" : ""}</p>
        </div>
        <Menu
          items={[
            { icon: Layers, label: agent.type === "custom" ? "查看内容与验收" : "查看装了什么", onSelect: () => setDialog("detail") },
            { icon: PencilLine, label: "编辑…", onSelect: onEdit },
            { icon: RefreshCw, label: "重新检测", onSelect: () => void refreshAll() },
            { icon: Trash2, label: "从列表移除…", danger: true, onSelect: () => setDialog("delete") },
          ]}
          label={`${agent.name} 的操作`}
        />
      </div>
      <p className="sm-t3 sm-row sm-path"><Icon icon={Folder} size={14} /><span className="sm-mono">{agent.skillsPath}</span></p>
      {agent.userTags.length > 0 && (
        <div aria-label="本机标签" className="sm-row sm-wrap" role="group">{agent.userTags.map((tag) => <Tag key={tag} title="本机标签，不同步，也不影响按分类安装">{tag}</Tag>)}</div>
      )}
      <div className="sm-to">
        <span className="sm-t3">安装这些分类</span>
        <div className="sm-chips">
          {names.map((name) => {
            const gone = linked.some((category) => category.name === name && !category.exists);
            return (
              <Pick
                checked={linkedNow(name)}
                data-link={`${target}=${name}`}
                disabled={saving !== null || !supported || wb.running}
                key={name}
                label={name}
                note={gone ? "已删除" : undefined}
                onToggle={() => void toggle(name)}
                title={gone ? "这个分类已经不存在，点一下取消关联" : undefined}
              />
            );
          })}
          {!names.length && <span className="sm-t3">还没有分类。在 Skills 页的「管理分类」里新建。</span>}
        </div>
      </div>
      <span className="sm-grow" />
      <div className="sm-row sm-state">
        {broken
          ? <><span className="sm-grow sm-t-red sm-brk">读取失败：{broken}</span><Button disabled={wb.loading} onClick={() => void refreshAll()} small>重新检测</Button></>
          : unregistered
            ? <><span className="sm-grow sm-t2">有 Skill 没有登记到插件清单</span><Button disabled={state.busy} onClick={() => void state.repairCowork(agent.id)} small>修复清单</Button></>
            : !supported
              ? <span className="sm-grow sm-t2">暂不支持从资源库安装</span>
              : waiting
                ? <><span className="sm-grow sm-t-amber">{waiting} 项变更待执行</span><Button onClick={() => openDrawer("change")} small>查看</Button></>
                : <span className="sm-grow sm-t2">{wb.planning ? "正在比对…" : "和资源库一致"}</span>}
      </div>
      {dialog === "detail" && <ToolDetail access={access} agent={agent} installed={installed} mcp={mcp.map((install) => install.server)} mcpPath={adapterText(agent, "mcpConfigPath") || preset?.mcpConfigPath || ""} onClose={() => setDialog(null)} onEdit={onEdit} />}
      {dialog === "delete" && (
        <DangerDialog
          busy={state.busy}
          confirmLabel="从列表移除"
          icon={Trash2}
          onClose={() => setDialog(null)}
          onConfirm={() => void state.deleteAgent(agent.id).then(async (done) => {
            if (!done) return;
            setDialog(null);
            await wb.reload();
          })}
          title={`从列表移除 ${agent.name}？`}
        >
          <p>只删除这条设置，不会删除目录里的文件{installed.length ? `；已装的 ${installed.length} 个 Skill 会留在原处` : ""}。</p>
          <p className="sm-line">{agent.skillsPath}</p>
        </DangerDialog>
      )}
    </article>
  );
}
