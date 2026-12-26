import { useMemo, useState } from "react";
import { Cable, GitBranch, Inbox, Layers, Moon, Plus, RefreshCw, Search, Sun, Tags, type LucideIcon } from "lucide-react";
import { isReadonlyTool } from "../../lib/agentType";
import { names, targetOf } from "../../lib/text";
import { pendingRequests } from "../../lib/todos";
import { useShell } from "../../shell";
import { TRANSPORTS } from "../mcp/transport";
import { Empty, Icon } from "../ui/kit";
import { Layer } from "../ui/Layer";
import { toolIcon } from "../ui/toolIcon";
import { VIEWS } from "./Sidebar";

interface Command {
  icon: LucideIcon;
  label: string;
  hint: string;
  words?: string;
  run: () => void;
}

/** 只放跳转和没有风险的操作；批准、移除和删除要到原处点。 */
export function CommandPalette({ onClose }: { onClose: () => void }) {
  const shell = useShell();
  const { wb, state, theme } = shell;
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);

  const commands = useMemo<Command[]>(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const hit = (command: Command) => words.every((word) => `${command.label} ${command.hint} ${command.words ?? ""}`.toLowerCase().includes(word));
    const dark = theme.resolved === "dark";
    const fixed: Command[] = [
      ...VIEWS.map((view): Command => ({ icon: view.icon, label: view.label, hint: "页面", run: () => shell.go(view.id) })),
      { icon: Inbox, label: "变更中心", hint: "待批准、变更、冲突", run: () => shell.openDrawer(pendingRequests(wb.data).length ? "approve" : "change") },
      { icon: Plus, label: "导入 Skill", hint: "文件夹、ZIP、Git", run: () => shell.openTask("import") },
      { icon: GitBranch, label: "检查上游更新", hint: "Skills", run: () => shell.openTask("upstream") },
      ...(wb.data.sync?.configured ? [{ icon: RefreshCw, label: "立即同步", hint: "所有设备", run: () => void shell.sync.run() }] : []),
      { icon: Cable, label: "添加 MCP 服务", hint: "粘贴 JSON", run: () => shell.go("mcp", "add") },
      { icon: Tags, label: "管理分类", hint: "Skills", run: shell.manageCategories },
      { icon: dark ? Sun : Moon, label: dark ? "切换到浅色" : "切换到深色", hint: "外观", run: () => theme.setMode(dark ? "light" : "dark") },
    ];
    if (!words.length) return fixed;
    return [
      ...(wb.data.library?.skills ?? []).map((skill): Command => ({
        icon: Layers,
        label: skill.name,
        hint: names(skill.categories.map((category) => category.name)) || "待分类",
        words: skill.description ?? "",
        run: () => shell.openSkill(skill.name),
      })).filter(hit).slice(0, 8),
      ...state.agents.filter((agent) => agent.type !== "universal" && !isReadonlyTool(agent.type)).map((agent): Command => ({
        icon: toolIcon(targetOf(agent)), label: agent.name, hint: "工具", words: agent.userTags.join(" "), run: () => shell.go("agents", agent.id),
      })).filter(hit),
      ...(wb.data.mcpServers ?? []).map((server): Command => ({
        icon: TRANSPORTS[server.transport].icon, label: server.name, hint: "MCP 服务", run: () => shell.go("mcp", server.name),
      })).filter(hit),
      ...fixed.filter(hit),
    ];
  }, [query, shell, state.agents, theme, wb.data]);
  const now = Math.min(active, Math.max(0, commands.length - 1));

  function run(command: Command | undefined) {
    if (!command) return;
    onClose();
    command.run();
  }

  return (
    <Layer onClose={onClose}>
      <section aria-label="搜索或执行命令" aria-modal="true" className="sm-palette" role="dialog">
        <label>
          <Icon icon={Search} size={18} />
          <input
            aria-activedescendant={commands.length ? `sm-found-${now}` : undefined}
            aria-controls="sm-found"
            aria-expanded="true"
            aria-label="搜索"
            autoComplete="off"
            onChange={(event) => {
              setQuery(event.target.value);
              setActive(0);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                event.preventDefault();
                run(commands[now]);
              }
              const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
              if (!step || !commands.length) return;
              event.preventDefault();
              const next = (now + step + commands.length) % commands.length;
              setActive(next);
              document.getElementById(`sm-found-${next}`)?.scrollIntoView({ block: "nearest" });
            }}
            placeholder="搜索 Skill、工具、MCP，或执行命令"
            role="combobox"
            spellCheck={false}
            value={query}
          />
          <kbd className="sm-kbd">Esc</kbd>
        </label>
        <ul aria-label="结果" id="sm-found" role="listbox">
          {commands.map((command, index) => (
            <li aria-selected={index === now} id={`sm-found-${index}`} key={`${command.hint}/${command.label}`} role="option">
              <button onClick={() => run(command)} onMouseMove={() => index !== now && setActive(index)} tabIndex={-1} type="button">
                <Icon icon={command.icon} size={17} />
                <span className="sm-grow sm-cut">{command.label}</span>
                <span className="sm-t3 sm-cut">{command.hint}</span>
              </button>
            </li>
          ))}
        </ul>
        {!commands.length && <Empty icon={Search} title="没有找到">换个词试试，名称和简介都会搜。</Empty>}
      </section>
    </Layer>
  );
}
