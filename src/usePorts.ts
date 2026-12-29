import { useCallback, useMemo, useState } from "react";
import { api, type PortOverview, type StateEvent } from "./api";
import { usePoll } from "./usePoll";

export function usePorts(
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
  const rows = result?.rows ?? [];
  const conflicts = rows.filter((row) => row.conflicts.length > 0).length;
  return {
    rows,
    loading: result === undefined,
    available: result?.inventoryAvailable ?? false,
    dockerUnknown: result?.dockerUnknown ?? [],
    conflicts,
    refresh,
  };
}
