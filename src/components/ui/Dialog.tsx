import { useEffect, useRef, type ReactNode } from "react";

/**
 * 通用对话框容器：固定遮罩 + 居中面板。
 * 收敛各视图重复的 overlay/panel 内联样式（M-F9）。
 * - 点击遮罩关闭（面板内 stopPropagation）
 * - `large` 用于大对话框（双阴影 + 限高 + 纵向布局），否则为紧凑确认框（单阴影）
 */
export function Dialog({
  maxWidth = 420,
  zIndex = 50,
  dark = false,
  large = false,
  fillHeight = false,
  label,
  onClose,
  children,
}: {
  maxWidth?: number;
  zIndex?: number;
  /** 更深的遮罩（确认框用 rgba(0,0,0,0.36)） */
  dark?: boolean;
  /** 大对话框：双阴影 + maxHeight 88vh + flex 纵向布局 */
  large?: boolean;
  /** 大对话框固定占满 88vh（与 maxHeight 同时生效），用于内容必然超高的弹窗 */
  fillHeight?: boolean;
  /** 读屏软件念出的对话框名称 */
  label?: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const panelRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  // 打开后焦点进对话框，Esc 关闭最上面的一层，关闭后焦点回到原处。
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    panelRef.current?.focus({ preventScroll: true });
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      const layers = document.querySelectorAll("[role=dialog]");
      if (layers[layers.length - 1] === panelRef.current) closeRef.current();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      before?.focus({ preventScroll: true });
    };
  }, []);

  const panel: React.CSSProperties = large
    ? {
        height: fillHeight ? "88vh" : undefined,
        maxHeight: "88vh",
        width: "100%",
        maxWidth,
        display: "flex",
        flexDirection: "column",
        overflow: "hidden",
        borderRadius: "var(--dialog-radius, var(--radius-lg))",
        border: "var(--dialog-border, 1px solid var(--border))",
        background: "var(--dialog-bg, var(--surface-raised))",
        boxShadow: "0 18px 55px rgba(0,0,0,0.14), 0 2px 8px rgba(0,0,0,0.06)",
      }
    : {
        width: "100%",
        maxWidth,
        borderRadius: "var(--dialog-radius, var(--radius-lg))",
        border: "var(--dialog-border, 1px solid var(--border))",
        background: "var(--dialog-bg, var(--surface-raised))",
        boxShadow: "0 18px 55px rgba(0,0,0,0.14)",
      };
  return (
    <div
      onClick={onClose}
      style={{
        position: "fixed",
        inset: 0,
        zIndex,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: dark ? "var(--scrim, rgba(0, 0, 0, 0.36))" : "var(--scrim, rgba(0, 0, 0, 0.28))",
        padding: 20,
      }}
    >
      <div
        aria-label={label}
        aria-modal="true"
        className="dialog-panel"
        onClick={(e) => e.stopPropagation()}
        ref={panelRef}
        role="dialog"
        style={panel}
        tabIndex={-1}
      >
        {children}
      </div>
    </div>
  );
}