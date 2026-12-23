import { CircleCheck, TriangleAlert, X } from "lucide-react";
import type { ToastItem } from "../../hooks/useToasts";
import { Icon } from "./kit";

export function Toasts({ toasts, onDismiss }: { toasts: ToastItem[]; onDismiss: (id: number) => void }) {
  return (
    <div aria-live="polite" className="sm-toasts" role="status">
      {toasts.map((toast) => (
        <div className="sm-toast" key={toast.id}>
          <Icon icon={toast.bad ? TriangleAlert : CircleCheck} size={17} />
          <span className="sm-brk">{toast.text}</span>
          {toast.action && (
            <button
              onClick={() => {
                onDismiss(toast.id);
                toast.action!.run();
              }}
              type="button"
            >
              {toast.action.label}
            </button>
          )}
          <button aria-label="关闭提示" onClick={() => onDismiss(toast.id)} type="button"><Icon icon={X} size={13} /></button>
        </div>
      ))}
    </div>
  );
}
