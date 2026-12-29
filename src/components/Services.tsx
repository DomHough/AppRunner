import { useCallback, useState } from "react";
import { api, type ComposeInfo, type DockerStatus } from "../api";
import { usePoll } from "../usePoll";
import { Icon, Mark, Menu } from "./ui";

export interface Docker {
  status: DockerStatus | null;
  starting: boolean;
  start: () => void;
}

interface Options {
  flush: () => Promise<void>;
  configId: string;
  /** Compose file of the configuration, or undefined when it needs no services. */
  file: string | undefined;
  docker: Docker;
  onError: (msg: string) => void;
}

/** Compose services a configuration depends on, and how to start and stop them. */
export function useServices({ flush, configId, file, docker, onError }: Options) {
  // Results belong to one configuration, so another one never shows them while its own are loading.
  const key = `${configId}:${file}`;
  const [loaded, setLoaded] = useState<{ key: string; info: ComposeInfo | null } | null>(null);
  const [working, setWorking] = useState<{ key: string; kind: "up" | "stop" } | null>(null);
  const info = loaded?.key === key ? loaded.info : null;
  const busy = working?.key === key ? working.kind : null;
  const load = useCallback(
    async () => (file ? api.composeInfo(configId, file) : null),
    [configId, file],
  );
  const dockerUp = docker.status === "running";
  const apply = useCallback((next: ComposeInfo | null) => setLoaded({ key, info: next }), [key]);
  usePoll<ComposeInfo | null>(load, apply, file && dockerUp && !busy ? 10000 : null, file);

  const act = async (kind: "up" | "stop") => {
    if (!file) return;
    setWorking({ key, kind });
    try {
      await flush();
      await (kind === "up" ? api.composeUp(configId, file) : api.composeStop(configId, file));
    } catch (e) {
      onError(String(e));
    } finally {
      setWorking(null);
    }
  };
  return { info: dockerUp ? info : null, busy, act, docker, dockerUp, file };
}

type State = ReturnType<typeof useServices>;

const sorted = ({ info }: State) =>
  (info?.services ?? []).map((name) => ({ name, running: info!.running.includes(name) }));

function summary(s: State): string {
  if (!s.dockerUp) return "Services need Docker";
  if (s.busy) return s.busy === "up" ? "Starting services…" : "Stopping services…";
  if (!s.info) return "Service status unavailable";
  const all = sorted(s);
  if (!all.length) return "No services running";
  const running = all.filter((x) => x.running);
  if (all.length > 3) return `${running.length} of ${all.length} services running`;
  const part = (on: boolean) => {
    const names = all.filter((x) => x.running === on).map((x) => x.name);
    return names.length ? `${names.join(", ")} ${on ? "running" : "stopped"}` : "";
  };
  return [part(true), part(false)].filter(Boolean).join(", ");
}

/** What can be done now: start, stop, or start Docker first. */
function actions(s: State) {
  if (!s.dockerUp)
    return s.docker.status === "stopped" || s.docker.starting
      ? [
          {
            label: s.docker.starting ? "Docker starting…" : "Start Docker",
            disabled: s.docker.starting,
            run: s.docker.start,
          },
        ]
      : [];
  const running = s.info?.running.length ?? 0;
  const known = s.info?.services.length ?? 0;
  return [
    ...(!known || running < known
      ? [{ label: "Start services", disabled: s.busy !== null, run: () => void s.act("up") }]
      : []),
    ...(running ? [{ label: "Stop services", disabled: s.busy !== null, run: () => void s.act("stop") }] : []),
  ];
}

/** One line for the header of a wide window. */
export function ServicesLine({ services: s }: { services: State }) {
  return (
    <>
      <span title={`From ${s.file}`}>
        <Icon name="services" />
        {summary(s)}
      </span>
      {actions(s).map((a) => (
        <button key={a.label} className="ar-link" disabled={a.disabled} onClick={a.run}>
          {a.label}
        </button>
      ))}
    </>
  );
}

/** The same behind one button, for narrow windows where the header has a single row. */
export function ServicesMenu({ services: s }: { services: State }) {
  return (
    <span className="ar-narrow">
      <Menu
        label="Services"
        button={(props) => (
          <button className="ar-btn" aria-label={`Services: ${summary(s)}`} title={summary(s)} {...props}>
            <Icon name="services" />
          </button>
        )}
      >
        {(close) => (
          <>
            <h3>Services from {s.file}</h3>
            {sorted(s).map((x) => (
              <div key={x.name} className="ar-menu-item">
                <Mark state={x.running ? "running" : "stopped"} />
                {x.name}
                <span className="ar-row-meta">{x.running ? "Running" : "Stopped"}</span>
              </div>
            ))}
            {!s.info && <p className="ar-hint">{summary(s)}</p>}
            {actions(s).length > 0 && <hr />}
            {actions(s).map((a) => (
              <button
                key={a.label}
                className="ar-menu-item"
                disabled={a.disabled}
                onClick={() => {
                  close();
                  a.run();
                }}
              >
                {a.label}
              </button>
            ))}
          </>
        )}
      </Menu>
    </span>
  );
}
