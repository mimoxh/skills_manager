/** 外观：明暗三种模式与四个主色，保存在本机。颜色本身在 styles/tokens.css。 */
export type ThemeMode = "light" | "dark" | "system";
export type ResolvedTheme = "light" | "dark";
export type Hue = "indigo" | "blue" | "pine" | "ink";

export const THEME_KEY = "skills-manager.theme";
export const HUE_KEY = "skills-manager.palette";

export const THEME_MODES: { value: ThemeMode; label: string }[] = [
  { value: "light", label: "浅色" },
  { value: "dark", label: "深色" },
  { value: "system", label: "跟随系统" },
];

export const HUES: { value: Hue; label: string }[] = [
  { value: "indigo", label: "靛蓝" },
  { value: "blue", label: "海蓝" },
  { value: "pine", label: "松绿" },
  { value: "ink", label: "石墨" },
];

/** 没选过时用浅色；旧版存下的三种模式原样沿用。 */
export function themeModeFrom(stored: string | null): ThemeMode {
  return THEME_MODES.find((mode) => mode.value === stored)?.value ?? "light";
}

/** 旧版的八套配色已经取消，按最接近的主色对应过来。 */
const RETIRED: Record<string, Hue> = { modern: "blue", "m3-teal": "pine", "m3-lime": "pine" };

export function hueFrom(stored: string | null): Hue {
  return HUES.find((hue) => hue.value === stored)?.value ?? RETIRED[stored ?? ""] ?? "indigo";
}

export function resolveTheme(mode: ThemeMode, systemDark: boolean): ResolvedTheme {
  return mode === "system" ? (systemDark ? "dark" : "light") : mode;
}
