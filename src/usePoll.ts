import { useCallback, useEffect, useRef } from "react";

/** Coalesce refreshes, ignore stale results and pause timers on hidden windows. */
export function usePoll<T>(
  load: (manual: boolean) => Promise<T>,
  apply: (value: T | null) => void,
  delay: number | null,
  revision?: unknown,
) {
  const refresh = useRef<() => void>();
  const pending = useRef<Promise<void>>(Promise.resolve());
  useEffect(() => {
    let current = true,
      sequence = 0;
    let timer: number;
    const schedule = (manual = false) => {
      window.clearTimeout(timer);
      const mine = ++sequence;
      if (delay === null || document.hidden) return;
      pending.current = pending.current.then(async () => {
        if (!current || sequence !== mine) return;
        const result = await load(manual).catch(() => null);
        if (!current || sequence !== mine) return;
        apply(result);
        timer = window.setTimeout(() => schedule(), delay);
      });
    };
    const visible = () => schedule();
    refresh.current = () => schedule(true);
    document.addEventListener("visibilitychange", visible);
    schedule();
    return () => {
      current = false;
      document.removeEventListener("visibilitychange", visible);
      window.clearTimeout(timer);
    };
  }, [load, apply, delay, revision]);
  return useCallback(() => refresh.current?.(), []);
}
