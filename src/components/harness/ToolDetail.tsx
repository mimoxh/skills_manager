import { PencilLine } from "lucide-react";
import { mcpAccess, names, targetOf } from "../../lib/text";
import { useShell } from "../../shell";
import type { AgentProfile, GroupedSkill } from "../../types";
import { Button, Monogram, Tag } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { toolIcon } from "../ui/toolIcon";
import { adapterText } from "./adapter";
import { ToolAcceptance } from "./ToolAcceptance";

/** 工具里实际装了什么，包括不是由资源库安装的；自定义工具另有人工验收。 */
export function ToolDetail({ agent, access, installed, mcp, mcpPath, onClose, onEdit }: {
  agent: AgentProfile;
  access: ReturnType<typeof mcpAccess>;
  installed: GroupedSkill[];
  mcp: string[];
  mcpPath: string;
  onClose: () => void;
  onEdit: () => void;
}) {
  const { wb, openSkill } = useShell();
  const inLibrary = new Set(wb.data.library?.skills.map((skill) => skill.name));
  const facts = [
    ["技能目录", agent.skillsPath],
    ["MCP 配置", mcpPath && `${mcpPath}${access === "readonly" ? "（暂不可写）" : ""}`],
    ["插件包", adapterText(agent, "pluginRoot")],
    ["插件清单", adapterText(agent, "manifestPath")],
    ["标签", names(agent.userTags)],
  ].filter(([, value]) => value);
  return (
    <Dialog
      footer={
        <>
          <Button
            icon={PencilLine}
            onClick={() => {
              onClose();
              onEdit();
            }}
          >
            编辑
          </Button>
          <span className="sm-grow" />
          <Button data-autofocus="" kind="main" onClick={onClose}>知道了</Button>
        </>
      }
      icon={toolIcon(targetOf(agent))}
      onClose={onClose}
      sub={`${installed.length} 个 Skill${access === "writable" ? `，${mcp.length} 个 MCP` : ""}`}
      title={`${agent.name} 装了什么`}
      wide
    >
      <dl className="sm-facts">{facts.map(([label, value]) => <div key={label}><dt>{label}</dt><dd className="sm-brk">{value}</dd></div>)}</dl>
      {installed.length === 0 && <p className="sm-t3">这里还没有 Skill。</p>}
      <ul className="sm-targets sm-two-col">
        {installed.map((skill) => {
          const copy = skill.copies.find((entry) => entry.agentId === agent.id);
          return (
            <li key={skill.title} title={copy?.description}>
              <Monogram name={skill.title} size={26} />
              {inLibrary.has(skill.title)
                ? <button className="sm-link sm-grow sm-cut" onClick={() => { onClose(); openSkill(skill.title); }} type="button">{skill.title}</button>
                : <span className="sm-grow sm-cut">{skill.title}</span>}
              {copy?.isRegistered === false && <Tag tone="amber">未登记</Tag>}
              <span className="sm-t3 sm-num">{copy?.version ? `v${copy.version}` : ""}</span>
            </li>
          );
        })}
      </ul>
      {mcp.length > 0 && <p className="sm-t2 sm-brk">由资源库写入的 MCP：{names(mcp)}</p>}
      {agent.type === "custom" && <ToolAcceptance agent={agent} installed={installed} />}
    </Dialog>
  );
}
