import { tr } from "../i18n";
import {
  ButtonHTMLAttributes,
  ReactNode,
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { X, Loader2, CheckCircle2, AlertCircle, Info } from "lucide-react";

type Variant = "primary" | "ghost" | "outline" | "danger" | "ok" | "subtle";

const variants: Record<Variant, string> = {
  primary: "bg-accent text-accent-ink hover:brightness-110",
  ok: "bg-ok/90 text-bg hover:bg-ok",
  danger: "text-bad hover:bg-bad/12",
  outline: "border border-line text-ink hover:bg-hover",
  ghost: "text-dim hover:text-ink hover:bg-hover",
  subtle: "bg-raised text-ink hover:bg-hover",
};

export function Button({
  variant = "outline",
  size = "md",
  loading = false,
  className = "",
  children,
  disabled,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; size?: "sm" | "md"; loading?: boolean }) {
  const sz = size === "sm" ? "h-7 px-2 text-xs gap-1" : "h-8 px-3 text-[13px] gap-1.5 max-sm:h-10";
  return (
    <button
      {...rest}
      disabled={disabled || loading}
      className={`inline-flex shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-ctl)] font-medium whitespace-nowrap transition duration-150 active:scale-[0.97] disabled:pointer-events-none disabled:opacity-40 ${sz} ${variants[variant]} ${className}`}
    >
      {loading && <Loader2 size={13} className="animate-spin" />}
      {children}
    </button>
  );
}

export function IconButton({
  label,
  className = "",
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button
      {...rest}
      aria-label={label}
      title={label}
      className={`inline-flex h-7 w-7 shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-ctl)] text-dim transition duration-150 hover:bg-hover hover:text-ink active:scale-95 disabled:pointer-events-none disabled:opacity-40 max-sm:h-10 max-sm:w-10 ${className}`}
    />
  );
}

export function Modal({
  title,
  onClose,
  children,
  width = "max-w-md",
}: {
  title: string;
  onClose?: () => void;
  children: ReactNode;
  width?: string;
}) {
  // Close on a backdrop tap only if the press also *started* on the backdrop. On phones, tapping a
  // button inside the sheet can hide the keyboard, the sheet slides down, and the synthesized
  // mouse events land on the backdrop — that must not dismiss (and lose) what was typed.
  const downOnBackdrop = useRef(false);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!onClose) return;
    const h = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [onClose]);
  // Keyboard users: focus moves into the dialog, Tab stays inside it, and focus returns to the
  // control that opened it (WCAG 2.4.3).
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    const el = box.current;
    if (el && !el.contains(document.activeElement)) el.focus();
    const trap = (e: KeyboardEvent) => {
      if (e.key !== "Tab" || !el) return;
      const f = el.querySelectorAll<HTMLElement>('button:not([disabled]), input:not([disabled]), select, textarea, [href], [tabindex]:not([tabindex="-1"])');
      if (!f.length) return;
      const first = f[0];
      const last = f[f.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", trap);
    return () => {
      window.removeEventListener("keydown", trap);
      before?.focus?.();
    };
  }, []);
  // Portal: a modal opened from an animated (transformed) row must still cover the whole window.
  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 animate-in max-sm:items-end max-sm:p-0"
      onPointerDown={(e) => (downOnBackdrop.current = e.target === e.currentTarget)}
      onClick={(e) => {
        if (downOnBackdrop.current && e.target === e.currentTarget) onClose?.();
        downOnBackdrop.current = false;
      }}
    >
      <div
        ref={box}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        className={`w-full ${width} rounded-[var(--radius-card)] border border-line bg-panel shadow-2xl outline-none max-sm:max-w-none max-sm:rounded-b-none`}
      >
        <div className="flex h-11 items-center justify-between border-b border-line pr-2 pl-4">
          <h2 className="text-sm font-semibold">{title}</h2>
          {onClose && (
            <IconButton label={tr("Закрыть")} onClick={onClose}>
              <X size={15} />
            </IconButton>
          )}
        </div>
        <div className="p-4">{children}</div>
      </div>
    </div>,
    document.body,
  );
}

export function StatusDot({ state }: { state: string }) {
  const color =
    state === "connected" ? "bg-ok" : state === "connecting" || state === "incoming" ? "bg-warn pulse" : "bg-mute/60";
  return <span className={`inline-block h-2 w-2 shrink-0 rounded-full ${color}`} />;
}

export function Avatar({ name, id, size = 28 }: { name: string; id: string; size?: number }) {
  let h = 0;
  for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) % 360;
  const letter = (name || id).trim().charAt(0).toUpperCase() || "?";
  return (
    <div
      className="flex shrink-0 items-center justify-center rounded-lg font-semibold text-white"
      style={{ background: `hsl(${h} 50% 42%)`, width: size, height: size, fontSize: size * 0.42 }}
    >
      {letter}
    </div>
  );
}

export function Badge({ children, tone = "neutral" }: { children: ReactNode; tone?: "neutral" | "ok" | "warn" | "bad" | "accent" }) {
  const tones = {
    neutral: "bg-raised text-dim",
    ok: "bg-ok/12 text-ok",
    warn: "bg-warn/12 text-warn",
    bad: "bg-bad/12 text-bad",
    accent: "bg-accent/15 text-accent-text",
  };
  return (
    <span className={`inline-flex h-5 shrink-0 items-center gap-1 rounded px-1.5 text-[11px] font-medium ${tones[tone]}`}>
      {children}
    </span>
  );
}

export function Checkbox({
  checked,
  onChange,
  label,
  indeterminate = false,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label?: string;
  indeterminate?: boolean;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = indeterminate;
  }, [indeterminate]);
  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label={label}
      checked={checked}
      onChange={(e) => onChange(e.target.checked)}
      className="h-4 w-4 shrink-0 cursor-pointer accent-[var(--color-accent)] max-sm:h-5 max-sm:w-5"
    />
  );
}

export function Tabs<T extends string>({
  value,
  onChange,
  items,
}: {
  value: T;
  onChange: (v: T) => void;
  items: { id: T; label: string; badge?: number }[];
}) {
  return (
    <div role="tablist" className="flex h-9 shrink-0 items-end gap-4 border-b border-line px-4">
      {items.map((it) => (
        <button
          key={it.id}
          role="tab"
          aria-selected={value === it.id}
          onClick={() => onChange(it.id)}
          className={`-mb-px flex h-9 cursor-pointer items-center gap-1.5 border-b-2 text-[13px] transition-colors max-sm:h-11 ${
            value === it.id ? "border-accent font-medium text-ink" : "border-transparent text-dim hover:text-ink"
          }`}
        >
          {it.label}
          {!!it.badge && (
            <span className="min-w-4 rounded-full bg-accent px-1 text-center text-[10px] leading-4 font-semibold text-white">
              {it.badge}
            </span>
          )}
        </button>
      ))}
    </div>
  );
}

export function ProgressBar({ value, tone = "accent" }: { value: number; tone?: "accent" | "bad" | "ok" }) {
  const c = tone === "bad" ? "bg-bad" : tone === "ok" ? "bg-ok" : "bg-accent";
  return (
    <div className="h-1 overflow-hidden rounded-full bg-raised">
      <div className={`h-full rounded-full transition-[width] duration-300 ${c}`} style={{ width: `${Math.min(100, value)}%` }} />
    </div>
  );
}

// ---------------------------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------------------------

type ToastKind = "ok" | "error" | "info";
interface Toast {
  id: number;
  kind: ToastKind;
  text: string;
}
const ToastCtx = createContext<(kind: ToastKind, text: string) => void>(() => {});

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<Toast[]>([]);
  const seq = useRef(0);
  const push = useCallback((kind: ToastKind, text: string) => {
    const id = ++seq.current;
    setItems((xs) => [...xs.slice(-3), { id, kind, text }]);
    setTimeout(() => setItems((xs) => xs.filter((t) => t.id !== id)), kind === "error" ? 6000 : 3000);
  }, []);
  return (
    <ToastCtx.Provider value={push}>
      {children}
      <div
        aria-live="polite"
        className="pointer-events-none fixed right-3 bottom-3 z-[60] flex w-80 flex-col gap-2 max-sm:top-[calc(env(safe-area-inset-top)+0.5rem)] max-sm:right-2 max-sm:bottom-auto max-sm:left-2 max-sm:w-auto"
      >
        {items.map((t) => (
          <div
            key={t.id}
            className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-card)] border border-line bg-panel px-3 py-2.5 text-[13px] shadow-xl animate-toast"
          >
            {t.kind === "ok" ? (
              <CheckCircle2 size={15} className="mt-px shrink-0 text-ok" />
            ) : t.kind === "error" ? (
              <AlertCircle size={15} className="mt-px shrink-0 text-bad" />
            ) : (
              <Info size={15} className="mt-px shrink-0 text-accent-text" />
            )}
            <span className="selectable min-w-0 flex-1 break-words">{t.text}</span>
          </div>
        ))}
      </div>
    </ToastCtx.Provider>
  );
}

export const useToast = () => useContext(ToastCtx);

/** Run an async action with a busy flag and toast on failure. */
export function useAction() {
  const toast = useToast();
  const [busy, setBusy] = useState(false);
  const run = useCallback(
    async <T,>(fn: () => Promise<T>, okText?: string): Promise<T | undefined> => {
      setBusy(true);
      try {
        const r = await fn();
        if (okText) toast("ok", okText);
        return r;
      } catch (e) {
        toast("error", String(e).replace(/^Error:\s*/, ""));
        return undefined;
      } finally {
        setBusy(false);
      }
    },
    [toast],
  );
  return [busy, run] as const;
}

export function useMediaQuery(q: string) {
  const [m, setM] = useState(() => window.matchMedia(q).matches);
  useEffect(() => {
    const mq = window.matchMedia(q);
    const h = () => setM(mq.matches);
    mq.addEventListener("change", h);
    return () => mq.removeEventListener("change", h);
  }, [q]);
  return m;
}
