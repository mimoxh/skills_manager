import { useEffect, useMemo, useState } from "react";
import { Plug, Plus } from "lucide-react";
import { isReadonlyTool } from "../../lib/agentType";
import { mcpAccess, mcpPlaces, names } from "../../lib/text";
import { useShell } from "../../shell";
import { Button, Empty } from "../ui/kit";
import { ImportServers, PasteServers } from "./McpDialogs";
import { McpCard, type McpTarget } from "./McpCard";

/** 两列卡片。开关只进变更中心；确认后才改配置文件。 */
export function McpView() {
  const { wb, state, flash, openDrawer, go } = useShell();
  const [dialog, setDialog] = useState<"import" | "paste" | null>(null);
  const servers = wb.data.mcpServers;
  const presetOf = useMemo(() => new Map(state.presets.flatMap((preset) => preset.agentIds.map((id) => [id, preset] as const))), [state.presets]);

  // 命令面板的「添加 MCP 服务」。
  useEffect(() => {
    if (flash?.id === "add") setDialog("paste");
  }, [flash]);

  const agents = state.agents.filter((agent) => agent.type !== "universal" && !isReadonlyTool(agent.type));
  const access = (id: string) => mcpAccess(agents.find((agent) => agent.id === id)!, presetOf.get(id));
  // 每个可写位置一个目标：Qoder 的 IDE 与命令行版是两个，自定义工具算一个。
  const targets: McpTarget[] = agents.flatMap((agent) =>
    mcpPlaces(agent, presetOf.get(agent.id))
      .filter((place) => place.writable)
      .map((place) => ({
        target: place.target,
        name: place.name,
        problem: presetOf.get(agent.id)?.status === "unreadable" ? "读取失败" : undefined,
      })),
  );
  const readonly = agents.filter((agent) => access(agent.id) === "readonly").map((agent) => agent.name);
  const yaml = agents.filter((agent) => ["dsh", "hermes"].includes(agent.type) && access(agent.id) === "readonly");
  const unverified = agents.filter((agent) => access(agent.id) === "unverified").map((agent) => agent.name);
  const unfilled = (servers ?? []).filter((server) => !server.writable).length;
  const dirty = Object.keys(wb.intents.mcp).length;
  const sub = [
    unfilled && `${unfilled} 个还差密钥或本机路径。`,
    readonly.length && `${names(readonly)} 的 MCP 只能导入，不能写入。`,
    unverified.length && `${names(unverified)} 的 MCP 配置位置还没核实，先不写入。`,
    !targets.length && servers?.length && "本机没有能写入 MCP 的工具，先到 Harness 页添加。",
  ].filter(Boolean).join("");

  return (
    <>
      <div className="sm-page">
        <div className="sm-top">
          <div className="sm-grow">
            <h1 className="sm-title">{servers ? `${servers.length} 个 MCP 服务` : "MCP 服务"}</h1>
            {yaml.length > 0 && <p className="sm-t3">{names(yaml.map((agent) => agent.name))} · YAML 只读</p>}
            <p className="sm-t2">{sub || "先放进资源库，再选要写入哪些工具。"}</p>
          </div>
          <Button onClick={() => setDialog("import")}>从工具导入</Button>
          <Button icon={Plus} kind="main" onClick={() => setDialog("paste")}>添加</Button>
        </div>
        {servers?.length === 0 && (
          <div className="sm-list">
            <Empty icon={Plug} title="还没有 MCP 服务">
              导入工具里已有的配置，或粘贴 JSON。导入不会改动任何工具。
              <div className="sm-empty-act"><Button kind="main" onClick={() => setDialog("import")}>从工具导入</Button><Button onClick={() => go("agents")}>查看工具</Button></div>
            </Empty>
          </div>
        )}
        <div className="sm-cards">{servers?.map((server) => <McpCard key={server.name} server={server} targets={targets} />)}</div>
        <p className="sm-t3 sm-gap-top">密钥只存在本机的系统钥匙串，本机路径只留在这台电脑；资源库里只有占位，同步时也不带走。</p>
      </div>
      {dirty > 0 && (
        <div className="sm-dock">
          <span className="sm-grow">改了 {dirty} 处写入目标，确认后才会写进配置文件</span>
          <Button kind="bare" onClick={() => wb.want((intents) => ({ ...intents, mcp: {} }))}>放弃</Button>
          <Button disabled={wb.planning} kind="main" onClick={() => openDrawer("change")}>{wb.planning ? "正在比对…" : "预览更改"}</Button>
        </div>
      )}
      {dialog === "import" && <ImportServers onClose={() => setDialog(null)} />}
      {dialog === "paste" && <PasteServers onClose={() => setDialog(null)} />}
    </>
  );
}
