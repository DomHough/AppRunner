import { useCallback, useEffect, useRef, useState } from "react";
import { confirm } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type App, type Group, type Profile, type StateEvent } from "./api";
import { saveQueue } from "./saveQueue";

export function useRunner() {
  const [apps, setApps] = useState<App[]>([]);
  const [groups, setGroups] = useState<Group[]>([]);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [compose, setCompose] = useState<Record<string, string>>({});
  const [states, setStates] = useState<Record<string, StateEvent>>({});
  const [error, setError] = useState<string | null>(null);
  const [configError, setConfigError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const timer = useRef<number>();
  const [saves] = useState(() =>
    saveQueue(async (app) => {
      const files = await api.saveApp(app);
      if (saves.current(app) === app) {
        setCompose((previous) => {
          const next = { ...previous };
          for (const c of app.configs) delete next[c.id];
          return { ...next, ...files };
        });
      }
    }),
  );
  const edit = useCallback(
    (app: App) => {
      saves.edit(app);
      const previous = apps.find((a) => a.id === app.id);
      const changed = app.configs.filter(
        (c) => previous?.configs.find((old) => old.id === c.id)?.folder !== c.folder,
      );
      if (changed.length) {
        setCompose((files) => {
          const next = { ...files };
          for (const c of changed) delete next[c.id];
          return next;
        });
      }
      setApps((list) => list.map((previous) => (previous.id === app.id ? app : previous)));
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => {
        void saves.flush().catch((e) => setError(String(e)));
      }, 400);
    },
    [apps, saves],
  );

  const refresh = useCallback(async () => {
    const snap = await api.getState();
    setConfigError(snap.configError ?? null);
    setLoaded(true);
    setApps(snap.config.apps.map(saves.current));
    setGroups(snap.config.groups);
    setProfiles(snap.profiles);
    const files = { ...snap.compose };
    for (const app of snap.config.apps) {
      const current = saves.current(app);
      if (current !== app) {
        for (const c of current.configs) {
          if (c.folder !== app.configs.find((old) => old.id === c.id)?.folder) delete files[c.id];
        }
      }
    }
    setCompose(files);
    const known = new Set(snap.config.apps.flatMap((app) => app.configs.map((c) => c.id)));
    setStates((prev) =>
      Object.fromEntries(
        [...snap.states, ...Object.values(prev)].filter((s) => known.has(s.id)).map((s) => [s.id, s]),
      ),
    );
  }, [saves]);

  const run = useCallback(
    async (fn: () => Promise<unknown>, flush = true) => {
      try {
        setError(null);
        if (flush) await saves.flush();
        await fn();
      } catch (e) {
        setError(String(e));
      }
    },
    [saves],
  );

  useEffect(() => {
    let disposed = false,
      closing = false;
    const close = async () => {
      if (disposed || closing) return;
      closing = true;
      window.clearTimeout(timer.current);
      try {
        try {
          await saves.flush();
        } catch (e) {
          setError(String(e));
          if (
            !(await confirm(`Could not save your settings. ` + String(e) + " Close and discard unsaved changes?", {
              title: "Unsaved settings",
              kind: "warning",
              okLabel: "Discard and close",
              cancelLabel: "Keep editing",
            }))
          )
            return;
        }
        await api.closeLauncher();
      } catch (e) {
        setError(String(e));
      } finally {
        closing = false;
      }
    };
    const handlers = [
      listen<StateEvent>("app-state", ({ payload }) => {
        if (!disposed) setStates((prev) => ({ ...prev, [payload.id]: payload }));
      }),
      listen<string>("runner-error", ({ payload }) => {
        if (!disposed) setError(payload);
      }),
      getCurrentWindow().onCloseRequested((event) => {
        event.preventDefault();
        void close();
      }),
    ];
    void Promise.all(handlers)
      .then(() => {
        if (!disposed) return refresh();
      })
      .catch((e) => setError(String(e)));
    return () => {
      disposed = true;
      window.clearTimeout(timer.current);
      handlers.forEach((h) => void h.then((unlisten) => unlisten()).catch(() => {}));
    };
  }, [refresh, saves]);
  return {
    configError,
    loaded,
    compose,
    apps,
    groups,
    profiles,
    states,
    error,
    setError,
    refresh,
    run,
    edit,
    flush: saves.flush,
  };
}
