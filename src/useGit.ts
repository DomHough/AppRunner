import { useCallback, useEffect, useRef, useState } from "react";
import { api, type GitInfo } from "./api";

const POLL_MS = 5 * 60 * 1000;
const MAX_FETCHES = 2;

/** The sidebar shows every app's branch, so limit how many remotes are contacted at once. */
const waiting: Array<() => void> = [];
let fetching = 0;
async function limited<T>(task: () => Promise<T>): Promise<T> {
  if (fetching >= MAX_FETCHES) await new Promise<void>((resolve) => waiting.push(resolve));
  else fetching++;
  try {
    return await task();
  } finally {
    // hand the slot to the next fetch, or give it back
    const next = waiting.shift();
    if (next) next();
    else fetching--;
  }
}

/**
 * Git branch/upstream status for an app. Shows the local state immediately,
 * then fetches in the background and updates; refetches every few minutes.
 * Backend calls run off the UI thread with time limits, so this never blocks.
 */
export function useGit(appId: string) {
  const [info, setInfo] = useState<GitInfo | null>(null);
  const [busy, setBusy] = useState(false);
  const seq = useRef(0);

  const invalidate = useCallback(() => {
    ++seq.current;
  }, []);
  const refresh = useCallback(
    async (fetch: boolean) => {
      const mine = ++seq.current;
      try {
        if (fetch) {
          setBusy(true);
          // Quick local read first so the branch shows while the fetch runs.
          const local = await api.gitStatus(appId, false);
          if (mine !== seq.current) return;
          setInfo(local);
          if (local.state !== "ok") return;
        }
        const full = fetch
          ? await limited(async () => (mine === seq.current ? api.gitStatus(appId, true) : null))
          : await api.gitStatus(appId, false);
        if (full && mine === seq.current) setInfo(full);
      } catch {
        /* leave the previous info; the next refresh retries */
      } finally {
        if (mine === seq.current) setBusy(false);
      }
    },
    [appId],
  );

  useEffect(() => {
    setInfo(null);
    void refresh(true);
    const t = setInterval(() => {
      if (!document.hidden) void refresh(true);
    }, POLL_MS);
    const onFocus = () => void refresh(false);
    window.addEventListener("focus", onFocus);
    return () => {
      invalidate();
      clearInterval(t);
      window.removeEventListener("focus", onFocus);
    };
  }, [refresh, invalidate]);

  return { info, busy, refresh: () => refresh(true) };
}
