import { useState } from "react";
import { Eye, EyeOff, Folder, Layers, PencilLine, RefreshCw, TriangleAlert } from "lucide-react";
import { api } from "../../api";
import { useAhead } from "../../hooks/useAhead";
import { isParked, touches } from "../../lib/changes";
import { cardText, installsStatus } from "../../lib/places";
import { mcpAccess, targetOf, toolOf } from "../../lib/text";
import { cx } from "../../lib/utils";
import { useShell } from "../../shell";
import type { AgentProfile, HarnessCategoryLink, HarnessPreset } from "../../types";
import { Button, Icon, Note, Pick, Tag, Tile } from "../ui/kit";
import { Menu } from "../ui/Menu";
import { toolIcon } from "../ui/toolIcon";
import { useFlash } from "../ui/useFlash";
import { ToolDetail } from "./ToolDetail";

const NONE: HarnessCategoryLink["categories"] = [];

export function ToolCard({ agent, preset, onEdit }: { agent: AgentProfile; preset?: HarnessPreset; onEdit: () => void }) {
  const { wb, state, attempt, refreshAll, refreshCategories, openDrawer, openTask, toast } = useShell();
  const [detail, setDetail] = useState(false);
  const [saving, setSaving] = useState<string | null>(null);
  const { ref, className } = useFlash(agent.id);
  const target = targetOf(agent);
  const harness = wb.data.installs?.harnesses.find((entry) => entry.agentId === agent.id);
  // 插件清单里漏登的只有 Cowork 才有，来自它自己的清单文件。
  const unlisted = new Set(agent.type === "claudeCowork" ? state.skills.filter((skill) => skill.copies.some((copy) => copy.agentId === agent.id && copy.isRegistered === false)).map((skill) => skill.title) : []);
  const mcp = [...new Set(wb.data.mcpInstalls.filter((install) => toolOf(install.target) === target).map((install) => install.server))];
  const access = mcpAccess(agent, preset);
  const [linked, show] = useAhead(wb.data.links.find((entry) => entry.target === target)?.categories ?? NONE);
  const names = [...(wb.data.categories?.categories.map((category) => category.name) ?? []), ...linked.filter((category) => !category.exists).map((category) => category.name)];
  const supported = harness?.supported ?? true;
  const here = wb.changes.filter((change) => touches(change, target));
  const waiting = here.filter((change) => !isParked(change)).length;
  const status = installsStatus(wb);
  const verdict = cardText(wb.data.installs, harness);
  const count = harness ? `${harness.counts.total} 个 Skill` : status.state === "loading" ? "正在读取…" : "Skill 数未知";
  const broken = preset?.status === "unreadable" ? preset.message ?? "目录不可读" : null;
  const linkedNow = (name: string) => linked.some((category) => category.name === name);

  async function toggle(name: string) {
    setSaving(name);
    await attempt(async () => {
      const on = !linkedNow(name);
      await (on ? api.linkHarnessCategories(target, [name]) : api.unlinkHarnessCategories(target, [name]));
      toast(on ? `${agent.name} 会安装「${name}」里的 Skill，执行变更后才会写入` : `${agent.name} 不再按「${name}」安装`);
      show((current) => (on ? [...current, { name, exists: true }] : current.filter((category) => category.name !== name)));
      void refreshCategories();
    });
    setSaving(null);
  }

  const mcpText =
    access === "writable" ? `${mcp.length} 个 MCP` : access === "readonly" ? "MCP 只能导入" : access === "unverified" ? "MCP 待核实" : "不支持 MCP";
  return (
    <article className={cx("sm-c", className)} data-harness={agent.id} ref={ref}>
      <div className="sm-row sm-card-head">
        <Tile icon={toolIcon(target)} large />
        <div className="sm-grow">
          <h2 className="sm-cut"><button className="sm-card-link sm-cut" onClick={() => setDetail(true)} title={agent.name} type="button">{agent.name}</button></h2>
          <p className="sm-t3 sm-cut">{count} · {mcpText}{agent.type === "custom" ? " · 自定义" : ""}</p>
        </div>
        <Menu
          items={[
            { icon: Layers, label: agent.type === "custom" ? "查看内容与验收" : "查看装了什么", onSelect: () => setDetail(true) },
            { icon: PencilLine, label: "编辑…", onSelect: onEdit },
            { icon: RefreshCw, label: "重新检测", onSelect: () => void refreshAll() },
            { icon: EyeOff, label: "隐藏", disabled: state.busy, title: "不再参与安装与同步；文件与配置都保留，随时可以恢复", onSelect: () => void state.hideAgent(agent.id, wb.reload) },
          ]}
          label={`${agent.name} 的操作`}
        />
      </div>
      <p className="sm-t3 sm-row sm-path"><Icon icon={Folder} size={14} /><span className="sm-mono">{agent.skillsPath}</span></p>
      {harness?.warnings?.map((warning) => (
        <Note icon={TriangleAlert} key={warning.path} tone="amber">{warning.message}<span className="sm-block sm-mono">{warning.path}</span></Note>
      ))}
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
          : unlisted.size > 0
            ? <><span className="sm-grow sm-t2">有 Skill 没有登记到插件清单</span><Button disabled={state.busy} onClick={() => void state.repairCowork(agent.id)} small>修复清单</Button></>
            : !supported
              ? <span className="sm-grow sm-t2">暂不支持从资源库安装</span>
              : waiting
                ? <><span className="sm-grow sm-t-amber">{waiting} 项变更待执行{verdict.act && `，${verdict.text}`}</span><Button onClick={() => openDrawer("change")} small>查看</Button></>
                : status.state === "failed"
                  ? <><span className="sm-grow sm-t-red">安装记录读取失败</span><Button disabled={wb.loading} onClick={() => void refreshAll()} small>重新读取</Button></>
                  : wb.planning || status.state === "loading"
                    ? <span className="sm-grow sm-t2">正在比对…</span>
                    : verdict.act
                      ? <><span className="sm-grow sm-t2">{verdict.text}</span><Button onClick={() => (here.some(isParked) ? openDrawer("change") : openTask("adopt"))} small>{here.some(isParked) ? "查看原因" : "去接管"}</Button></>
                      : <span className="sm-grow sm-t2">{verdict.text}</span>}
      </div>
      {detail && <ToolDetail access={access} agent={agent} harness={harness} unlisted={unlisted} mcp={mcp} onClose={() => setDetail(false)} onEdit={onEdit} preset={preset} />}
    </article>
  );
}

/** 已隐藏的工具：只说明状态并给出恢复入口，不列分类和安装数，避免看起来还在参与安装。 */
export function HiddenToolCard({ id, name, path, type }: { id: string; name: string; path: string; type: AgentProfile["type"] }) {
  const { wb, state } = useShell();
  return (
    <article className="sm-c sm-c-hidden" data-harness={id}>
      <div className="sm-row sm-card-head">
        <Tile icon={toolIcon(type)} large />
        <h2 className="sm-grow sm-cut" title={name}>{name}</h2>
        <Tag icon={EyeOff}>已隐藏</Tag>
      </div>
      <p className="sm-t3 sm-row sm-path"><Icon icon={Folder} size={14} /><span className="sm-mono">{path}</span></p>
      <span className="sm-grow" />
      <div className="sm-row sm-state">
        <span className="sm-grow sm-t2">不参与安装与同步，文件与配置都保留着</span>
        <Button disabled={state.busy} icon={Eye} onClick={() => void state.unhideAgent(id, wb.reload)} small>恢复显示</Button>
      </div>
    </article>
  );
}
