import { lazy, Suspense, useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { isActive, type App, type LaunchConfig, type Profile, type StateEvent } from "../api";
import type { Ports } from "../usePorts";
import CrashNotice, { useCrashCause } from "./CrashNotice";
import ProfilePicker from "./ProfilePicker";
import { ServicesLine, ServicesMenu, useServices, type Docker } from "./Services";
import Settings from "./Settings";
import { Icon, Mark, STATE_LABEL } from "./ui";

const ConsoleView = lazy(() => import("./ConsoleView"));
const ShellView = lazy(() => import("./ShellView"));

interface Props {
  app: App;
  profiles: Profile[];
  configId: string | null;
  states: Record<string, StateEvent>;
  compose: Record<string, string>;
  docker: Docker;
  ports: Ports;
  onError: (msg: string) => void;
  flush: () => Promise<void>;
  onSave: (a: App) => void;
  onStart: (configId: string) => void;
  onStop: (configId: string) => void;
  onRestart: (configId: string) => void;
  /** Change the port of a configuration and run it. */
  onRunOnPort: (configId: string, port: number) => void;
  onPorts: () => void;
  onAddConfig: () => void;
  onRemoveConfig: (configId: string) => void;
}

type Tab = "console" | "terminal" | "settings";
const TABS: { id: Tab; name: string; title?: string }[] = [
  { id: "console", name: "Console" },
  { id: "terminal", name: "Terminal", title: "Open a one-off terminal in this configuration's folder" },
  { id: "settings", name: "Settings" },
];

/** `localhost:8080/path`, with the host dropped in narrow windows. */
function Address({ url }: { url: string }) {
  let host = "";
  let rest = url;
  try {
    const u = new URL(url);
    const path = u.pathname === "/" ? "" : u.pathname;
    [host, rest] = u.port ? [u.hostname, `:${u.port}${path}`] : ["", u.hostname + path];
  } catch {
    /* show it as printed */
  }
  return (
    <button className="ar-link" title={`Open ${url} in the browser`} onClick={() => void openUrl(url)}>
      <span>
        <span className="ar-wide">{host}</span>
        {rest}
      </span>
      <Icon name="external" />
    </button>
  );
}

export default function AppView(p: Props) {
  const config = p.app.configs.find((c) => c.id === p.configId) ?? p.app.configs[0];
  if (!config)
    return (
      <div className="ar-message-page">
        <div className="ar-lead">
          <h1 className="title">{p.app.name} has nothing to run yet</h1>
          <p className="ar-muted">Add a configuration for each part you want to start from here.</p>
        </div>
        <button className="ar-btn primary" onClick={p.onAddConfig}>
          <Icon name="plus" />
          Add configuration
        </button>
      </div>
    );
  return <ConfigView {...p} config={config} />;
}

function ConfigView(p: Props & { config: LaunchConfig }) {
  const { app, config } = p;
  const [tab, setTab] = useState<Tab>("console");
  // Config whose folder the one-off terminal is open in; the shell stays alive while other tabs are shown.
  const [shellFor, setShellFor] = useState<string | null>(null);
  const [tools, setTools] = useState<HTMLElement | null>(null);

  const cs = p.states[config.id];
  const st = cs?.state ?? "stopped";
  const active = isActive(st);
  const profile = p.profiles.find((x) => x.id === config.profileId);
  const file = p.compose[config.id];
  const services = useServices({
    flush: p.flush,
    configId: config.id,
    file,
    docker: p.docker,
    onError: p.onError,
  });
  const cause = useCrashCause(config, cs, p.ports);
  const setConfig = (c: LaunchConfig) =>
    p.onSave({ ...app, configs: app.configs.map((x) => (x.id === c.id ? c : x)) });

  // The terminal belongs to one configuration: leave it when another one is opened.
  const shown: Tab = tab === "terminal" && shellFor !== config.id ? "console" : tab;
  useEffect(() => {
    if (shown !== tab) setTab(shown);
  }, [shown, tab]);

  const open = (next: Tab) => {
    if (next !== "terminal") return setTab(next);
    void p
      .flush()
      .then(() => {
        setShellFor(config.id);
        setTab("terminal");
      })
      .catch((e) => p.onError(String(e)));
  };

  return (
    <>
      <header className="ar-head">
        <div className="ar-head-id">
          <Mark state={st} />
          <h1 className="title" title={`${app.name} / ${config.name}`}>
            {config.name}
          </h1>
          <span className="ar-state" data-state={st}>
            {st === "crashed" && cs?.exitCode != null ? (
              <>
                Crashed<span className="ar-wide">, exit code {cs.exitCode}</span>
              </>
            ) : (
              STATE_LABEL[st]
            )}
          </span>
          {cs?.url && active && <Address url={cs.url} />}
        </div>
        <div className="ar-head-actions">
          {file && <ServicesMenu services={services} />}
          {profile?.fields.some((f) => f.key === "profiles" && f.kind === "multiselect") && (
            <ProfilePicker config={config} onChange={setConfig} />
          )}
          {active && (
            <button
              className="ar-btn"
              aria-label={`Restart ${config.name}`}
              title="Restart"
              onClick={() => p.onRestart(config.id)}
            >
              <Icon name="restart" />
              <span className="ar-wide">Restart</span>
            </button>
          )}
          {active ? (
            <button className="ar-btn" disabled={st === "stopping"} onClick={() => p.onStop(config.id)}>
              <Icon name="stop" />
              Stop
            </button>
          ) : (
            <button className={`ar-btn ${cause ? "" : "primary"}`.trim()} onClick={() => p.onStart(config.id)}>
              <Icon name="play" />
              Run
            </button>
          )}
        </div>
        <div className="ar-head-meta">
          <span>{profile?.name ?? config.profileId}</span>
          <span title={app.path}>
            <Icon name="folder" />
            {config.folder || "App folder"}
          </span>
          {file && <ServicesLine services={services} />}
        </div>
      </header>

      <div className="ar-toolbar">
        <nav className="ar-tabs" aria-label="View">
          {TABS.map((t) => (
            <button
              key={t.id}
              className="ar-tab"
              title={t.title}
              aria-current={shown === t.id ? "page" : undefined}
              onClick={() => open(t.id)}
            >
              {t.name}
            </button>
          ))}
        </nav>
        <div className="ar-tools" ref={setTools} />
      </div>

      {cause && shown === "console" && (
        <div className="ar-messages inset">
          <CrashNotice
            config={config}
            cause={cause}
            ports={p.ports}
            onRun={() => p.onStart(config.id)}
            onRunOn={(port) => p.onRunOnPort(config.id, port)}
            onSettings={() => setTab("settings")}
            onPorts={p.onPorts}
          />
        </div>
      )}

      <Suspense fallback={null}>
        {shellFor && (
          <ShellView
            key={shellFor}
            appId={app.id}
            configId={shellFor}
            tools={tools}
            hidden={shown !== "terminal"}
            onClose={() => {
              setShellFor(null);
              setTab("console");
            }}
          />
        )}
        {shown === "console" && (
          <ConsoleView key={config.id} appId={config.id} state={cs} tools={tools} onError={p.onError} />
        )}
      </Suspense>
      {shown === "settings" &&
        (profile ? (
          <Settings
            key={config.id}
            app={app}
            config={config}
            profile={profile}
            running={active}
            ports={p.ports}
            onChange={setConfig}
            onRestart={() => p.onRestart(config.id)}
            onRemove={app.configs.length > 1 ? () => p.onRemoveConfig(config.id) : undefined}
          />
        ) : (
          <div className="ar-page">
            <p>This version of AppRunner does not know the type “{config.profileId}”.</p>
          </div>
        ))}
    </>
  );
}
