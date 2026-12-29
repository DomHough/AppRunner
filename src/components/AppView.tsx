import { lazy, Suspense, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { combinedState, isActive, type App, type LaunchConfig, type Profile, type StateEvent } from "../api";
import Settings from "./Settings";
import ComposePanel from "./ComposePanel";
import type { useDocker } from "../useDocker";
import GitStatus from "./GitStatus";
import { useGit } from "../useGit";
import ProfilePicker from "./ProfilePicker";
import AddConfigDialog from "./AddConfigDialog";

const ConsoleView = lazy(() => import("./ConsoleView"));
const ShellView = lazy(() => import("./ShellView"));

interface Props {
  app: App;
  apps: App[];
  profiles: Profile[];
  configId: string | null;
  states: Record<string, StateEvent>;
  compose: Record<string, string>;
  docker: ReturnType<typeof useDocker>;
  onError: (msg: string) => void;
  onSelectConfig: (id: string) => void;
  flush: () => Promise<void>;
  onSave: (a: App) => void;
  onStart: (configId: string) => void;
  onStop: (configId: string) => void;
  onRestart: (configId: string) => void;
  onStartAll: () => void;
  onStopAll: () => void;
  onAddConfig: (folder: string, profileId?: string) => void;
  onRemoveConfig: (configId: string) => void;
  onRemoveApp: () => void;
}

export default function AppView(p: Props) {
  const [tab, setTab] = useState<"console" | "terminal" | "settings">("console");
  const [adding, setAdding] = useState(false);
  // Config whose folder the one-off terminal is open in; the shell stays alive while other tabs are shown.
  const [shellFor, setShellFor] = useState<string | null>(null);
  const draft = p.app;
  const setDraft = p.onSave;
  const git = useGit(p.app.id);

  const config: LaunchConfig | undefined = draft.configs.find((c) => c.id === p.configId) ?? draft.configs[0];
  const stateOf = (id: string) => p.states[id]?.state ?? "stopped";
  const appState = combinedState(draft.configs.map((c) => p.states[c.id]?.state));
  const setConfig = (c: LaunchConfig) =>
    setDraft({ ...draft, configs: draft.configs.map((x) => (x.id === c.id ? c : x)) });

  const cs = config ? p.states[config.id] : undefined;
  const st = cs?.state ?? "stopped";
  const active = isActive(st);
  const label = st === "crashed" ? `crashed (exit ${cs?.exitCode})` : st;
  const profile = config && p.profiles.find((x) => x.id === config.profileId);

  return (
    <div className="appview">
      <header className="app-header">
        <div>
          <h1>{draft.name}</h1>
          <div className="sub">
            <GitStatus
              info={git.info}
              busy={git.busy}
              appId={draft.id}
              running={isActive(appState)}
              onRefresh={git.refresh}
              onError={p.onError}
            />
          </div>
          {config && (
            <div className="sub">
              <span className={`dot ${st}`} /> {config.name}: {label}
              {cs?.url && st !== "stopped" && (
                <a
                  href="#"
                  onClick={(e) => {
                    e.preventDefault();
                    void openUrl(cs.url!);
                  }}
                >
                  {cs.url}
                </a>
              )}
            </div>
          )}
        </div>
        {config && (
          <div className="actions">
            {cs?.url && st === "running" && <button onClick={() => void openUrl(cs.url!)}>Open in browser</button>}
            {profile?.fields.some((f) => f.key === "profiles" && f.kind === "multiselect") && (
              <ProfilePicker compact config={config} onChange={setConfig} />
            )}
            <button
              disabled={!active}
              onClick={() => {
                p.onRestart(config.id);
              }}
            >
              Restart
            </button>
            {active ? (
              <button className="danger" disabled={st === "stopping"} onClick={() => p.onStop(config.id)}>
                Stop
              </button>
            ) : (
              <button
                className="primary"
                onClick={() => {
                  p.onStart(config.id);
                }}
              >
                Run
              </button>
            )}
          </div>
        )}
      </header>
      <nav className="tabs config-tabs">
        {draft.configs.map((c) => (
          <button
            key={c.id}
            className={c.id === config?.id ? "active" : ""}
            onClick={() => {
              if (tab === "terminal" && c.id !== shellFor) setTab("console");
              p.onSelectConfig(c.id);
            }}
          >
            <span className={`dot ${stateOf(c.id)}`} /> {c.name}
            {p.compose[c.id] && (
              <span className="badge" title={`Uses ${p.compose[c.id]}`}>
                docker
              </span>
            )}
          </button>
        ))}
        <button title="Add launch configuration" onClick={() => setAdding(true)}>
          +
        </button>
        <span className="grow" />
        {draft.configs.length > 1 && (
          <>
            {isActive(appState) && <button onClick={p.onStopAll}>Stop all</button>}
            <button
              className="go"
              onClick={() => {
                p.onStartAll();
              }}
            >
              Run all
            </button>
          </>
        )}
      </nav>
      {config && p.compose[config.id] && (
        <ComposePanel
          key={config.id + config.folder}
          flush={p.flush}
          configId={config.id}
          file={p.compose[config.id]}
          dockerStatus={p.docker.status}
          dockerStarting={p.docker.starting}
          onStartDocker={p.docker.start}
          onError={p.onError}
        />
      )}
      <nav className="tabs">
        <button className={tab === "console" ? "active" : ""} onClick={() => setTab("console")}>
          Console
        </button>
        <button
          className={tab === "terminal" ? "active" : ""}
          onClick={() =>
            void p
              .flush()
              .then(() => {
                setTab("terminal");
                if (config) setShellFor(config.id);
              })
              .catch((e) => p.onError(String(e)))
          }
          title="Open a one-off terminal in this app's folder"
        >
          Terminal
        </button>
        <button className={tab === "settings" ? "active" : ""} onClick={() => setTab("settings")}>
          Settings
        </button>
      </nav>
      <div className="tab-body">
        <Suspense fallback={<p className="note">Loading console…</p>}>
          {shellFor && (
            <div className="shell-pane" style={{ display: tab === "terminal" ? "flex" : "none" }}>
              <ShellView
                key={shellFor}
                appId={draft.id}
                configId={shellFor}
                onClose={() => {
                  setShellFor(null);
                  setTab("console");
                }}
              />
            </div>
          )}
          {!config ? (
            <p className="note">This app has no launch configurations. Use + to add one.</p>
          ) : tab === "terminal" ? null : tab === "console" ? (
            <ConsoleView key={config.id} appId={config.id} state={cs} onError={p.onError} />
          ) : profile ? (
            <Settings
              key={config.id}
              app={draft}
              config={config}
              apps={p.apps}
              profile={profile}
              running={active}
              states={p.states}
              onApp={(patch) => setDraft({ ...draft, ...patch })}
              onChange={setConfig}
              onRemoveConfig={() => p.onRemoveConfig(config.id)}
              onRemoveApp={p.onRemoveApp}
            />
          ) : (
            <p className="note">Unknown profile “{config.profileId}”.</p>
          )}
        </Suspense>
      </div>
      {adding && (
        <AddConfigDialog
          app={draft}
          profiles={p.profiles}
          onCancel={() => setAdding(false)}
          onAdd={(folder, profileId) => {
            setAdding(false);
            p.onAddConfig(folder, profileId);
          }}
        />
      )}
    </div>
  );
}
