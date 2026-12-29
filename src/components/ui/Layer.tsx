import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { TriangleAlert, X, type LucideIcon } from "lucide-react";
import { cx } from "../../lib/utils";
import { Button, IconButton, Tile } from "./kit";

/**
 * 盖在页面上的一层：对话框、抽屉和命令面板。
 * 打开后焦点进这一层，下面的内容不能点也不会被读屏念到；Esc 只关最上面一层，关闭后焦点回到原处。
 */
const stack: HTMLElement[] = [];

function syncInert() {
  const top = stack[stack.length - 1];
  for (const element of document.querySelectorAll<HTMLElement>(".sm-app > *")) {
    element.inert = Boolean(top) && element !== top && !element.classList.contains("sm-toasts");
  }
}

export function Layer({ soft, onClose, children }: { soft?: boolean; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const close = useRef(onClose);
  close.current = onClose;

  useEffect(() => {
    const layer = ref.current!;
    const before = document.activeElement as HTMLElement | null;
    stack.push(layer);
    syncInert();
    if (!layer.contains(document.activeElement)) {
      // 指定了就用指定的，其次是第一个输入框，再次是底部按钮。
      const wanted = ["[data-autofocus]", "input, textarea", "footer button", "button"];
      const first = wanted.map((selector) => layer.querySelector<HTMLElement>(selector)).find(Boolean);
      (first ?? layer).focus({ preventScroll: true });
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented && stack[stack.length - 1] === layer) {
        event.preventDefault();
        close.current();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      stack.splice(stack.indexOf(layer), 1);
      syncInert();
      if (before?.isConnected) before.focus({ preventScroll: true });
    };
  }, []);

  return createPortal(
    <div
      className={cx("sm-veil", soft && "sm-veil-soft")}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close.current();
      }}
      ref={ref}
      tabIndex={-1}
    >
      {children}
    </div>,
    document.querySelector(".sm-app") ?? document.body,
  );
}

export function Dialog({ icon, tone, title, sub, wide, drawer, footer, onClose, children }: {
  icon: LucideIcon;
  tone?: "amber" | "red";
  title: string;
  sub?: ReactNode;
  wide?: boolean;
  drawer?: boolean;
  footer: ReactNode;
  onClose: () => void;
  children?: ReactNode;
}) {
  return (
    <Layer onClose={onClose} soft={drawer}>
      <section aria-label={title} aria-modal="true" className={cx("sm-dialog", wide && "sm-wide", drawer && "sm-inspector")} role="dialog">
        <header>
          <Tile icon={icon} large tone={tone} />
          <div className="sm-grow">
            <h2 className="sm-brk">{title}</h2>
            {sub && <p className="sm-t2 sm-brk">{sub}</p>}
          </div>
          <IconButton icon={X} label="关闭" onClick={onClose} />
        </header>
        <div>{children}</div>
        <footer>{footer}</footer>
      </section>
    </Layer>
  );
}

/** 删除、移除和不可恢复的操作：红色按钮，写清会发生什么，默认焦点在「取消」。 */
export function DangerDialog({ icon = TriangleAlert, title, confirmLabel, busy, onClose, onConfirm, children }: {
  icon?: LucideIcon;
  title: string;
  confirmLabel: string;
  busy?: boolean;
  onClose: () => void;
  onConfirm: () => void;
  children?: ReactNode;
}) {
  return (
    <Dialog
      footer={
        <>
          <Button data-autofocus="" disabled={busy} onClick={onClose}>取消</Button>
          <Button disabled={busy} kind="red" onClick={onConfirm}>{busy ? "处理中…" : confirmLabel}</Button>
        </>
      }
      icon={icon}
      onClose={busy ? () => undefined : onClose}
      title={title}
      tone="red"
    >
      {children}
    </Dialog>
  );
}
