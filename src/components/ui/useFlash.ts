import { useEffect, useRef } from "react";
import { useShell } from "../../shell";

/** 从别处跳过来时，把对应的卡片滚到眼前并闪一下。 */
export function useFlash(id: string) {
  const { flash } = useShell();
  const ref = useRef<HTMLElement>(null);
  const on = flash?.id === id;
  useEffect(() => {
    if (on) ref.current?.scrollIntoView({ block: "center" });
  }, [on, flash]);
  return { ref, className: on ? "sm-flash" : undefined };
}
