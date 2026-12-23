/** 通用控件。样式在 styles/kit.css。 */
import type { ButtonHTMLAttributes, InputHTMLAttributes, ReactNode } from "react";
import { Check, Info, Minus, Plus, type LucideIcon } from "lucide-react";
import { cx } from "../../lib/utils";

export function Icon({ icon: Glyph, size = 16, className }: { icon: LucideIcon; size?: number; className?: string }) {
  return <Glyph aria-hidden="true" className={cx("sm-i", className)} size={size} strokeWidth={1.75} />;
}

type ButtonKind = "main" | "tint" | "line" | "bare" | "red" | "redline";

export function Button({ kind = "line", icon, small, spin, className, children, ...rest }: {
  kind?: ButtonKind;
  icon?: LucideIcon;
  small?: boolean;
  spin?: boolean;
} & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button className={cx("sm-btn", `sm-b-${kind}`, small && "sm-sm", className)} type="button" {...rest}>
      {icon && <Icon className={spin ? "sm-spin" : undefined} icon={icon} size={15} />}
      <span>{children}</span>
    </button>
  );
}

export function IconButton({ icon, label, spin, size = 16, className, ...rest }: {
  icon: LucideIcon;
  label: string;
  spin?: boolean;
  size?: number;
} & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button aria-label={label} className={cx("sm-ico", className)} title={label} type="button" {...rest}>
      <Icon className={spin ? "sm-spin" : undefined} icon={icon} size={size} />
    </button>
  );
}

export type Tone = "mute" | "amber" | "red" | "ok" | "main";

export function Tag({ tone = "mute", icon, title, children }: { tone?: Tone; icon?: LucideIcon; title?: string; children: ReactNode }) {
  return <span className={cx("sm-tag", tone !== "mute" && `sm-tag-${tone}`)} title={title}>{icon && <Icon icon={icon} size={13} />}{children}</span>;
}

export function Note({ tone, icon = Info, role, children }: { tone?: "amber" | "red" | "ok"; icon?: LucideIcon; role?: "alert" | "status"; children: ReactNode }) {
  return (
    <div className={cx("sm-note", tone && `sm-note-${tone}`)} role={role ?? (tone === "red" ? "alert" : undefined)}>
      <Icon icon={icon} size={15} />
      <div className="sm-grow sm-brk">{children}</div>
    </div>
  );
}

export function Empty({ icon, title, children }: { icon: LucideIcon; title: string; children?: ReactNode }) {
  return (
    <div className="sm-empty">
      <span className="sm-tile sm-tile-l"><Icon icon={icon} size={20} /></span>
      <strong>{title}</strong>
      {children && <div>{children}</div>}
    </div>
  );
}

export function Tile({ icon, large, tone }: { icon: LucideIcon; large?: boolean; tone?: "amber" | "red" }) {
  return <span className={cx("sm-tile", large && "sm-tile-l", tone && `sm-tile-${tone}`)}><Icon icon={icon} size={large ? 20 : 17} /></span>;
}

/** 用名称首字母当头像。 */
export function Monogram({ name, size }: { name: string; size: number }) {
  return (
    <span
      aria-hidden="true"
      className="sm-mono-tile"
      style={{ width: size, height: size, borderRadius: Math.round(size * 0.29), fontSize: Math.round(size * 0.42) }}
    >
      {(name.trim()[0] ?? "?").toUpperCase()}
    </span>
  );
}

export function Count({ value, amber }: { value: number; amber?: boolean }) {
  return <span className={cx("sm-count", amber && "sm-count-amber")}>{value}</span>;
}

export function Seg<T extends string>({ label, value, options, disabled, onChange }: {
  label: string;
  value: T;
  options: { value: T; label: string }[];
  disabled?: boolean;
  onChange: (value: T) => void;
}) {
  return (
    <div aria-label={label} className="sm-seg" role="group">
      {options.map((option) => (
        <button aria-pressed={option.value === value} disabled={disabled} key={option.value} onClick={() => onChange(option.value)} type="button">
          {option.label}
        </button>
      ))}
    </div>
  );
}

export function Tabs<T extends string>({ label, value, tabs, onChange }: {
  label: string;
  value: T;
  tabs: { value: T; label: string; count?: number; amber?: boolean }[];
  onChange: (value: T) => void;
}) {
  return (
    <div
      aria-label={label}
      className="sm-tabs"
      onKeyDown={(event) => {
        const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
        if (!step) return;
        event.preventDefault();
        const at = tabs.findIndex((tab) => tab.value === value);
        const next = (at + step + tabs.length) % tabs.length;
        onChange(tabs[next].value);
        (event.currentTarget.children[next] as HTMLElement).focus();
      }}
      role="tablist"
    >
      {tabs.map((tab) => (
        <button aria-selected={tab.value === value} key={tab.value} onClick={() => onChange(tab.value)} role="tab" tabIndex={tab.value === value ? 0 : -1} type="button">
          {tab.label}{tab.count ? <> <Count amber={tab.amber} value={tab.count} /></> : null}
        </button>
      ))}
    </div>
  );
}

export function Field({ label, note, error, action, ...input }: {
  label: ReactNode;
  note?: ReactNode;
  error?: string | null;
  action?: ReactNode;
} & InputHTMLAttributes<HTMLInputElement>) {
  const field = (
    <label className="sm-f">
      <span>{label}</span>
      <input autoComplete="off" className="sm-input" spellCheck={false} type="text" {...input} />
      {error ? <small className="sm-t-red" role="alert">{error}</small> : note ? <small>{note}</small> : null}
    </label>
  );
  return action ? <div className="sm-fill">{field}{action}</div> : field;
}

export function Select({ label, value, options, disabled, hideLabel, onChange }: {
  label: string;
  value: string;
  options: { value: string; label: string }[];
  disabled?: boolean;
  hideLabel?: boolean;
  onChange: (value: string) => void;
}) {
  const select = (
    <select aria-label={label} className="sm-input sm-select" disabled={disabled} onChange={(event) => onChange(event.target.value)} value={value}>
      {options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
    </select>
  );
  return hideLabel ? select : <label className="sm-f"><span>{label}</span>{select}</label>;
}

export function Switch({ checked, label, disabled, onChange }: { checked: boolean; label: string; disabled?: boolean; onChange: (checked: boolean) => void }) {
  return <button aria-checked={checked} aria-label={label} className="sm-switch" disabled={disabled} onClick={() => onChange(!checked)} role="switch" type="button" />;
}

function Box({ children }: { children?: ReactNode }) {
  return <span className="sm-box-c">{children ?? <Icon icon={Check} size={13} />}</span>;
}

/** 单选或多选的整行选项。 */
export function Choice({ kind = "radio", checked, title, detail, disabled, red, onSelect, ...rest }: {
  kind?: "radio" | "checkbox";
  checked: boolean;
  title: ReactNode;
  detail?: ReactNode;
  disabled?: boolean;
  red?: boolean;
  onSelect: () => void;
} & { [data: `data-${string}`]: string | undefined }) {
  return (
    <button {...rest} aria-checked={checked} className={cx("sm-choice", red && "sm-is-red")} disabled={disabled} onClick={onSelect} role={kind} type="button">
      <Box />
      <span className="sm-grow sm-brk"><strong>{title}</strong>{detail && <span className="sm-t3">{detail}</span>}</span>
    </button>
  );
}

/** 小块勾选：分类、写入目标、待执行的变更。 */
export function Pick({ checked, label, note, disabled, red, fresh, title, icon, spin, onToggle, ...rest }: {
  checked: boolean;
  label: ReactNode;
  note?: string;
  disabled?: boolean;
  red?: boolean;
  /** 拨过但还没执行。 */
  fresh?: boolean;
  title?: string;
  icon?: LucideIcon;
  spin?: boolean;
  onToggle: () => void;
} & { [data: `data-${string}`]: string | undefined }) {
  return (
    <button
      {...rest}
      aria-checked={checked}
      className={cx("sm-pick", red && "sm-is-red", fresh && "sm-pick-new")}
      disabled={disabled}
      onClick={onToggle}
      role="checkbox"
      title={title}
      type="button"
    >
      <Icon className={spin ? "sm-spin" : undefined} icon={icon && (spin || !checked) ? icon : checked ? Check : red ? Minus : Plus} size={14} />
      {label}
      {note && <small>{note}</small>}
    </button>
  );
}

export function Meter({ value, width }: { value: number; width?: number }) {
  return <span className="sm-meter" style={{ width }}><i style={{ width: `${Math.max(0, Math.min(100, value))}%` }} /></span>;
}

export { Box as CheckBox };
