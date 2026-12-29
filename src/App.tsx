import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type App as AppModel, type Group } from "./api";
import { useRunner } from "./useRunner";
import { useDocker } from "./useDocker";
import { usePorts } from "./usePorts";
import { withPort } from "./ports";
import AddConfigDialog from "./components/AddConfigDialog";
import AppSettingsDialog from "./components/AppSettingsDialog";
import AppView from "./components/AppView";
import GroupDialog from "./components/GroupDialog";
import PortsView from "./components/PortsView";
import Sidebar from "./components/Sidebar";
import StatusBar from "./components/StatusBar";
import { Icon, Notice } from "./components/ui";

export default function App() {
  const r = useRunner();
  const docker = useDocker(r.setError);
  const [selected, setSelected] = useState<string | null>(null);
  const [selectedConfig, setSelectedConfig] = useState<string | null>(null);
  const [view, setView] = useState<"apps" | "ports">("apps");
  const ports = usePorts(r.apps, r.profiles, r.states, r.compose, view === "ports", docker.status === "running");
  const [editingGroup, setEditingGroup] = useState<Group | null>(null);
  const [editingApp, setEditingApp] = useState<string | null>(null);
  const [addingTo, setAddingTo] = useState<string | null>(null);

  const appById = (id: string | null) => r.apps.find((a) => a.id === id) ?? null;
  const appOf = (configId: string) => r.apps.find((a) => a.configs.some((c) => c.id === configId)) ?? null;
  const app = appById(selected) ?? r.apps[0] ?? null;
  const configId = app?.configs.find((c) => c.id === selectedConfig)?.id ?? app?.configs[0]?.id ?? null;
  const select = (appId: string, cfgId: string | null) => {
    setView("apps");
    setSelected(appId);
    setSelectedConfig(cfgId);
  };
  const openConfig = (id: string) => {
    const owner = appOf(id);
    if (owner) select(owner.id, id);
  };

  const start = (id: string) => r.run(() => api.startConfig(id));
  const stop = (id: string) => r.run(() => api.stopConfig(id), false);

  /** Give a configuration another port; `run` saves the change before it starts anything. */
  const movePort = (id: string, port: number, then?: () => Promise<unknown>) => {
    const owner = appOf(id);
    const field = ports.fieldOf(id);
    if (!owner || !field) return;
    r.edit(withPort(owner, id, field, port));
    void r.run(async () => then?.());
  };

  const addApp = () =>
    r.run(async () => {
      const dir = await open({ directory: true, title: "Choose an app folder" });
      if (typeof dir !== "string") return;
      const added = await api.addApp(dir);
      await r.refresh();
      select(added.id, added.configs[0]?.id ?? null);
    });

  const removeApp = (a: AppModel) =>
    r.run(async () => {
      await api.removeApp(a.id);
      await r.refresh();
      setEditingApp(null);
      select("", null);
    });

  const addConfig = (a: AppModel, folder: string, profileId?: string) =>
    r.run(async () => {
      const c = await api.addConfig(a.id, folder, profileId);
      await r.refresh();
      select(a.id, c.id);
    });

  const removeConfig = (a: AppModel, id: string) =>
    r.run(async () => {
      await api.removeConfig(a.id, id);
      await r.refresh();
      setSelectedConfig(null);
    });

  const newGroup = () =>
    setEditingGroup({ id: `group-${Date.now().toString(36)}`, name: "", configIds: [], waitForReady: true });

  if (r.configError)
    return (
      <main className="ar-message-page" role="alert">
        <div className="ar-lead">
          <h1 className="title">Settings unavailable</h1>
          <p>{r.configError}</p>
        </div>
      </main>
    );

  const settingsApp = appById(editingApp);
  const targetApp = appById(addingTo);
  return (
    <div className="ar-window">
      <Sidebar
        apps={r.apps}
        groups={r.groups}
        states={r.states}
        portOf={ports.portOf}
        conflicts={ports.issues.length}
        portsOpen={view === "ports"}
        selectedConfigId={view === "ports" ? null : configId}
        onPorts={() => setView("ports")}
        onSelect={select}
        onAdd={addApp}
        onAddConfig={(a) => setAddingTo(a.id)}
        onAppSettings={(a) => setEditingApp(a.id)}
        onNewGroup={newGroup}
        onEditGroup={setEditingGroup}
        onStartConfig={start}
        onStopConfig={stop}
        onStartApp={(id) => r.run(() => api.startApp(id))}
        onStopApp={(id) => r.run(() => api.stopApp(id), false)}
        onStartGroup={(id) => r.run(() => api.startGroup(id))}
        onStopGroup={(id) => r.run(() => api.stopGroup(id), false)}
        onError={r.setError}
      />
      <main className="ar-main">
        {r.error && (
          <div className="ar-messages">
            <Notice
              tone="red"
              actions={
                <button className="ar-btn small quiet" onClick={() => r.setError(null)}>
                  Dismiss
                </button>
              }
            >
              {r.error}
            </Notice>
          </div>
        )}
        {view === "ports" ? (
          <PortsView
            ports={ports}
            stateOf={(id) => r.states[id]?.state ?? "stopped"}
            onMove={(id, port) => movePort(id, port)}
            onOpen={openConfig}
          />
        ) : app ? (
          <AppView
            key={`${app.id}:${app.configs.map((c) => c.id).join(",")}`}
            app={app}
            profiles={r.profiles}
            configId={configId}
            states={r.states}
            compose={r.compose}
            docker={docker}
            ports={ports}
            onError={r.setError}
            onSave={r.edit}
            flush={r.flush}
            onStart={start}
            onStop={stop}
            onRestart={(id) => r.run(() => api.restartConfig(id))}
            onRunOnPort={(id, port) => movePort(id, port, () => api.startConfig(id))}
            onPorts={() => setView("ports")}
            onAddConfig={() => setAddingTo(app.id)}
            onRemoveConfig={(id) => removeConfig(app, id)}
          />
        ) : (
          r.loaded && (
            <div className="ar-message-page">
              <div className="ar-lead">
                <h1 className="title">Add your first app</h1>
                <p className="ar-muted">
                  Choose a project folder. AppRunner looks inside and sets up what it recognizes. You can change
                  everything afterwards.
                </p>
              </div>
              <button className="ar-btn primary" onClick={addApp}>
                <Icon name="folder" />
                Choose a folder
              </button>
              <ul className="ar-list">
                <li>
                  <strong>Spring Boot</strong>
                  <span className="ar-muted">Found from pom.xml or build.gradle, with its ports and profiles</span>
                </li>
                <li>
                  <strong>TanStack Start</strong>
                  <span className="ar-muted">Found from package.json</span>
                </li>
                <li>
                  <strong>Anything else</strong>
                  <span className="ar-muted">A command, a Python module or a package script</span>
                </li>
              </ul>
            </div>
          )
        )}
      </main>
      <StatusBar flush={r.flush} onError={r.setError} docker={docker} />

      {settingsApp && (
        <AppSettingsDialog
          key={settingsApp.id}
          app={settingsApp}
          onCancel={() => setEditingApp(null)}
          onSave={(patch) => {
            r.edit({ ...settingsApp, ...patch });
            setEditingApp(null);
          }}
          onRemove={() => void removeApp(settingsApp)}
        />
      )}
      {targetApp && (
        <AddConfigDialog
          key={targetApp.id}
          app={targetApp}
          profiles={r.profiles}
          onCancel={() => setAddingTo(null)}
          onAdd={(folder, profileId) => {
            setAddingTo(null);
            void addConfig(targetApp, folder, profileId);
          }}
        />
      )}
      {editingGroup && (
        <GroupDialog
          group={editingGroup}
          apps={r.apps}
          isNew={!r.groups.some((g) => g.id === editingGroup.id)}
          onCancel={() => setEditingGroup(null)}
          onSave={(g) =>
            r.run(async () => {
              await api.saveGroup(g);
              await r.refresh();
              setEditingGroup(null);
            })
          }
          onDelete={(id) =>
            r.run(async () => {
              await api.removeGroup(id);
              await r.refresh();
              setEditingGroup(null);
            })
          }
        />
      )}
    </div>
  );
}
