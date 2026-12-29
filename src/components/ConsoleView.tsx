import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { bufferLines, pick, type CopyKind } from "../logFilter";
import {
  NOWRAP_COLS,
  createConsole,
  disposeTerminal,
  type Console,
  getLogWrap,
  setLogWrap,
  type LogWrap,
} from "../terminals";

import { api, isActive, type StateEvent } from "../api";
import { consoleFeed, scrollbackFor } from "../consoleFeed";
import { Icon, IconButton, Menu } from "./ui";

const COPY: { kind: CopyKind; name: string; title: string }[] = [
  { kind: "all", name: "Everything", title: "Copy the whole log" },
  { kind: "warnings", name: "Warnings", title: "Copy WARN lines" },
  { kind: "errors", name: "Errors", title: "Copy errors and exceptions with their stack traces" },
];

export default function ConsoleView({
  appId,
  state,
  tools,
  onError,
}: {
  appId: string;
  state?: StateEvent;
  /** Where this view puts its controls. */
  tools: HTMLElement | null;
  onError: (e: string) => void;
}) {
  const current = useRef<Console>();
  const feed = useRef<ReturnType<typeof consoleFeed>>();
  const host = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState("");
  const [atBottom, setAtBottom] = useState(true);
  const [wrap, setWrap] = useState<LogWrap>(getLogWrap);

  useEffect(() => {
    const c = createConsole();
    current.current = c;
    const box = host.current!;
    box.appendChild(c.el);
    const fit = () => {
      try {
        const budget = scrollbackFor(wrap === "nowrap" ? NOWRAP_COLS : (c.fit.proposeDimensions()?.cols ?? 100));
        if (c.term.options.scrollback !== budget) c.term.options.scrollback = budget;
        if (wrap === "nowrap") {
          // one line per log entry: a fixed, very wide terminal that the host scrolls sideways
          const rows = c.fit.proposeDimensions()?.rows ?? c.term.rows;
          if (c.term.cols !== NOWRAP_COLS || c.term.rows !== rows) c.term.resize(NOWRAP_COLS, rows);
        } else {
          c.fit.fit();
        }
      } catch {
        /* host not laid out yet */
      }
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(box);
    // xterm follows new output only while the view is at the bottom; scrolling up pauses that.
    const check = () => {
      const b = c.term.buffer.active;
      setAtBottom(b.viewportY >= b.baseY);
    };
    check();
    const subs = [c.term.onScroll(check), c.term.onWriteParsed(check)];
    let hasOutput = false;
    const stream = consoleFeed({
      read: (cursor) => api.readLog(appId, cursor),
      paused: () => document.hidden || c.dragging || c.term.hasSelection(),
      write: (page) =>
        new Promise<void>((resolve) => {
          if (page.reset && hasOutput) c.term.reset();
          hasOutput = !!page.data;
          if (page.data) c.term.write(page.data, resolve);
          else resolve();
        }),
      clear: () => api.clearLog(appId),
      error: onError,
    });
    feed.current = stream;
    return () => {
      stream.dispose();
      feed.current = undefined;
      current.current = undefined;
      subs.forEach((d) => d.dispose());
      ro.disconnect();
      disposeTerminal(c.term);
      if (c.el.parentElement === box) box.removeChild(c.el);
    };
  }, [appId, wrap, onError]);

  useEffect(() => {
    feed.current?.refresh(isActive(state?.state));
  }, [appId, state, wrap, onError]);

  const [note, setNote] = useState("");
  const noteTimer = useRef<number>();
  const tell = useCallback((text: string) => {
    window.clearTimeout(noteTimer.current);
    setNote(text);
    noteTimer.current = window.setTimeout(() => setNote(""), 2500);
  }, []);
  useEffect(() => () => window.clearTimeout(noteTimer.current), []);

  const linesOf = (kind: CopyKind) => pick(bufferLines(current.current!.term), kind);
  const copy = async (kind: CopyKind) => {
    const lines = linesOf(kind);
    if (!lines.length) return tell("Nothing to copy");
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      tell(`Copied ${lines.length} line${lines.length === 1 ? "" : "s"}`);
    } catch {
      tell("Copy failed");
    }
  };

  const find = (back: boolean) => {
    if (!query) return;
    const { search } = current.current!;
    if (!(back ? search.findPrevious(query) : search.findNext(query))) tell("No matches");
  };
  const wrapped = wrap === "wrap";

  return (
    <div className="console">
      {tools &&
        createPortal(
          <>
            <div className="ar-search">
              <Icon name="search" />
              <input
                aria-label="Search output"
                placeholder="Search output"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => e.key === "Enter" && find(e.shiftKey)}
              />
              <IconButton label="Previous match" icon="up" onClick={() => find(true)} />
              <IconButton label="Next match" icon="down" onClick={() => find(false)} />
            </div>
            <span className="ar-sep" />
            <IconButton
              label="Wrap long lines"
              icon="wrap"
              className="large"
              aria-pressed={wrapped}
              onClick={() => {
                const next: LogWrap = wrapped ? "nowrap" : "wrap";
                setLogWrap(next);
                setWrap(next);
              }}
            />
            <Menu
              label="Copy output"
              width={200}
              button={(props) => (
                <button className="ar-btn quiet" aria-label="Copy output" title="Copy output" {...props}>
                  <Icon name="copy" />
                  <span className="ar-wide">Copy</span>
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) =>
                COPY.map(({ kind, name, title }) => {
                  const count = linesOf(kind).length;
                  return (
                    <button
                      key={kind}
                      className="ar-menu-item"
                      title={title}
                      disabled={!count}
                      onClick={() => {
                        close();
                        void copy(kind);
                      }}
                    >
                      {name}
                      <span className="ar-row-meta">
                        {count} {count === 1 ? "line" : "lines"}
                      </span>
                    </button>
                  );
                })
              }
            </Menu>
            <IconButton
              label="Clear console"
              icon="clear"
              className="large"
              onClick={() => void feed.current?.clear()}
            />
          </>,
          tools,
        )}
      <div className={`console-host ${wrap}`} ref={host} />
      <span role="status">{note && <span className="console-note">{note}</span>}</span>
      {!atBottom && (
        <button className="ar-btn small console-latest" onClick={() => current.current!.term.scrollToBottom()}>
          <Icon name="down" />
          Jump to latest
        </button>
      )}
    </div>
  );
}
