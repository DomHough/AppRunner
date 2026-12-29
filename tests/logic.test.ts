import { afterEach, describe, expect, it, vi } from "vitest";
import type { App, CommandPreview, LogPage } from "../src/api";
import { saveQueue } from "../src/saveQueue";
import { consoleFeed, scrollbackFor } from "../src/consoleFeed";
import { copyScript } from "../src/components/CommandPreview";
import { pick } from "../src/logFilter";

const app: App = { id: "1", name: "before", path: "/", configs: [], waitForReady: true };

describe("saving before launch", () => {
  it("serializes edits received during a write and shares pending saves", async () => {
    let resume!: () => void;
    const hold = new Promise<void>((resolve) => {
      resume = resolve;
    });
    const write = vi.fn(async () => {
      await hold;
    });
    const q = saveQueue(write);
    q.edit(app);
    const first = q.flush();
    const next = { ...app, name: "after" };
    q.edit(next);
    const second = q.flush();
    expect(write).toHaveBeenCalledTimes(1);
    resume();
    await Promise.all([first, second]);
    expect(write).toHaveBeenCalledTimes(2);
    expect(write).toHaveBeenLastCalledWith(next);
  });

  it("blocks launches after persistence errors and retries the draft", async () => {
    const write = vi.fn().mockRejectedValueOnce(new Error("disk full")).mockResolvedValueOnce(undefined);
    const queue = saveQueue(write);
    queue.edit(app);
    const launch = vi.fn();
    await expect(queue.flush().then(launch)).rejects.toThrow("disk full");
    expect(launch).not.toHaveBeenCalled();
    await queue.flush().then(launch);
    expect(launch).toHaveBeenCalledOnce();
  });
});

describe("console", () => {
  afterEach(() => vi.useRealTimers());

  it("limits the number of cells in wide mode", () => {
    expect(scrollbackFor(1000)).toBe(1500);
    expect(scrollbackFor(120)).toBe(4000);
  });

  it("applies the replay cursor once, pauses selection, and stops polling on dispose", async () => {
    vi.useFakeTimers();
    let paused = false;
    const read = vi.fn(async (cursor: string) => ({
      data: cursor ? "new" : "old",
      reset: !cursor,
      cursor: "run:3",
    }));
    const write = vi.fn(async (_page: LogPage) => {});
    const stream = consoleFeed({ read, write, paused: () => paused, error: vi.fn(), clear: vi.fn() });
    stream.refresh(true);
    await vi.advanceTimersByTimeAsync(1);
    paused = true;
    await vi.advanceTimersByTimeAsync(500);
    expect(read).toHaveBeenCalledTimes(1);
    paused = false;
    stream.refresh(false);
    await vi.advanceTimersByTimeAsync(100);
    expect(read).toHaveBeenLastCalledWith("run:3");
    stream.dispose();
    await vi.advanceTimersByTimeAsync(3000);
    expect(write).toHaveBeenCalledTimes(2);
  });

  it("drops a late read after switching away", async () => {
    vi.useFakeTimers();
    let answer!: (page: LogPage) => void;
    const read = () =>
      new Promise<LogPage>((resolve) => {
        answer = resolve;
      });
    const write = vi.fn();
    const stream = consoleFeed({ read, write, paused: () => false, error: vi.fn(), clear: vi.fn() });
    stream.refresh(true);
    await vi.advanceTimersByTimeAsync(1);
    stream.dispose();
    answer({ data: "stale", cursor: "old", reset: false });
    await Promise.resolve();
    expect(write).not.toHaveBeenCalled();
  });

  it("clears the cursor while an earlier log request is outstanding", async () => {
    vi.useFakeTimers();
    let respond!: (page: LogPage) => void;
    const read = vi.fn(
      () =>
        new Promise<LogPage>((resolve) => {
          respond = resolve;
        }),
    );
    const write = vi.fn(async (_page: LogPage) => {});
    const stream = consoleFeed({ read, write, paused: () => false, error: vi.fn(), clear: vi.fn() });
    stream.refresh(true);
    await vi.advanceTimersByTimeAsync(1);
    await stream.clear();
    respond({ data: "stale", cursor: "old", reset: true });
    await vi.advanceTimersByTimeAsync(100);
    expect(write).toHaveBeenCalledExactlyOnceWith({ data: "", cursor: "", reset: true });
    stream.dispose();
  });

  it("retains Java exception continuations in error copies", () => {
    expect(pick(["INFO OK", "ERROR Failed", "  at x.y(A:1)", "INFO next"], "errors")).toEqual([
      "ERROR Failed",
      "  at x.y(A:1)",
    ]);
  });
});

describe("script previews", () => {
  const example: CommandPreview = {
    program: "test",
    args: ["a b"],
    command: "test",
    cwd: "/it's here",
    windows: false,
    env: { PORT: "3000", API_TOKEN: "private", PASSWORD: "keyring://app-runner" },
  };
  it("uses POSIX quoting and excludes secrets by default", () => {
    const script = copyScript(example, false);
    expect(script).toContain("export PORT='3000'");
    expect(script).toContain("'test' 'a b'");
    expect(script).not.toMatch(/private|keyring/);
  });
  it("omits even innocuously named custom variables unless explicitly included", () => {
    const preview = { ...example, customEnv: ["PORT"] };
    expect(copyScript(preview, false)).not.toContain("3000");
    expect(copyScript(preview, true)).toContain("3000");
  });
  it("uses PowerShell quoting on Windows and always omits credential references", () => {
    const script = copyScript({ ...example, windows: true }, true);
    expect(script).toContain("Set-Location -LiteralPath '/it''s here'");
    expect(script).toContain("$env:API_TOKEN='private'");
    expect(script).not.toContain("keyring");
  });
});
