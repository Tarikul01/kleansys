import { AlertTriangle, CheckCircle2, Info, Loader2, type LucideIcon, X, XCircle } from "lucide-react";
import { type ButtonHTMLAttributes, type ReactNode, useEffect, useId, useRef } from "react";

type Tone = "primary" | "plain" | "danger";
const TONES: Record<Tone, string> = {
  primary: "bg-accent text-accent-ink font-medium hover:bg-accent/85",
  plain: "bg-raised text-ink hover:bg-line",
  danger: "bg-danger text-[#2a0705] font-medium hover:bg-danger/85",
};

export function Button({ tone = "plain", busy, small, children, className = "", ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & {
  tone?: Tone;
  busy?: boolean;
  small?: boolean;
}) {
  return (
    <button
      type="button"
      {...rest}
      disabled={rest.disabled || busy}
      className={`inline-flex items-center justify-center gap-2 rounded-md whitespace-nowrap transition-colors disabled:opacity-45 ${small ? "px-2.5 py-1 text-xs" : "px-3.5 py-2"} ${TONES[tone]} ${className}`}
    >
      {busy && <Loader2 size={small ? 12 : 15} className="animate-spin" />}
      {children}
    </button>
  );
}

export function Page({ title, subtitle, actions, children }: { title: string; subtitle: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <div className="mx-auto flex max-w-6xl flex-col gap-5 p-6">
      <header className="flex items-start justify-between gap-6">
        <div>
          <h1 className="text-xl font-medium">{title}</h1>
          <p className="mt-1 text-muted">{subtitle}</p>
        </div>
        {actions && <div className="flex shrink-0 gap-2">{actions}</div>}
      </header>
      {children}
    </div>
  );
}

let marks: Animation[] = [];

/** Scroll to the first of the panels with these ids and outline all of them for a moment. */
export function showPanels(...ids: string[]) {
  const panels = ids.flatMap((id) => document.getElementById(id) ?? []);
  const smooth = !matchMedia("(prefers-reduced-motion: reduce)").matches;
  panels[0]?.scrollIntoView({ block: "start", behavior: smooth ? "smooth" : "auto" });
  // Keyboard and screen reader users continue from there.
  panels[0]?.focus({ preventScroll: true });
  const outline = "0 0 0 2px var(--color-accent)";
  for (const mark of marks) mark.cancel();
  marks = panels.map((panel) =>
    panel.animate([{ boxShadow: outline }, { boxShadow: outline, offset: 0.8 }, { boxShadow: "0 0 0 2px transparent" }], 3500),
  );
}

export function Panel({ id, title, detail, actions, children, className = "" }: {
  /** Lets `showPanels` find it. */
  id?: string;
  title?: ReactNode;
  detail?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section id={id} tabIndex={id ? -1 : undefined} className={`scroll-mt-6 rounded-lg bg-panel ${className}`}>
      {title && (
        <div className="flex items-center justify-between gap-4 px-4 pt-3.5 pb-2.5">
          <div>
            <h2 className="font-medium">{title}</h2>
            {detail && <p className="mt-0.5 text-xs text-muted">{detail}</p>}
          </div>
          {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
        </div>
      )}
      {children}
    </section>
  );
}

/** One headline number. */
export function Stat({ icon: Icon, label, value, detail }: { icon: LucideIcon; label: string; value: string; detail: string }) {
  return (
    <div className="flex items-start gap-3 rounded-lg bg-panel px-4 py-3.5">
      <span className="rounded-md bg-raised p-2 text-accent"><Icon size={18} /></span>
      <div className="min-w-0">
        <div className="text-xs text-muted">{label}</div>
        <div className="text-2xl leading-8 font-medium tabular-nums">{value}</div>
        <div className="text-xs text-muted">{detail}</div>
      </div>
    </div>
  );
}

const NOTICES = {
  info: { icon: Info, color: "text-muted" },
  good: { icon: CheckCircle2, color: "text-accent" },
  warn: { icon: AlertTriangle, color: "text-warn" },
  bad: { icon: XCircle, color: "text-danger" },
};

export function Notice({ kind, children, onClose }: { kind: keyof typeof NOTICES; children: ReactNode; onClose?: () => void }) {
  const { icon: Icon, color } = NOTICES[kind];
  const ref = useRef<HTMLDivElement>(null);
  const outcome = onClose !== undefined;
  // The result of an action shows at the top; bring it to someone who acted further down.
  useEffect(() => {
    if (outcome) ref.current?.scrollIntoView({ block: "nearest" });
  }, [outcome]);
  return (
    <div ref={ref} role={kind === "bad" ? "alert" : "status"} className="flex scroll-mt-6 items-start gap-3 rounded-lg bg-panel px-4 py-3">
      <Icon size={17} className={`mt-0.5 shrink-0 ${color}`} />
      <div className="min-w-0 flex-1 break-words select-text">{children}</div>
      {onClose && (
        <button type="button" onClick={onClose} aria-label="Dismiss" className="text-muted hover:text-ink">
          <X size={16} />
        </button>
      )}
    </div>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="px-4 pt-2 pb-5 text-muted">{children}</p>;
}

export function Tag({ tone, children }: { tone: "muted" | "warn" | "danger" | "good"; children: ReactNode }) {
  const color = { muted: "text-muted", warn: "text-warn", danger: "text-danger", good: "text-accent" }[tone];
  return <span className={`rounded bg-raised px-1.5 py-0.5 text-xs whitespace-nowrap ${color}`}>{children}</span>;
}

/** Checkbox that also shows the "some selected" state. */
export function Check({ checked, partial, ...rest }: {
  checked: boolean;
  partial?: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
  label: string;
}) {
  return (
    <input
      type="checkbox"
      aria-label={rest.label}
      checked={checked}
      disabled={rest.disabled}
      ref={(el) => {
        if (el) el.indeterminate = Boolean(partial) && !checked;
      }}
      onChange={(e) => rest.onChange(e.target.checked)}
    />
  );
}

export function Switch({ on, disabled, label, onChange }: { on: boolean; disabled?: boolean; label: string; onChange: (on: boolean) => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!on)}
      className={`relative h-5 w-9 shrink-0 rounded-full transition-colors disabled:opacity-40 ${on ? "bg-accent" : "bg-line"}`}
    >
      <span className={`absolute top-0.5 left-0.5 size-4 rounded-full bg-ink transition-transform ${on ? "translate-x-4" : ""}`} />
    </button>
  );
}

export function Tabs<T extends string>({ tabs, value, onChange }: { tabs: { id: T; label: string }[]; value: T; onChange: (id: T) => void }) {
  return (
    <div role="tablist" className="flex gap-1 self-start rounded-lg bg-panel p-1">
      {tabs.map((t) => (
        <button
          key={t.id}
          type="button"
          role="tab"
          aria-selected={t.id === value}
          onClick={() => onChange(t.id)}
          className={`rounded-md px-3.5 py-1.5 transition-colors ${t.id === value ? "bg-raised text-ink" : "text-muted hover:text-ink"}`}
        >
          {t.label}
        </button>
      ))}
    </div>
  );
}

export function SearchBox({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  return (
    <input
      type="search"
      value={value}
      onChange={(e) => onChange(e.target.value)}
      placeholder={placeholder}
      aria-label={placeholder}
      className="w-72 rounded-md bg-raised px-3 py-1.5 placeholder:text-muted"
    />
  );
}

/** Native modal dialog: focus trapping and Escape come from the platform. */
export function Dialog({ title, danger, confirmLabel, confirmDisabled, onConfirm, onClose, children }: {
  title: string;
  danger?: boolean;
  confirmLabel: string;
  confirmDisabled?: boolean;
  onConfirm: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useEffect(() => {
    const dialog = ref.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-labelledby={heading}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      className={`m-auto w-[32rem] max-w-[90vw] rounded-xl bg-panel p-0 text-ink ${danger ? "border-2 border-danger" : "border border-line"}`}
    >
      <form
        className="flex max-h-[80vh] flex-col"
        onSubmit={(e) => {
          e.preventDefault();
          if (!confirmDisabled) onConfirm();
        }}
      >
        {/* Not text-base: the theme has a colour called "base", which that class would also apply. */}
        <h2 id={heading} className={`flex items-center gap-2 px-5 pt-5 text-[length:1rem] font-medium ${danger ? "text-danger" : ""}`}>
          {danger && <AlertTriangle size={18} />}
          {title}
        </h2>
        <div className="flex flex-col gap-3 overflow-y-auto px-5 py-4">{children}</div>
        <div className="flex justify-end gap-2 px-5 pb-5">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" tone={danger ? "danger" : "primary"} disabled={confirmDisabled}>
            {confirmLabel}
          </Button>
        </div>
      </form>
    </dialog>
  );
}
