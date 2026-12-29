import { type ReactNode } from "react";
import { Cloud, Info, Plug, Sun, WandSparkles, type LucideIcon } from "lucide-react";
import { BACKGROUNDS, RAILS, HUES, THEME_MODES, type Hue, type ThemeMode } from "../../lib/appearance";
import { cx } from "../../lib/utils";
import { useShell } from "../../shell";
import { Tile } from "../ui/kit";
import { useFlash } from "../ui/useFlash";
import { AboutCard } from "./AboutCard";
import { AgentAccess } from "./AgentAccess";
import { AiCard } from "./AiCard";
import { LegacyCard } from "./LegacyCard";
import { SyncCard } from "./SyncCard";

export function SettingCard({ id, icon, title, extra, children }: { id: string; icon: LucideIcon; title: string; extra?: ReactNode; children: ReactNode }) {
  const { ref, className } = useFlash(id);
  return (
    <section aria-label={title} className={cx("sm-c sm-set", className)} data-setting={id} ref={ref}>
      <div className="sm-row"><Tile icon={icon} /><h2 className="sm-grow">{title}</h2>{extra}</div>
      {children}
    </section>
  );
}

export function SettingsView() {
  return (
    <div className="sm-page">
      <h1 className="sm-sr">设置</h1>
      <div className="sm-cols">
        <div>
          <SettingCard icon={Sun} id="look" title="外观"><Appearance /></SettingCard>
          <SettingCard icon={WandSparkles} id="ai" title="AI 分类"><AiCard /></SettingCard>
          <SettingCard icon={Info} id="about" title="关于与更新"><AboutCard /></SettingCard>
        </div>
        <div>
          <SettingCard icon={Cloud} id="sync" title="同步"><SyncCard /></SettingCard>
          <SettingCard icon={Plug} id="agent" title="接入 AI 工具"><AgentAccess /></SettingCard>
          <LegacyCard />
        </div>
      </div>
    </div>
  );
}

function Mini({ dark }: { dark?: boolean }) {
  return <span className={cx("sm-mini", dark && "sm-mini-dark")}><i /><b><u /><u /><u /></b></span>;
}

const PREVIEWS: Record<ThemeMode, ReactNode> = {
  light: <Mini />,
  dark: <Mini dark />,
  system: <span className="sm-mini-pair"><Mini /><Mini dark /></span>,
};

/** 单选组：方向键移动并选中。 */
function radioKeys<T extends string>(values: T[], value: T, onChange: (value: T) => void) {
  return (event: React.KeyboardEvent<HTMLElement>) => {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const next = (values.indexOf(value) + step + values.length) % values.length;
    onChange(values[next]);
    event.currentTarget.querySelectorAll<HTMLElement>("[role=radio]")[next]?.focus();
  };
}

function Options<T extends string>({ title, choices, current, change }: {
  title: string;
  choices: readonly { value: T; label: string }[];
  current: T;
  change: (value: T) => void;
}) {
  return (
    <div aria-label={title} className="sm-wrap sm-options" onKeyDown={radioKeys(choices.map((item) => item.value), current, change)} role="radiogroup">
      <span className="sm-t2">{title}</span>
      {choices.map(({ value, label }) => (
        <button aria-checked={current === value} key={value} onClick={() => change(value)} role="radio" tabIndex={current === value ? 0 : -1} type="button">
          <i data-swatch={value} />{label}
        </button>
      ))}
    </div>
  );
}

function Appearance() {
  const { theme } = useShell();
  return (
    <>
      <div aria-label="明暗" className="sm-looks" onKeyDown={radioKeys(THEME_MODES.map((mode) => mode.value), theme.mode, theme.setMode)} role="radiogroup">
        {THEME_MODES.map((mode) => (
          <button aria-checked={theme.mode === mode.value} data-mode={mode.value} key={mode.value} onClick={() => theme.setMode(mode.value)} role="radio" tabIndex={theme.mode === mode.value ? 0 : -1} type="button">
            {PREVIEWS[mode.value]}
            <span>{mode.label}</span>
          </button>
        ))}
      </div>
      <Options change={theme.setBackground} choices={BACKGROUNDS} current={theme.background} title="背景" />
      <Options change={theme.setRail} choices={RAILS} current={theme.rail} title="左侧栏" />
      <div aria-label="主色" className="sm-wrap" onKeyDown={radioKeys<Hue>(HUES.map((hue) => hue.value), theme.hue, theme.setHue)} role="radiogroup">
        <span className="sm-t2">主色</span>
        {HUES.map((hue) => (
          <button aria-checked={theme.hue === hue.value} className="sm-hue" data-hue-choice={hue.value} key={hue.value} onClick={() => theme.setHue(hue.value)} role="radio" tabIndex={theme.hue === hue.value ? 0 : -1} type="button">
            <i data-dot={hue.value} />{hue.label}
          </button>
        ))}
      </div>
    </>
  );
}
