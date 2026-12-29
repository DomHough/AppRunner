import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import { scrollbackFor } from "../consoleFeed";
import { MONO, disposeTerminal, limitSelectionToText, termTheme } from "../terminals";
import "@xterm/xterm/css/xterm.css";

/**
 * A one-off interactive terminal in the app folder (or the selected configuration's
 * folder). Switching tabs keeps it alive. Closing it or leaving the app
 * unmounts the view and ends the session.
 */
export default function ShellView({
  appId,
  configId,
  tools,
  hidden,
  onClose,
}: {
  appId: string;
  configId: string | null;
  /** Where this view puts its controls while it is shown. */
  tools: HTMLElement | null;
  hidden: boolean;
  onClose: () => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const [exited, setExited] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    const term = new Terminal({
      theme: { ...termTheme, cursor: "#bcbec4" },
      cursorBlink: true,
      scrollback: scrollbackFor(80),
      fontFamily: MONO,
      fontSize: 13,
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current!);
    limitSelectionToText(term, true);
    let sid: string | null = null;
    let disposed = false;
    const unlisten: Array<() => void> = [];

    const doFit = () => {
      try {
        const limit = scrollbackFor(fit.proposeDimensions()?.cols ?? term.cols);
        if (term.options.scrollback !== limit) term.options.scrollback = limit;
        fit.fit();
        if (sid) void api.resizeShell(sid, term.rows, term.cols);
      } catch {
        /* not laid out yet */
      }
    };
    doFit();
    const ro = new ResizeObserver(doFit);
    ro.observe(host.current!);

    // Ctrl+C copies a selection; otherwise it goes to the shell as an interrupt. Ctrl+V pastes.
    term.attachCustomKeyEventHandler((e) => {
      if (e.type !== "keydown" || !e.ctrlKey || e.altKey) return true;
      if (e.code === "KeyC" && term.hasSelection()) {
        void navigator.clipboard.writeText(term.getSelection()).catch(() => undefined);
        term.clearSelection();
        return false;
      }
      return true;
    });

    (async () => {
      const out = await listen<{ id: string; data: string }>("shell-output", (e) => {
        if (e.payload.id === sid) term.write(e.payload.data);
      });
      const ex = await listen<{ id: string }>("shell-exit", (e) => {
        if (e.payload.id === sid) {
          setExited(true);
          term.write("\r\n\x1b[2m[shell closed]\x1b[0m\r\n");
        }
      });
      unlisten.push(out, ex);
      if (disposed) return unlisten.forEach((u) => u());
      try {
        sid = await api.openShell(appId, configId, term.rows, term.cols);
      } catch (e) {
        setError(String(e));
        return;
      }
      if (disposed) {
        void api.closeShell(sid);
        return;
      }
      term.onData((d) => {
        if (sid) void api.writeShell(sid, d).catch(() => undefined);
      });
      term.focus();
    })();

    return () => {
      disposed = true;
      ro.disconnect();
      unlisten.forEach((u) => u());
      if (sid) void api.closeShell(sid);
      disposeTerminal(term);
    };
  }, [appId, configId]);

  return (
    <div className="console" hidden={hidden}>
      {tools &&
        !hidden &&
        createPortal(
          <>
            <span className={`ar-hint ${error ? "danger-text" : ""}`.trim()} role="status">
              {error || (exited ? "The shell has exited" : "Closes with the window")}
            </span>
            <button className="ar-btn quiet" onClick={onClose}>
              Close terminal
            </button>
          </>,
          tools,
        )}
      <div className="console-host wrap" ref={host} />
    </div>
  );
}
