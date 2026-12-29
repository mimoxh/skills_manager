/** 外观：明暗、主色、背景和左侧栏，保存在本机。颜色本身在 styles/tokens.css。 */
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

export const BACKGROUND_KEY = "skills-manager.background";
export const RAIL_KEY = "skills-manager.rail";

export const BACKGROUNDS = [
  { value: "solid", label: "纯色" },
  { value: "gradient", label: "柔和渐变" },
  { value: "wallpaper", label: "内置壁纸" },
] as const;
export const RAILS = [
  { value: "expanded", label: "展开" },
  { value: "compact", label: "紧凑" },
] as const;

export type Background = typeof BACKGROUNDS[number]["value"];
export type Rail = typeof RAILS[number]["value"];

export const backgroundFrom = (stored: string | null): Background =>
  BACKGROUNDS.find(({ value }) => value === stored)?.value ?? "solid";

export const railFrom = (stored: string | null): Rail =>
  RAILS.find(({ value }) => value === stored)?.value ?? "expanded";
