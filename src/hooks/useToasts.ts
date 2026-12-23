import { useCallback, useRef, useState } from "react";

export interface ToastItem {
  id: number;
  text: string;
  bad: boolean;
  action?: { label: string; run: () => void };
}

export type ShowToast = (text: string, options?: { bad?: boolean; action?: ToastItem["action"] }) => void;

/** 底部提示：最多三条，出错的多停一会儿。 */
export function useToasts() {
  const nextId = useRef(0);
  const [toasts, setToasts] = useState<ToastItem[]>([]);

  const dismiss = useCallback((id: number) => setToasts((current) => current.filter((item) => item.id !== id)), []);
  const show = useCallback<ShowToast>((text, options = {}) => {
    const id = ++nextId.current;
    setToasts((current) => [...current.slice(-2), { id, text, bad: options.bad ?? false, action: options.action }]);
    window.setTimeout(() => dismiss(id), options.bad ? 8000 : 4200);
  }, [dismiss]);

  return { toasts, show, dismiss };
}
