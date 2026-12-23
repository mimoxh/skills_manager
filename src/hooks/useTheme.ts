import { useEffect, useState } from "react";
import { HUE_KEY, THEME_KEY, hueFrom, resolveTheme, themeModeFrom, type Hue, type ThemeMode } from "../lib/appearance";

const DARK_QUERY = "(prefers-color-scheme: dark)";

export function useTheme() {
  const [mode, setModeState] = useState<ThemeMode>(() => themeModeFrom(window.localStorage.getItem(THEME_KEY)));
  const [hue, setHueState] = useState<Hue>(() => hueFrom(window.localStorage.getItem(HUE_KEY)));
  const [systemDark, setSystemDark] = useState(() => window.matchMedia(DARK_QUERY).matches);

  useEffect(() => {
    const media = window.matchMedia(DARK_QUERY);
    const update = () => setSystemDark(media.matches);
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, []);

  return {
    mode,
    hue,
    resolved: resolveTheme(mode, systemDark),
    setMode(next: ThemeMode) {
      setModeState(next);
      window.localStorage.setItem(THEME_KEY, next);
    },
    setHue(next: Hue) {
      setHueState(next);
      window.localStorage.setItem(HUE_KEY, next);
    },
  };
}

export type Theme = ReturnType<typeof useTheme>;
