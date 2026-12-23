import { Boxes, Cloud, CloudOff, LayoutDashboard, Layers, Plug, RefreshCw, Search, Settings2, type LucideIcon } from "lucide-react";
import { syncSummary, waitingCount } from "../../lib/todos";
import { cx } from "../../lib/utils";
import { useShell, type CategoryFilter, type View } from "../../shell";
import { Count, Icon, IconButton } from "../ui/kit";
import { dragHandlers } from "./TopBar";

export const VIEWS: { id: View; label: string; icon: LucideIcon }[] = [
  { id: "workbench", label: "工作台", icon: LayoutDashboard },
  { id: "skills", label: "Skills", icon: Layers },
  { id: "mcp", label: "MCP", icon: Plug },
  { id: "agents", label: "Harness", icon: Boxes },
  { id: "settings", label: "设置", icon: Settings2 },
];

/** 快捷键提示按系统写。 */
export const PALETTE_KEYS = navigator.userAgent.includes("Macintosh") ? "⌘ K" : "Ctrl K";

function Mark() {
  return (
    <svg aria-hidden="true" height="24" viewBox="0 0 24 24" width="24">
      <path d="M12 2 20.6 7v10L12 22l-8.6-5V7Z" fill="var(--sm-b)" />
      <path d="M12 2 20.6 7 12 12 3.4 7Z" fill="#fff" fillOpacity=".34" />
      <path d="M12 12v10l-8.6-5V7Z" fill="#000" fillOpacity=".16" />
    </svg>
  );
}

function sameFilter(a: CategoryFilter, b: CategoryFilter) {
  return a.kind === b.kind && (a.kind !== "category" || (b.kind === "category" && a.name === b.name));
}

function Categories() {
  const { wb, skills, setSkills, manageCategories } = useShell();
  const listing = wb.data.categories;
  const rows: { label: string; count: number; filter: CategoryFilter }[] = [
    { label: "全部", count: listing?.skillCount ?? 0, filter: { kind: "all" } },
    ...(listing?.categories ?? []).map((category) => ({
      label: category.name,
      count: category.skillCount,
      filter: { kind: "category" as const, name: category.name },
    })),
    { label: "待分类", count: listing?.uncategorizedCount ?? 0, filter: { kind: "uncategorized" } },
  ];
  return (
    <div aria-label="分类" className="sm-sub" role="group">
      {rows.map((row) => (
        <button
          aria-pressed={!skills.task && sameFilter(row.filter, skills.filter)}
          key={`${row.filter.kind}/${row.label}`}
          onClick={() => setSkills({ filter: row.filter, task: null })}
          title={row.label}
          type="button"
        >
          <span className="sm-grow sm-cut">{row.label}</span>
          <span>{row.count}</span>
        </button>
      ))}
      <button onClick={manageCategories} type="button"><span className="sm-grow sm-t3">管理分类</span></button>
    </div>
  );
}

export function Sidebar({ onSearch }: { onSearch: () => void }) {
  const { wb, view, go, sync } = useShell();
  const total = waitingCount(wb.data);
  const status = syncSummary(wb.data, wb.loading);
  const configured = wb.data.sync?.configured ?? false;

  return (
    <div className="sm-side">
      <div className="sm-brand" {...dragHandlers}><Mark /><span>Skills Manager</span></div>
      <button aria-label="搜索或执行命令" className="sm-find" onClick={onSearch} type="button">
        <Icon icon={Search} size={15} />
        <span className="sm-grow">搜索</span>
        <kbd className="sm-kbd">{PALETTE_KEYS}</kbd>
      </button>
      <nav aria-label="主导航" className="sm-nav">
        {VIEWS.map((item) => (
          <div className="sm-nav-item" key={item.id}>
            <button aria-current={view === item.id ? "page" : undefined} className={cx(view === item.id && "sm-on")} data-view={item.id} onClick={() => go(item.id)} type="button">
              <Icon icon={item.icon} size={17} />
              <span className="sm-grow">{item.label}</span>
              {item.id === "workbench" && total > 0 && <Count value={total} />}
            </button>
            {item.id === "skills" && view === "skills" && <Categories />}
          </div>
        ))}
      </nav>
      <div className="sm-sync">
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
