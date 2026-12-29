// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { disposeTerminal } from "../src/terminals";

vi.mock("@xterm/xterm", () => ({ Terminal: class {} }));

it("detaches immediately while allowing xterm's pending viewport callbacks to finish", () => {
  vi.useFakeTimers();
  try {
    const element = document.createElement("div");
    document.body.append(element);
    const calls: string[] = [];
    const terminal = { element, dispose: () => calls.push("disposed") };
    // xterm schedules these during open and reset respectively.
    window.setTimeout(() => calls.push("open"), 0);
    window.requestAnimationFrame(() => calls.push("reset"));
    disposeTerminal(terminal as unknown as Terminal);
    expect(element.isConnected).toBe(false);
    expect(calls).toEqual([]);
    vi.advanceTimersByTime(50);
    expect(calls).toEqual(["open", "reset", "disposed"]);
  } finally {
    vi.useRealTimers();
  }
});
