import type { PortRow, RunState } from "../api";
import type { Ports } from "../usePorts";
import MovePort from "./MovePort";
import { Icon, Mark, Notice, STATE_LABEL } from "./ui";

interface Props {
  ports: Ports;
  stateOf: (configId: string) => RunState;
  onMove: (configId: string, port: number) => void;
  onOpen: (configId: string) => void;
}

/** Where the port is set, in the words of the Settings form. */
function Source({ row, own }: { row: PortRow; own: boolean }) {
  const source = row.source;
  if (!source) return null;
  if (own && (source === "launch argument" || source.endsWith(" env"))) return <>Port field</>;
  if (source === "launch argument") return <>Launch argument</>;
  if (source.endsWith(" env"))
    return (
      <>
        <code>{source.slice(0, -4)}</code> variable
      </>
    );
  return <code>{source}</code>;
}

export default function PortsView({ ports, stateOf, onMove, onOpen }: Props) {
  const { rows, issues, loading, available, dockerUnknown } = ports;
  const sorted = [...rows].sort(
    (a, b) => (a.port ?? 1e6) - (b.port ?? 1e6) || a.app.localeCompare(b.app) || a.name.localeCompare(b.name),
  );
  const state = (r: PortRow): RunState =>
    r.kind === "app" ? stateOf(r.id) : r.running ? "running" : "stopped";
  return (
    <>
      <header className="ar-head keep-meta">
        <div className="ar-head-id">
          <h1 className="title">Ports</h1>
        </div>
        <div className="ar-head-actions">
          <button className="ar-btn" onClick={ports.refresh}>
            <Icon name="refresh" />
            Refresh
          </button>
        </div>
        <div className="ar-head-meta">
          <span>What each configuration declares, and what is listening now</span>
          {!loading && !available && <span className="warn-text">Listener data unavailable</span>}
          {!loading && available && issues.length === 0 && <span>No detected conflicts</span>}
        </div>
      </header>
      <div className="ar-page">
        {!available && !loading && (
          <Notice tone="amber">
            Only declared ports can be compared. Live listeners could not be verified.
          </Notice>
        )}
        {issues.map((issue) => (
          <Notice
            key={issue.key}
            tone={issue.tone}
            actions={
              <>
                {issue.move && (
                  <MovePort
                    from={issue.port}
                    claimed={ports.claimed()}
                    label={(port) => `Move ${issue.move!.name} to ${port}`}
                    onMove={(port) => onMove(issue.move!.id, port)}
                  />
                )}
                {issue.open && (
                  <button className="ar-btn small quiet" onClick={() => onOpen(issue.open!.id)}>
                    Open {issue.open.name}
                  </button>
                )}
              </>
            }
          >
            <strong>{issue.title}</strong>
            <br />
            {issue.detail}
          </Notice>
        ))}
        {rows.length === 0 ? (
          <p className="ar-muted">{loading ? "Reading ports…" : "No apps yet."}</p>
        ) : (
          <div className="ports-scroll">
            <table className="ar-table ports-table">
              <thead>
                <tr>
                  <th scope="col" style={{ width: "12%" }}>
                    Port
                  </th>
                  <th scope="col" style={{ width: "33%" }}>
                    Used by
                  </th>
                  <th scope="col" style={{ width: "15%" }}>
                    Status
                  </th>
                  <th scope="col" style={{ width: "14%" }}>
                    Listening on
                  </th>
                  <th scope="col" style={{ width: "26%" }}>
                    Declared in
                  </th>
                </tr>
              </thead>
              <tbody>
                {sorted.map((r) => {
                  const tone = r.conflicts.some((c) => c.type !== "different")
                    ? "conflict"
                    : r.conflicts.length
                      ? "mismatch"
                      : "";
                  const s = state(r);
                  return (
                    <tr key={r.id}>
                      <td className={`${r.port === null ? "" : "port"} ${tone}`.trim()}>
                        {r.port ?? <span className="ar-muted">Not set</span>}
                      </td>
                      <td className={tone}>
                        {r.name}{" "}
                        <span className="ar-muted">
                          {r.app}
                          {r.kind === "docker" ? ", Docker" : ""}
                        </span>
                      </td>
                      <td className={tone}>
                        {dockerUnknown.includes(r.id) ? (
                          <span className="ar-muted">Unknown</span>
                        ) : (
                          <span className="ar-status">
                            <Mark state={s} />
                            {STATE_LABEL[s]}
                          </span>
                        )}
                      </td>
                      <td className={`port ${tone}`.trim()}>
                        {available ? r.actual.join(", ") : <span className="ar-muted">Unknown</span>}
                      </td>
                      <td className={tone}>
                        <Source row={r} own={!!ports.fieldOf(r.id)} />
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </>
  );
}
