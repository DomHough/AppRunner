import { useEffect, useState } from "react";
import { api, type LaunchConfig, type StateEvent } from "../api";
import { busyPort } from "../ports";
import type { Ports } from "../usePorts";
import MovePort from "./MovePort";
import { Notice } from "./ui";

export interface CrashCause {
  port: number;
  /** Nothing holds the port any more, so running again is enough. */
  free: boolean;
}

/** Why the last launch crashed, when that was a port another program holds. */
export function useCrashCause(config: LaunchConfig | undefined, state: StateEvent | undefined, ports: Ports) {
  const [found, setFound] = useState<(CrashCause & { id: string }) | null>(null);
  const id = config?.id;
  const crashed = state?.state === "crashed";
  const held = ports.rows.find((r) => r.id === id && r.conflicts.some((c) => c.type === "inUse"))?.port ?? null;

  useEffect(() => {
    if (!crashed || !id) return setFound(null);
    let live = true;
    void (async () => {
      const page = await api.readLog(id, "").catch(() => null);
      const port = (page && busyPort(page.data)) ?? held;
      const free = port !== null && (await api.portIsFree(port).catch(() => false));
      if (live) setFound(port === null ? null : { id, port, free });
    })();
    return () => {
      live = false;
    };
    // `state` changes with every launch, so a second crash is read again
  }, [id, crashed, state, held]);

  return crashed && found?.id === id ? found : null;
}

interface Props {
  config: LaunchConfig;
  cause: CrashCause;
  ports: Ports;
  onRun: () => void;
  onRunOn: (port: number) => void;
  onSettings: () => void;
  onPorts: () => void;
}

/** Cause of a crash with its fix, shown above the output. */
export default function CrashNotice({ config, cause, ports, onRun, onRunOn, onSettings, onPorts }: Props) {
  if (cause.free)
    return (
      <Notice
        tone="amber"
        actions={
          <button className="ar-btn small primary" onClick={onRun}>
            Run again
          </button>
        }
      >
        <strong>Port {cause.port} was in use</strong>
        <br />
        It is free now.
      </Notice>
    );
  const holder = ports.holderOf(cause.port, config.id);
  return (
    <Notice
      tone="red"
      actions={
        <>
          {ports.fieldOf(config.id) ? (
            <MovePort
              from={cause.port}
              claimed={ports.claimed()}
              label={(port) => `Run on port ${port}`}
              onMove={onRunOn}
            />
          ) : (
            <button className="ar-btn small" onClick={onSettings}>
              Open Settings
            </button>
          )}
          <button className="ar-btn small quiet" onClick={onPorts}>
            Open Ports
          </button>
        </>
      }
    >
      <strong>Port {cause.port} is already in use</strong>
      <br />
      {holder ? `${holder}.` : "Another program is using it."}
    </Notice>
  );
}
