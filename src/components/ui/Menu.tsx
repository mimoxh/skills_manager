import { useEffect, useRef, useState } from "react";

export interface MenuEntry {
  label: string;
  hint?: string;
  onSelect: () => void;
}

/** 按钮加下拉菜单：点外面或按 Esc 关闭，关闭后焦点回到按钮。 */
export function Menu({ label, entries, primary = false, disabled = false }: {
  label: string;
  entries: MenuEntry[];
  primary?: boolean;
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    rootRef.current?.querySelector<HTMLButtonElement>("[role=menuitem]")?.focus({ preventScroll: true });
    const onPointerDown = (event: PointerEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setOpen(false);
        triggerRef.current?.focus();
        return;
      }
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
      const items = [...(rootRef.current?.querySelectorAll<HTMLButtonElement>("[role=menuitem]") ?? [])];
      const step = event.key === "ArrowDown" ? 1 : -1;
      const index = items.indexOf(document.activeElement as HTMLButtonElement);
      items[(index + step + items.length) % items.length]?.focus();
      event.preventDefault();
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  return (
    <div className="menu-anchor" ref={rootRef}>
      <button
        aria-expanded={open}
        aria-haspopup="menu"
        className={`btn btn-sm ${primary ? "btn-primary" : "btn-secondary"}`}
        disabled={disabled}
        onClick={() => setOpen((current) => !current)}
        ref={triggerRef}
        type="button"
      >
        {label}
      </button>
      {open && (
        <div className="menu" role="menu">
          {entries.map((entry) => (
            <button
              key={entry.label}
              onClick={() => {
                setOpen(false);
                entry.onSelect();
              }}
              role="menuitem"
              type="button"
            >
              {entry.label}
              {entry.hint && <small>{entry.hint}</small>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
