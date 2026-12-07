import clsx from "clsx";
import { AlertTriangle, Ban, CheckCircle2, Loader2, XCircle, X } from "lucide-react";
import { useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import type { RunStatus, SyncMode } from "../lib/types";

export function Button({
  variant = "secondary",
  size = "md",
  className,
  icon,
  children,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md" | "lg";
  icon?: ReactNode;
}) {
  return (
    <button
      {...rest}
      className={clsx(
        "inline-flex items-center justify-center gap-1.5 rounded-md font-medium transition-all duration-150 disabled:opacity-45 disabled:pointer-events-none whitespace-nowrap active:scale-[0.98] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent",
        size === "sm" && "h-7 px-2.5 text-xs",
        size === "md" && "h-8 px-3 text-[13px]",
        size === "lg" && "h-10 px-4 text-sm",
        variant === "primary" && "bg-accent text-white hover:brightness-110 shadow-sm",
        variant === "secondary" && "bg-surface border border-line hover:bg-surface-3 hover:border-line-strong text-fg",
        variant === "ghost" && "text-fg-2 hover:text-fg hover:bg-surface-3",
        variant === "danger" && "bg-crit text-white hover:brightness-110",
        className,
      )}
    >
      {icon}
      {children}
    </button>
  );
}

export function Card({ className, children, title, actions, pad = true }: { className?: string; children: ReactNode; title?: ReactNode; actions?: ReactNode; pad?: boolean }) {
  return (
    <section className={clsx("card animate-in", className)}>
      {(title || actions) && (
        <header className="flex items-center justify-between gap-3 px-4 pt-3.5 pb-1">
          <h3 className="text-[12px] font-semibold uppercase tracking-wider text-fg-2">{title}</h3>
          <div className="flex items-center gap-2">{actions}</div>
        </header>
      )}
      <div className={clsx(pad && "p-4", pad && (title || actions) && "pt-2")}>{children}</div>
    </section>
  );
}

const STATUS: Record<RunStatus, { label: string; icon: ReactNode; cls: string }> = {
  running: { label: "Running", icon: <Loader2 size={13} className="animate-spin" />, cls: "text-run bg-accent-soft" },
  success: { label: "Success", icon: <CheckCircle2 size={13} />, cls: "text-good-text bg-[color-mix(in_srgb,var(--s-good)_14%,transparent)]" },
  warning: { label: "Warnings", icon: <AlertTriangle size={13} />, cls: "text-warn-text bg-[color-mix(in_srgb,var(--s-warn)_18%,transparent)]" },
  failed: { label: "Failed", icon: <XCircle size={13} />, cls: "text-crit bg-[color-mix(in_srgb,var(--s-crit)_14%,transparent)]" },
  cancelled: { label: "Cancelled", icon: <Ban size={13} />, cls: "text-fg-2 bg-surface-3" },
};

export function StatusBadge({ status, label }: { status: RunStatus | "idle" | "never"; label?: string }) {
  if (status === "idle" || status === "never") {
    return <span className="inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium text-fg-3 bg-surface-3">{label ?? "Never run"}</span>;
  }
  const s = STATUS[status];
  return (
    <span className={clsx("inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-semibold", s.cls)}>
      {s.icon}
      {label ?? s.label}
    </span>
  );
}

export function ModeBadge({ mode }: { mode: SyncMode }) {
  return (
    <span
      className={clsx(
        "inline-flex items-center rounded px-1.5 py-px font-mono text-[10.5px] font-semibold tracking-wide border",
        mode === "mirror" ? "text-[var(--c-extra)] border-[color-mix(in_srgb,var(--c-extra)_40%,transparent)]" : "text-fg-2 border-line-strong",
      )}
      title={mode === "mirror" ? "Mirror (/MIR): destination made identical, extras deleted" : "Copy (/E): new and changed files copied, nothing deleted"}
    >
      {mode === "mirror" ? "MIRROR" : "COPY"}
    </span>
  );
}

export function Kpi({
  label,
  value,
  sub,
  color,
  icon,
  big,
  className,
}: {
  label: ReactNode;
  value: ReactNode;
  sub?: ReactNode;
  color?: string;
  icon?: ReactNode;
  big?: boolean;
  className?: string;
}) {
  return (
    <div className={clsx("card animate-in px-4 py-3 relative overflow-hidden", className)}>
      {color && <span className="absolute left-0 top-3 bottom-3 w-[3px] rounded-r" style={{ background: color }} />}
      <div className="flex items-center gap-1.5 text-[11.5px] font-medium text-fg-2">
        {icon}
        {label}
      </div>
      <div className={clsx("num font-semibold tracking-tight mt-1", big ? "text-[26px] leading-8" : "text-[20px] leading-7")}>{value}</div>
      {sub && <div className="num text-[11.5px] text-fg-3 mt-0.5">{sub}</div>}
    </div>
  );
}

export function Toggle({ checked, onChange, label, hint, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: ReactNode; hint?: ReactNode; disabled?: boolean }) {
  return (
    <label className={clsx("flex items-start gap-3 py-2 cursor-pointer group", disabled && "opacity-50 pointer-events-none")}>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        onClick={() => onChange(!checked)}
        className={clsx("mt-0.5 relative h-[18px] w-8 shrink-0 rounded-full transition-colors duration-200", checked ? "bg-accent" : "bg-line-strong")}
      >
        <span className={clsx("absolute top-[2px] h-[14px] w-[14px] rounded-full bg-white shadow transition-all duration-200", checked ? "left-[16px]" : "left-[2px]")} />
      </button>
      <span className="min-w-0">
        <span className="block text-[13px] text-fg">{label}</span>
        {hint && <span className="block text-[11.5px] text-fg-3 mt-0.5">{hint}</span>}
      </span>
    </label>
  );
}

export function Segmented<T extends string>({ value, onChange, options }: { value: T; onChange: (v: T) => void; options: { value: T; label: ReactNode; hint?: string }[] }) {
  return (
    <div className="inline-flex rounded-lg bg-surface-3 p-0.5 border border-line">
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          title={o.hint}
          onClick={() => onChange(o.value)}
          className={clsx(
            "px-3 h-7 rounded-md text-[12.5px] font-medium transition-all duration-150",
            value === o.value ? "bg-surface text-fg shadow-sm" : "text-fg-2 hover:text-fg",
          )}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function Field({ label, hint, children, error }: { label: ReactNode; hint?: ReactNode; children: ReactNode; error?: ReactNode }) {
  return (
    <div className="space-y-1.5">
      <div className="text-[12px] font-medium text-fg-2">{label}</div>
      {children}
      {error ? <div className="text-[11.5px] text-crit">{error}</div> : hint ? <div className="text-[11.5px] text-fg-3">{hint}</div> : null}
    </div>
  );
}

export const inputCls =
  "h-8 w-full rounded-md border border-line bg-surface-2 px-2.5 text-[13px] text-fg placeholder:text-fg-3 outline-none transition focus:border-accent focus:ring-2 focus:ring-[color-mix(in_srgb,var(--accent)_25%,transparent)]";

export function NumberInput({ value, onChange, min, max, suffix }: { value: number; onChange: (v: number) => void; min?: number; max?: number; suffix?: string }) {
  return (
    <div className="relative">
      <input
        type="number"
        className={clsx(inputCls, "num pr-12")}
        value={value}
        min={min}
        max={max}
        onChange={(e) => {
          const v = parseInt(e.target.value, 10);
          if (!isNaN(v)) onChange(Math.min(max ?? Infinity, Math.max(min ?? -Infinity, v)));
        }}
      />
      {suffix && <span className="absolute right-2.5 top-1/2 -translate-y-1/2 text-[11.5px] text-fg-3 pointer-events-none">{suffix}</span>}
    </div>
  );
}

export function ChipInput({ values, onChange, placeholder, suggestions = [] }: { values: string[]; onChange: (v: string[]) => void; placeholder?: string; suggestions?: string[] }) {
  const [text, setText] = useState("");
  const add = (raw: string) => {
    const parts = raw
      .split(/[\s,;]+/)
      .map((s) => s.trim())
      .filter(Boolean)
      .filter((s) => !values.includes(s));
    if (parts.length) onChange([...values, ...parts]);
    setText("");
  };
  const unused = suggestions.filter((s) => !values.includes(s));
  return (
    <div>
      <div className="flex flex-wrap items-center gap-1.5 min-h-8 rounded-md border border-line bg-surface-2 px-1.5 py-1 focus-within:border-accent transition">
        {values.map((v) => (
          <span key={v} className="inline-flex items-center gap-1 rounded bg-surface-3 border border-line pl-1.5 pr-0.5 h-6 font-mono text-[11.5px] animate-in">
            {v}
            <button type="button" className="rounded p-0.5 text-fg-3 hover:text-fg hover:bg-line" onClick={() => onChange(values.filter((x) => x !== v))} aria-label={`Remove ${v}`}>
              <X size={11} />
            </button>
          </span>
        ))}
        <input
          className="flex-1 min-w-[120px] bg-transparent outline-none text-[12.5px] font-mono px-1 h-6 placeholder:font-sans placeholder:text-fg-3"
          value={text}
          placeholder={values.length ? "" : placeholder}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === "," || e.key === " ") {
              e.preventDefault();
              add(text);
            } else if (e.key === "Backspace" && !text && values.length) {
              onChange(values.slice(0, -1));
            }
          }}
          onBlur={() => text && add(text)}
        />
      </div>
      {unused.length > 0 && (
        <div className="flex flex-wrap gap-1 mt-1.5">
          {unused.map((s) => (
            <button key={s} type="button" onClick={() => onChange([...values, s])} className="h-5 rounded px-1.5 font-mono text-[11px] text-fg-3 border border-dashed border-line-strong hover:text-fg hover:border-fg-3 transition">
              + {s}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function ProgressBar({ value, active, indeterminate, color = "var(--accent)", height = 8 }: { value: number; active?: boolean; indeterminate?: boolean; color?: string; height?: number }) {
  return (
    <div className="w-full rounded-full bg-surface-3 overflow-hidden" style={{ height }} role="progressbar" aria-valuenow={indeterminate ? undefined : Math.round(value)} aria-valuemin={0} aria-valuemax={100}>
      {indeterminate ? (
        <div className="h-full rounded-full bar-indeterminate" style={{ background: color }} />
      ) : (
        <div className={clsx("h-full rounded-full transition-[width] duration-300 ease-out", active && "bar-active")} style={{ width: `${Math.max(0, Math.min(100, value))}%`, background: color }} />
      )}
    </div>
  );
}

export function Empty({ icon, title, children }: { icon?: ReactNode; title: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex flex-col items-center justify-center text-center py-14 px-6 text-fg-2">
      {icon && <div className="mb-3 text-fg-3">{icon}</div>}
      <div className="text-[14px] font-semibold text-fg">{title}</div>
      {children && <div className="mt-1 text-[12.5px] max-w-md">{children}</div>}
    </div>
  );
}

export function PathText({ path, className }: { path: string; className?: string }) {
  return (
    <span className={clsx("font-mono text-[12px] truncate selectable", className)} title={path}>
      {path}
    </span>
  );
}
