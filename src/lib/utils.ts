import { type ClassValue, clsx } from "clsx";
import { twMerge } from "tailwind-merge";
import type { KeyboardEvent } from "react";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/** 让 role="button" 的可聚焦元素支持 Enter/空格 激活（键盘可达性） */
export function handleCardActivation(event: KeyboardEvent, onActivate: () => void) {
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    onActivate();
  }
}

/** 安装方式的显示名；认不出的原样给出。 */
export function methodText(method: string): string {
  const names: Record<string, string> = { symlink: "软链接", junction: "目录联接", copy: "复制" };
  return names[method] ?? method;
}

/** 界面固定用中文，时间也不跟随系统语言。 */
export function formatTime(value: string): string {
  return new Date(value).toLocaleString("zh-CN", { hour12: false });
}
