import { useCallback, useMemo, useState } from "react";
import { api, type App, type PortOverview, type Profile, type StateEvent } from "./api";
import { configuredPort, portField, portHolder, portIssues, type LivePort } from "./ports";
import { usePoll } from "./usePoll";

const NO_ROWS: PortOverview["rows"] = [];

function urlPort(url: string): number {
  try {
    return Number(new URL(url).port);
  } catch {
    return 0;
  }
}

export function usePorts(
  apps: App[],
  profiles: Profile[],
  states: Record<string, StateEvent>,
  compose: Record<string, string>,
  visible: boolean,
  dockerRunning: boolean,
) {
  const [result, setResult] = useState<PortOverview | null>();
  const load = useCallback(
    (manual: boolean) => api.portsOverview(manual, visible && dockerRunning),
    [dockerRunning, visible],
  );
  const revision = useMemo(() => ({ states, compose }), [states, compose]);
  const refresh = usePoll(load, setResult, visible ? 5000 : 60000, revision);
  const rows = result?.rows ?? NO_ROWS;

  const configs = useMemo(
    () => new Map(apps.flatMap((app) => app.configs.map((config) => [config.id, { app, config }] as const))),
    [apps],
  );
  /** Setting to change to move a configuration to another port. */
  const fieldOf = useCallback(
    (id: string) => {
      const found = configs.get(id);
      return found && portField(found.config, profiles.find((x) => x.id === found.config.profileId));
    },
    [configs, profiles],
  );
  /** Edited settings first: they are newer than the last overview. */
  const portOf = useCallback(
    (id: string) => {
      const found = configs.get(id);
      const own =
        found && configuredPort(found.config, profiles.find((x) => x.id === found.config.profileId));
      return own ?? rows.find((r) => r.id === id)?.port ?? null;
    },
    [configs, profiles, rows],
  );
  const live = useMemo(() => {
    const found: LivePort[] = [];
    for (const [id, { config }] of configs) {
      const state = states[id];
      const port = state?.state === "running" && state.url ? urlPort(state.url) : 0;
      if (port) found.push({ id, name: config.name, port });
    }
    return found;
  }, [configs, states]);
  /** Every port in use or claimed by a configuration, so that a fix does not cause the next conflict. */
  const claimed = useCallback(
    (exceptId?: string): ReadonlySet<number> =>
      new Set([
        ...rows.filter((r) => r.id !== exceptId).flatMap((r) => (r.port === null ? r.actual : [r.port, ...r.actual])),
        ...live.filter((l) => l.id !== exceptId).map((l) => l.port),
        ...[...configs.keys()].filter((id) => id !== exceptId).flatMap((id) => portOf(id) ?? []),
      ]),
    [rows, live, configs, portOf],
  );
  const issues = useMemo(() => portIssues(rows, (id) => !!fieldOf(id)), [rows, fieldOf]);
  return {
    rows,
    issues,
    fieldOf,
    portOf,
    claimed,
    holderOf: (port: number, exceptId?: string) => portHolder(rows, port, exceptId, live),
    loading: result === undefined,
    available: result?.inventoryAvailable ?? false,
    dockerUnknown: result?.dockerUnknown ?? [],
    refresh,
  };
}

export type Ports = ReturnType<typeof usePorts>;
