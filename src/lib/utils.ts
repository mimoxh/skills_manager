export function cx(...names: (string | false | null | undefined)[]): string {
  return names.filter(Boolean).join(" ");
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

/** 系统的选择窗口；浏览器预览里没有，返回空。 */
export async function pickPath(options: { directory?: boolean; filters?: { name: string; extensions: string[] }[] }): Promise<string | null> {
  if (!("__TAURI_INTERNALS__" in window)) return null;
  const { open } = await import("@tauri-apps/plugin-dialog");
  const selected = await open({ directory: options.directory ?? false, multiple: false, filters: options.filters });
  return typeof selected === "string" ? selected : null;
}
