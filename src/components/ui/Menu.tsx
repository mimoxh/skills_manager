import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Ellipsis, type LucideIcon } from "lucide-react";
import { cx } from "../../lib/utils";
import { Count, Icon } from "./kit";

export interface MenuItem {
  icon: LucideIcon;
  label: string;
  danger?: boolean;
  disabled?: boolean;
  title?: string;
  count?: number;
  onSelect: () => void;
}

/** 图标按钮加下拉菜单：点外面或按 Esc 关闭，关闭后焦点回到按钮；靠近底部时向上展开。 */
export function Menu({ label = "更多操作", icon = Ellipsis, items, disabled }: {
  label?: string;
  icon?: LucideIcon;
  items: (MenuItem | false | null | undefined)[];
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [up, setUp] = useState(false);
  const rootRef = useRef<HTMLSpanElement>(null);
  const menuRef = useRef<HTMLSpanElement>(null);
  const shown = items.filter((item): item is MenuItem => Boolean(item));

  useLayoutEffect(() => {
    if (!open || !menuRef.current) return;
    const frame = menuRef.current.closest(".sm-page, .sm-detail, .sm-sheet, .sm-drawer")?.getBoundingClientRect();
    const trigger = rootRef.current!.getBoundingClientRect();
    const height = menuRef.current.offsetHeight + 14;
    setUp(Boolean(frame) && trigger.bottom + height > frame!.bottom && trigger.top - height > frame!.top);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    menuRef.current?.querySelector<HTMLButtonElement>("[role=menuitem]:not(:disabled)")?.focus({ preventScroll: true });
    const onPointerDown = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [open]);

  return (
    <span
      className="sm-pop"
      onKeyDown={(event) => {
        if (!open) return;
        if (event.key === "Escape") {
          event.preventDefault();
          setOpen(false);
          rootRef.current?.querySelector("button")?.focus();
        }
        const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
        if (!step) return;
        event.preventDefault();
        const buttons = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>("[role=menuitem]:not(:disabled)") ?? [])];
        const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[(at + step + buttons.length) % buttons.length]?.focus();
      }}
      ref={rootRef}
    >
      <button
        aria-expanded={open}
        aria-haspopup="menu"
        aria-label={label}
        className="sm-ico"
        disabled={disabled}
        onClick={() => setOpen((current) => !current)}
        title={label}
        type="button"
      >
        <Icon icon={icon} />
      </button>
      {open && (
        <span className="sm-menu" data-live={up ? "up" : "down"} ref={menuRef} role="menu">
          {shown.map((item) => (
            <button
              className={cx(item.danger && "sm-danger")}
              disabled={item.disabled}
              key={item.label}
              onClick={() => {
                setOpen(false);
                // 先把焦点还给按钮，接着打开的对话框关闭后才回得来。
                rootRef.current?.querySelector("button")?.focus();
                item.onSelect();
              }}
              role="menuitem"
              title={item.title}
              type="button"
            >
              <Icon icon={item.icon} size={15} />
              <span>{item.label}</span>
              {item.count ? <Count value={item.count} /> : null}
            </button>
          ))}
        </span>
      )}
    </span>
  );
}
