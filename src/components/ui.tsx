// Small shared pieces: poster, path text, progress bar, chips, buttons that
// ask twice, and the page frame every screen sits in.

import { useEffect, useState, type ReactNode } from "react";
import { baseName, percent, posterUrl, tidyPath } from "../lib/format";
import { useApp } from "../lib/store";
import { Icon, type IconName } from "./Icon";

export function Page({
  title,
  actions,
  children,
  width = "full",
  pane,
  paneOpen = false,
}: {
  title: string;
  actions?: ReactNode;
  children: ReactNode;
  /** `full` fills the window; `form` keeps a readable width, centred. */
  width?: "full" | "form";
  /** A full-height column down the right of the window, beside the page. */
  pane?: ReactNode;
  /** On narrow windows the pane is hidden unless this is set. */
  paneOpen?: boolean;
}) {
  const main = (
    <main className="page">
      <header className="page__header" data-tauri-drag-region>
        <h1 data-tauri-drag-region>{title}</h1>
        {actions && <div className="page__actions">{actions}</div>}
      </header>
      <div className={`page__body page__body--${width}`}>{children}</div>
    </main>
  );
  if (!pane) return main;
  return (
    <div className={`withpane${paneOpen ? " withpane--open" : ""}`}>
      {main}
      <aside className="pane">
        <div className="pane__drag" data-tauri-drag-region />
        {pane}
      </aside>
    </div>
  );
}

export function Poster({
  path,
  title,
  size = "md",
}: {
  path: string | null | undefined;
  title: string;
  size?: "sm" | "md" | "lg";
}) {
  const [failed, setFailed] = useState(false);
  const url = posterUrl(path, size === "sm" ? 154 : 342);
  useEffect(() => setFailed(false), [url]);
  if (url && !failed) {
    return (
      <div className={`poster poster--${size}`}>
        <img src={url} alt={`Poster for ${title}`} onError={() => setFailed(true)} draggable={false} />
      </div>
    );
  }
  // No artwork: a title card, so the tile reads as a film without a poster
  // and not as an image that failed to load. The small size has room only
  // for the icon.
  return (
    <div className={`poster poster--${size} poster--none`}>
      <Icon name="film" size={size === "sm" ? 16 : 26} />
      {size !== "sm" && <span className="poster__name">{title}</span>}
    </div>
  );
}

/** A path that can be long: home folder shortened, selectable, wraps anywhere. */
export function PathText({ path }: { path: string }) {
  return (
    <span className="path" title={path}>
      {tidyPath(path)}
    </span>
  );
}

export function RevealButton({ path, label = "Show in folder" }: { path: string; label?: string }) {
  const { backend } = useApp();
  return (
    <button
      type="button"
      className="btn btn--quiet btn--sm"
      title={`${label}: ${baseName(path)}`}
      onClick={() => void backend.reveal(path)}
    >
      <Icon name="folder" size={14} />
      {label}
    </button>
  );
}

export function ProgressBar({ fraction, label = "Progress" }: { fraction: number | null; label?: string }) {
  return (
    <div
      className={`bar${fraction == null ? " bar--busy" : ""}`}
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={fraction == null ? undefined : Math.floor(fraction * 100)}
      aria-valuetext={fraction == null ? "Working" : percent(fraction)}
    >
      <div
        className="bar__fill"
        style={fraction == null ? undefined : { width: `${Math.min(1, fraction) * 100}%` }}
      />
    </div>
  );
}

export type Tone = "ok" | "warn" | "err" | "busy" | "muted";

export function Chip({ tone, icon, children }: { tone: Tone; icon?: IconName; children: ReactNode }) {
  return (
    <span className={`chip chip--${tone}`}>
      {icon && <Icon name={icon} size={12} />}
      {children}
    </span>
  );
}

export function Banner({
  tone,
  children,
  action,
}: {
  tone: "warn" | "err" | "info" | "ok";
  children: ReactNode;
  action?: ReactNode;
}) {
  const icon = tone === "info" ? "info" : tone === "ok" ? "check" : "alert";
  return (
    <div className={`banner banner--${tone}`} role={tone === "err" ? "alert" : undefined}>
      <Icon name={icon} size={16} />
      <div className="banner__text">{children}</div>
      {action}
    </div>
  );
}

/**
 * A button for something that should not happen by accident. The first click
 * only arms it; the action runs on the second, and it disarms if left alone.
 * `danger` is for things that cannot be undone.
 */
export function ConfirmButton({
  label,
  confirmLabel,
  cancelLabel = "Keep",
  onConfirm,
  icon,
  disabled,
  danger = true,
  outlined = false,
  primary = false,
}: {
  label: string;
  confirmLabel: string;
  cancelLabel?: string;
  onConfirm: () => void;
  icon?: IconName;
  disabled?: boolean;
  danger?: boolean;
  /** A bordered button rather than a quiet one, for the main action of a panel. */
  outlined?: boolean;
  /** The screen's main action, which happens to need asking twice. */
  primary?: boolean;
}) {
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const timer = setTimeout(() => setArmed(false), 6000);
    return () => clearTimeout(timer);
  }, [armed]);

  if (!armed) {
    return (
      <button
        type="button"
        className={`btn ${primary ? "btn--primary" : outlined ? (danger ? "btn--danger-outline" : "") : danger ? "btn--danger-quiet" : "btn--quiet"}`}
        disabled={disabled}
        onClick={() => setArmed(true)}
      >
        {icon && <Icon name={icon} size={14} />}
        {label}
      </button>
    );
  }
  return (
    <span className="confirm">
      {/* The safe choice has focus, so a held or repeated Enter cannot
          confirm something destructive. */}
      <button type="button" className="btn" autoFocus onClick={() => setArmed(false)}>
        {cancelLabel}
      </button>
      <button
        type="button"
        className={`btn ${danger ? "btn--danger" : "btn--primary"}`}
        onClick={() => {
          setArmed(false);
          onConfirm();
        }}
      >
        {confirmLabel}
      </button>
    </span>
  );
}

export function Switch({
  checked,
  onChange,
  label,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className={`switch${checked ? " switch--on" : ""}`}
      onClick={() => onChange(!checked)}
    >
      <span className="switch__knob" />
    </button>
  );
}

export function Empty({ icon, title, children }: { icon: IconName; title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <div className="empty__icon">
        <Icon name={icon} size={24} />
      </div>
      <h2>{title}</h2>
      {children && <p>{children}</p>}
    </div>
  );
}

/** Runs an action, keeping track of whether it is under way and what went wrong. */
export function useAction(): {
  busy: boolean;
  error: string | null;
  run: (action: () => Promise<unknown>) => Promise<boolean>;
  clear: () => void;
} {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return {
    busy,
    error,
    clear: () => setError(null),
    run: async (action) => {
      setBusy(true);
      setError(null);
      try {
        await action();
        return true;
      } catch (e) {
        setError(typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
        return false;
      } finally {
        setBusy(false);
      }
    },
  };
}
