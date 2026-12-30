import { Boxes, Cloud, CloudOff, LayoutDashboard, Layers, PanelLeftClose, PanelLeftOpen, Plug, RefreshCw, Search, Settings2, type LucideIcon } from "lucide-react";
import { railToggle, toggledRail, type Rail } from "../../lib/appearance";
import { hasTauriRuntime, IS_MAC } from "../../lib/env";
import { syncSummary, waitingCount } from "../../lib/todos";
import { cx } from "../../lib/utils";
import { useShell, type View } from "../../shell";
import { TASK_LINKS } from "../skills/taskLinks";
import { Count, Icon, IconButton } from "../ui/kit";

export const VIEWS: { id: View; label: string; icon: LucideIcon }[] = [
  { id: "workbench", label: "工作台", icon: LayoutDashboard },
  { id: "skills", label: "Skills", icon: Layers },
  { id: "mcp", label: "MCP", icon: Plug },
  { id: "agents", label: "Harness", icon: Boxes },
  { id: "settings", label: "设置", icon: Settings2 },
];

/** 快捷键提示按系统写。 */
export const PALETTE_KEYS = IS_MAC ? "⌘ K" : "Ctrl K";

function Mark() {
  return (
    <svg aria-hidden="true" height="24" viewBox="0 0 24 24" width="24">
      <path d="M12 2 20.6 7v10L12 22l-8.6-5V7Z" fill="var(--sm-b)" />
      <path d="M12 2 20.6 7 12 12 3.4 7Z" fill="#fff" fillOpacity=".34" />
      <path d="M12 12v10l-8.6-5V7Z" fill="#000" fillOpacity=".16" />
    </svg>
  );
}

export function Brand() {
  if (IS_MAC && hasTauriRuntime()) return null;
  return <div className="sm-brand"><Mark /><span>Skills Manager</span></div>;
}

export function RailToggle({ rail, onToggle }: { rail: Rail; onToggle: () => void }) {
  const { expanded, label, title } = railToggle(rail, IS_MAC);
  return (
    <IconButton
      aria-expanded={expanded}
      icon={expanded ? PanelLeftClose : PanelLeftOpen}
      label={label}
      onClick={onToggle}
      title={title}
    />
  );
}

export function SearchButton({ onSearch }: { onSearch: () => void }) {
  return (
    <button aria-label="搜索或执行命令" className="sm-find" onClick={onSearch} type="button">
      <Icon icon={Search} size={15} />
      <span className="sm-grow">搜索或执行命令</span>
      <kbd className="sm-kbd">{PALETTE_KEYS}</kbd>
    </button>
  );
}

export function Sidebar() {
  const { wb, view, go, sync, theme, openTask } = useShell();
  const compact = theme.rail === "compact";
  const total = waitingCount(wb.data);
  const status = syncSummary(wb.data, wb.loading);
  const configured = wb.data.sync?.configured ?? false;

  return (
    <div className="sm-side">
      <div className="sm-rail">
        <RailToggle onToggle={() => theme.setRail(toggledRail(theme.rail))} rail={theme.rail} />
      </div>
      <nav aria-label="主导航" className="sm-nav">
        {VIEWS.map((item) => (
          <div className="sm-nav-item" key={item.id}>
            <button
              aria-current={view === item.id ? "page" : undefined}
              aria-label={compact ? item.label : undefined}
              className={cx(view === item.id && "sm-on")}
              data-view={item.id}
              onClick={() => go(item.id)}
              title={item.label}
              type="button"
            >
              <Icon icon={item.icon} size={17} />
              <span className="sm-grow">{item.label}</span>
              {item.id === "workbench" && total > 0 && <Count value={total} />}
            </button>
            {item.id === "agents" && !compact && view === "skills" && (
              <div className="sm-shortcuts">
                <span className="sm-t3">资源库</span>
                {TASK_LINKS.map(({ task, icon, label }) => (
                  <button key={task} onClick={() => openTask(task)} type="button">
                    <Icon icon={icon} /><span>{label}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        ))}
      </nav>
      <div className="sm-sync" title={status.label}>
        <Icon className={status.tone === "red" ? "sm-t-red" : undefined} icon={configured ? Cloud : CloudOff} size={17} />
        <span className="sm-grow" title={`${status.label} ${status.detail}`}>
          <strong className="sm-cut">{sync.busy ? "正在同步" : status.label}</strong>
          <span className="sm-cut sm-sync-detail">{sync.busy ? "上传和下载改动…" : status.detail}</span>
        </span>
        {configured
          ? <IconButton disabled={sync.busy} icon={RefreshCw} label="立即同步" onClick={() => void sync.run()} spin={sync.busy} />
          : <IconButton icon={Settings2} label="配置同步" onClick={() => go("settings", "sync")} />}
      </div>
    </div>
  );
}
