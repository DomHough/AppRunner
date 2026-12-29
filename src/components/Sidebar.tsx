import { combinedState, isActive, type App, type Group, type RunState, type StateEvent } from "../api";
import GitStatus from "./GitStatus";
import { Icon, IconButton, Mark, STATE_LABEL } from "./ui";

interface Props {
  apps: App[];
  groups: Group[];
  states: Record<string, StateEvent>;
  /** Port of each configuration, when one is known. */
  portOf: (configId: string) => number | null;
  /** Number of port conflicts. */
  conflicts: number;
  portsOpen: boolean;
  /** Null while the Ports view is open. */
  selectedConfigId: string | null;
  onPorts: () => void;
  onSelect: (appId: string, configId: string | null) => void;
  onAdd: () => void;
  onAddConfig: (a: App) => void;
  onAppSettings: (a: App) => void;
  onNewGroup: () => void;
  onEditGroup: (g: Group) => void;
  onStartConfig: (id: string) => void;
  onStopConfig: (id: string) => void;
  onStartApp: (id: string) => void;
  onStopApp: (id: string) => void;
  onStartGroup: (id: string) => void;
  onStopGroup: (id: string) => void;
  onError: (msg: string) => void;
}

export default function Sidebar(p: Props) {
  const stateOf = (id: string): RunState => p.states[id]?.state ?? "stopped";
  const configCount = p.apps.reduce((n, a) => n + a.configs.length, 0);
  return (
    <aside className="ar-sidebar" aria-label="Apps">
      <div className="ar-sidebar-scroll">
        <div className={`ar-row ${p.portsOpen ? "selected" : ""}`.trim()}>
          <button className="ar-row-main flush" aria-current={p.portsOpen ? "page" : undefined} onClick={p.onPorts}>
            <Icon name="ports" />
            <span className="ar-row-name">Ports</span>
            {p.conflicts > 0 && (
              <span className="ar-badge red">
                {p.conflicts} {p.conflicts === 1 ? "conflict" : "conflicts"}
              </span>
            )}
          </button>
        </div>

        {p.groups.length > 0 && <h2>Groups</h2>}
        {p.groups.map((g) => {
          const name = g.name || "Untitled group";
          const states = g.configIds.map(stateOf);
          const active = states.filter(isActive).length;
          return (
            <div className="ar-row" key={g.id}>
              <button className="ar-row-main flush" title={`Edit ${name}`} onClick={() => p.onEditGroup(g)}>
                <Mark state={combinedState(states)} />
                <span className="ar-row-name">{name}</span>
                <span className="ar-row-meta">
                  {active === 0
                    ? "Stopped"
                    : active === states.length
                      ? `${active} running`
                      : `${active} of ${states.length}`}
                </span>
              </button>
              {active < states.length && (
                <IconButton label={`Run ${name}`} icon="play" className="run" onClick={() => p.onStartGroup(g.id)} />
              )}
              {active > 0 && <IconButton label={`Stop ${name}`} icon="stop" onClick={() => p.onStopGroup(g.id)} />}
            </div>
          );
        })}

        <h2>Apps</h2>
        {p.apps.length === 0 && <p className="ar-hint">Apps you add appear here.</p>}
        {p.apps.map((a, index) => {
          const active = a.configs.filter((c) => isActive(stateOf(c.id))).length;
          const many = a.configs.length > 1;
          return (
            <section className="ar-app" key={a.id} aria-label={a.name} style={index === 0 ? { marginTop: 0 } : undefined}>
              <div className="ar-app-head">
                <button className="name" title={a.path} onClick={() => p.onSelect(a.id, a.configs[0]?.id ?? null)}>
                  {a.name}
                </button>
                {many && active < a.configs.length && (
                  <IconButton
                    label={`Run all in ${a.name}`}
                    icon="play-all"
                    className="run"
                    onClick={() => p.onStartApp(a.id)}
                  />
                )}
                {many && active > 0 && (
                  <IconButton label={`Stop all in ${a.name}`} icon="stop" onClick={() => p.onStopApp(a.id)} />
                )}
                <IconButton label={`Add configuration to ${a.name}`} icon="plus" onClick={() => p.onAddConfig(a)} />
                <IconButton label={`${a.name} settings`} icon="settings" onClick={() => p.onAppSettings(a)} />
              </div>
              <GitStatus appId={a.id} running={active > 0} onError={p.onError} />
              {a.configs.map((c) => {
                const state = stateOf(c.id);
                const port = p.portOf(c.id);
                const selected = c.id === p.selectedConfigId;
                const steady = state === "running" || state === "stopped";
                return (
                  <div key={c.id} className={`ar-row ${selected ? "selected" : ""}`.trim()}>
                    <button
                      className="ar-row-main"
                      aria-current={selected ? "page" : undefined}
                      aria-label={`${c.name}, ${STATE_LABEL[state].toLowerCase()}`}
                      title={c.name}
                      onClick={() => p.onSelect(a.id, c.id)}
                    >
                      <Mark state={state} />
                      <span className="ar-row-name">{c.name}</span>
                      {steady ? (
                        port !== null && <span className="ar-row-meta port">{port}</span>
                      ) : (
                        <span className="ar-row-meta" data-state={state === "stopping" ? "starting" : state}>
                          {STATE_LABEL[state]}
                        </span>
                      )}
                    </button>
                    {isActive(state) ? (
                      <IconButton
                        label={`Stop ${c.name}`}
                        icon="stop"
                        disabled={state === "stopping"}
                        onClick={() => p.onStopConfig(c.id)}
                      />
                    ) : (
                      <IconButton
                        label={`Run ${c.name}`}
                        icon="play"
                        className="run"
                        onClick={() => p.onStartConfig(c.id)}
                      />
                    )}
                  </div>
                );
              })}
            </section>
          );
        })}
      </div>
      {p.apps.length > 0 && (
        <div className="ar-sidebar-foot">
          <button className="ar-btn quiet" onClick={p.onAdd}>
            <Icon name="plus" />
            Add app
          </button>
          <button
            className="ar-btn quiet"
            onClick={p.onNewGroup}
            disabled={configCount < 2}
            title={configCount < 2 ? "A group needs at least two configurations" : undefined}
          >
            New group
          </button>
        </div>
      )}
    </aside>
  );
}
