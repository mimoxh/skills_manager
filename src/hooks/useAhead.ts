import { useState } from "react";

/**
 * 后端已经写好、界面还没重新读到的这一小会儿，先按改好的显示；
 * `source` 一换（读到新的了）就以它为准。
 */
export function useAhead<T>(source: T): [T, (update: (shown: T) => T) => void] {
  const [ahead, setAhead] = useState<{ source: T; shown: T } | null>(null);
  const show = (update: (shown: T) => T) =>
    setAhead((now) => ({ source, shown: update(now?.source === source ? now.shown : source) }));
  return [ahead?.source === source ? ahead.shown : source, show];
}
