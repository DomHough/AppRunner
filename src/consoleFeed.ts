import type { LogPage } from "./api";

// Bound xterm cell storage even when the viewport is 1,000 columns wide.
export const scrollbackFor = (cols: number) => Math.min(4000, Math.floor(1_500_000 / Math.max(cols, 1)));

export function consoleFeed(io: {
  read: (cursor: string) => Promise<LogPage>;
  paused: () => boolean;
  write: (page: LogPage) => Promise<void>;
  clear: () => Promise<void>;
  error: (message: string) => void;
}) {
  let cursor = "";
  let timer: ReturnType<typeof setTimeout> | undefined;
  let disposed = false,
    active = false,
    reading = false,
    requested = false;
  let revision = 0;
  let delay = 80;
  function schedule(ms: number) {
    clearTimeout(timer);
    if (!disposed) timer = setTimeout(poll, ms);
  }
  async function poll() {
    if (disposed) return;
    if (reading) {
      requested = true;
      return;
    }
    if (io.paused()) {
      schedule(300);
      return;
    }
    reading = true;
    requested = false;
    const token = revision;
    try {
      const page = await io.read(cursor);
      if (disposed || token !== revision) return;
      if (io.paused()) {
        requested = true;
        return;
      }
      if (page.data || page.reset) await io.write(page);
      if (token === revision) cursor = page.cursor;
      delay = page.data ? 60 : Math.min(1000, delay * 2);
    } catch (e) {
      delay = 1500;
      io.error(String(e));
    } finally {
      reading = false;
      if (active || requested) schedule(requested ? 0 : delay);
    }
  }
  return {
    refresh(running: boolean) {
      active = running;
      schedule(0);
    },
    async clear() {
      ++revision;
      try {
        await io.clear();
        if (!disposed) {
          ++revision;
          cursor = "";
          await io.write({ data: "", cursor: "", reset: true });
          schedule(0);
        }
      } catch (e) {
        io.error(String(e));
      }
    },
    dispose() {
      disposed = true;
      clearTimeout(timer);
    },
  };
}
