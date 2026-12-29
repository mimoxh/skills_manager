import { useEffect, useState, type MouseEvent, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Copy, Minus, PanelLeftClose, PanelLeftOpen, Square, X } from "lucide-react";
import { hasTauriRuntime, IS_MAC } from "../../lib/env";
import { cx } from "../../lib/utils";
import { IconButton } from "../ui/kit";

const appWindow = () => (hasTauriRuntime() ? getCurrentWindow() : null);

const onControl = (event: MouseEvent) => (event.target as Element).closest("button, input, a") !== null;

/** 窗口没有系统边框：空白处按住拖动，双击最大化。 */
export const dragHandlers = {
  onMouseDown(event: MouseEvent) {
    if (event.button === 0 && event.detail === 1 && !onControl(event)) void appWindow()?.startDragging();
  },
  onDoubleClick(event: MouseEvent) {
    if (!onControl(event)) void appWindow()?.toggleMaximize();
  },
};

export function WindowControls() {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const win = appWindow();
    if (!win) return;
    const update = () => void win.isMaximized().then(setMaximized).catch(() => undefined);
    update();
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, []);

  return (
    <div className="sm-win">
      <IconButton icon={Minus} label="最小化" onClick={() => void appWindow()?.minimize()} />
      <IconButton icon={maximized ? Copy : Square} label={maximized ? "还原" : "最大化"} onClick={() => void appWindow()?.toggleMaximize()} size={maximized ? 14 : 15} />
      <IconButton className="sm-win-close" icon={X} label="关闭" onClick={() => void appWindow()?.close()} />
    </div>
  );
}

export function RailToggle({ expanded, onToggle }: { expanded: boolean; onToggle: () => void }) {
  const label = expanded ? "收起左侧栏" : "展开左侧栏";
  return (
    <IconButton
      aria-expanded={expanded}
      icon={expanded ? PanelLeftClose : PanelLeftOpen}
      label={label}
      onClick={onToggle}
      title={`${label} (${IS_MAC ? "⌘B" : "Ctrl+B"})`}
    />
  );
}

export function TopBar({ title, className, children }: { title: ReactNode; className?: string; children?: ReactNode }) {
  const desktop = hasTauriRuntime();
  return (
    <div className={cx("sm-bar", desktop && IS_MAC && "sm-bar-mac", className)} {...dragHandlers}>
      {typeof title === "string" ? <strong>{title}</strong> : title}
      <span className="sm-grow" />
      {children}
      {desktop && !IS_MAC && <WindowControls />}
    </div>
  );
}
