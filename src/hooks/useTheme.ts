import { useEffect, useState } from "react";
import {
  BACKGROUND_KEY, HUE_KEY, RAIL_KEY, THEME_KEY, backgroundFrom, hueFrom, railFrom, resolveTheme, themeModeFrom,
  type Background, type Hue, type Rail, type ThemeMode,
} from "../lib/appearance";

const DARK_QUERY = "(prefers-color-scheme: dark)";

export function useTheme() {
  const [mode, setModeState] = useState<ThemeMode>(() => themeModeFrom(window.localStorage.getItem(THEME_KEY)));
  const [hue, setHueState] = useState<Hue>(() => hueFrom(window.localStorage.getItem(HUE_KEY)));
  const [background, setBackgroundState] = useState(() => backgroundFrom(window.localStorage.getItem(BACKGROUND_KEY)));
  const [rail, setRailState] = useState(() => railFrom(window.localStorage.getItem(RAIL_KEY)));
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
    background,
    rail,
    setBackground(next: Background) {
      setBackgroundState(next);
      window.localStorage.setItem(BACKGROUND_KEY, next);
    },
    setRail(next: Rail) {
      setRailState(next);
      window.localStorage.setItem(RAIL_KEY, next);
    },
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
