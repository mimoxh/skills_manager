import type { ResolvedTheme } from "../../hooks/useTheme";
import type { ThemeOption } from "../../lib/themes";

export function ThemeSwatch({ option, theme }: { option: ThemeOption; theme: ResolvedTheme }) {
  return (
    <span className="theme-swatch" aria-hidden="true">
      {option.swatch[theme].map((color, index) => <i key={index} style={{ background: color }} />)}
    </span>
  );
}
