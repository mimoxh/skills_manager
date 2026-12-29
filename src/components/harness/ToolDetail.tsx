import { PencilLine } from "lucide-react";
import { placeText, skillsIn, type SkillAt } from "../../lib/places";
import { mcpAccess, mcpPlaces, names, targetOf } from "../../lib/text";
import { useShell } from "../../shell";
import type { AgentProfile, HarnessPreset, InstallHarness, RootKind } from "../../types";
import { Button, Monogram, Tag } from "../ui/kit";
import { Dialog } from "../ui/Layer";
import { toolIcon } from "../ui/toolIcon";
import { adapterText } from "./adapter";
import { ToolAcceptance } from "./ToolAcceptance";

const ROOT_NAMES: Record<RootKind, string> = { own: "自己的目录", shared: "共享目录", foreign: "其他工具的目录", system: "系统自带", builtin: "应用内置" };

function SkillTags({ item }: { item: SkillAt }) {
  return (
    <>
      {item.from !== "own" && <Tag title={item.path}>{ROOT_NAMES[item.from]}</Tag>}
      {item.state !== "managed" && <Tag title={item.copy?.reason} tone={item.state === "unmanaged" ? "amber" : "mute"}>{placeText(item)}</Tag>}
    </>
  );
}

/** 工具里实际装了什么，包括不是由资源库安装的；自定义工具另有人工验收。 */
export function ToolDetail({ agent, access, harness, unlisted, mcp, preset, onClose, onEdit }: {
  agent: AgentProfile;
  access: ReturnType<typeof mcpAccess>;
  harness?: InstallHarness;
  /** 没有登记到插件清单里的名称。 */
  unlisted: Set<string>;
  mcp: string[];
  preset?: HarnessPreset;
  onClose: () => void;
  onEdit: () => void;
}) {
  const { wb, openSkill } = useShell();
  const inLibrary = new Set(wb.data.library?.skills.map((skill) => skill.name));
  const installed = skillsIn(wb.data.installs, harness);
  const skillNames = installed.map((item) => item.skill);
  const others = harness?.readRoots.filter((root) => root.path !== agent.skillsPath) ?? [];
  const places = mcpPlaces(agent, preset);
  const placeLines = places
    .map((place) => `${place.target === targetOf(agent) ? "" : `${place.name.slice(agent.name.length).trim()}：`}${place.path ?? "这个系统上没有固定位置"}${!place.writable && place.reason ? `（${place.reason}）` : ""}`)
    .join("\n");
  const facts = [
    ["技能目录", agent.skillsPath],
    ["还会读取", others.map((root) => `${root.path}（${ROOT_NAMES[root.kind]}）`).join("\n")],
    ["新安装写到", harness?.installStrategy === "shared" ? harness.installRoot : undefined],
    ["MCP 配置", placeLines || preset?.mcp.reason || undefined],
    ["插件包", adapterText(agent, "pluginRoot")],
    ["插件清单", adapterText(agent, "manifestPath")],
    ["标签", names(agent.userTags)],
  ].filter(([, value]) => value);
  return (
    <Dialog
      drawer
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
      <dl className="sm-facts">{facts.map(([label, value]) => <div key={label}><dt>{label}</dt><dd className="sm-brk sm-lines">{value}</dd></div>)}</dl>
      {installed.length === 0 && <p className="sm-t3">这里还没有 Skill。</p>}
      <ul className="sm-targets sm-two-col">
        {installed.map((item) => (
          <li data-at={item.skill} key={item.path} title={item.path}>
            <Monogram name={item.skill} size={26} />
            {inLibrary.has(item.skill)
              ? <button className="sm-link sm-grow sm-cut" onClick={() => { onClose(); openSkill(item.skill); }} type="button">{item.skill}</button>
              : <span className="sm-grow sm-cut">{item.skill}</span>}
            {unlisted.has(item.skill) && <Tag tone="amber">未登记到插件清单</Tag>}
            <SkillTags item={item} />
            {item.record && <span className="sm-t3 sm-num">v{item.record.version}</span>}
          </li>
        ))}
      </ul>
      {mcp.length > 0 && <p className="sm-t2 sm-brk">由资源库写入的 MCP：{names(mcp)}</p>}
      {agent.type === "custom" && <ToolAcceptance agent={agent} skills={skillNames} />}
    </Dialog>
  );
}
