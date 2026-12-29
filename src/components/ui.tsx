import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type ReactNode,
} from "react";
import type { RunState } from "../api";

export type IconName =
  | "branch"
  | "check"
  | "clear"
  | "close"
  | "copy"
  | "down"
  | "external"
  | "folder"
  | "info"
  | "lock"
  | "play"
  | "play-all"
  | "plus"
  | "ports"
  | "pull"
  | "refresh"
  | "restart"
  | "search"
  | "services"
  | "settings"
  | "stop"
  | "up"
  | "warning"
  | "wrap";

export const Icon = ({ name }: { name: IconName }) => (
  <span className={`ar-i ar-i-${name}`} aria-hidden="true" />
);

/** Shape and colour of a state. Always pair it with a word or an accessible name. */
export const Mark = ({ state }: { state: RunState }) => (
  <span className="ar-mark" data-state={state} aria-hidden="true" />
);

export const STATE_LABEL: Record<RunState, string> = {
  running: "Running",
  starting: "Starting",
  stopping: "Stopping",
  stopped: "Stopped",
  crashed: "Crashed",
};

interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  label: string;
  icon: IconName;
}

export const IconButton = ({ label, icon, className = "", title, ...rest }: IconButtonProps) => (
  <button
    type="button"
    className={`ar-icon-btn ${className}`.trim()}
    aria-label={label}
    title={title ?? label}
    {...rest}
  >
    <Icon name={icon} />
  </button>
);

type Tone = "info" | "red" | "amber";

export const Notice = ({
  tone = "info",
  children,
  actions,
}: {
  tone?: Tone;
  children: ReactNode;
  actions?: ReactNode;
}) => (
  <div className={`ar-notice ${tone === "info" ? "" : tone}`.trim()} role={tone === "red" ? "alert" : "status"}>
    <Icon name={tone === "info" ? "info" : "warning"} />
    <div>{children}</div>
    {actions && <div className="ar-notice-actions">{actions}</div>}
  </div>
);

interface MenuProps {
  label: string;
  /** Receives the props that open the menu; spread them on the button. */
  button: (props: { onClick: () => void; "aria-expanded": boolean }) => ReactNode;
  children: (close: () => void) => ReactNode;
  align?: "start" | "end";
  width?: number;
  /** The button fills its container. */
  block?: boolean;
}

const GAP = 4;
const EDGE = 8;

/** Button with a floating panel. Closes on Escape, an outside click or a window resize. */
export function Menu({ label, button, children, align = "end", width = 264, block }: MenuProps) {
  const [place, setPlace] = useState<CSSProperties | null>(null);
  const anchor = useRef<HTMLSpanElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const open = place !== null;
  const close = useCallback(() => setPlace(null), []);

  const toggle = () => {
    if (open) return close();
    const box = anchor.current!.getBoundingClientRect();
    const below = window.innerHeight - box.bottom;
    const up = below < 260 && box.top > below;
    const left = align === "end" ? box.right - width : box.left;
    setPlace({
      width,
      left: Math.max(EDGE, Math.min(left, window.innerWidth - width - EDGE)),
      maxHeight: (up ? box.top : below) - GAP - EDGE,
      ...(up ? { bottom: window.innerHeight - box.top + GAP } : { top: box.bottom + GAP }),
    });
  };

  useLayoutEffect(() => {
    if (open) panel.current?.querySelector<HTMLElement>("input,button:not(:disabled)")?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (!anchor.current?.contains(e.target as Node)) close();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      close();
      anchor.current?.querySelector<HTMLElement>("button")?.focus();
    };
    document.addEventListener("mousedown", away, true);
    document.addEventListener("keydown", key, true);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("mousedown", away, true);
      document.removeEventListener("keydown", key, true);
      window.removeEventListener("resize", close);
    };
  }, [open, close]);

  return (
    <span className={`ar-anchor ${block ? "block" : ""}`.trim()} ref={anchor}>
      {button({ onClick: toggle, "aria-expanded": open })}
      {place && (
        <div className="ar-menu" role="group" aria-label={label} style={place} ref={panel}>
          {children(close)}
        </div>
      )}
    </span>
  );
}
