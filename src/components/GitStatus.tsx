import { useEffect, useState } from "react";
import { api, type GitBranches, type GitInfo } from "../api";
import { useGit } from "../useGit";
import { Icon } from "./ui";

interface Props {
  appId: string;
  /** Any of the app's configurations is running: switching branches is blocked; pulling is allowed (hot reload picks changes up). */
  running: boolean;
  onError: (msg: string) => void;
}

/** Short state of the branch against its upstream; the tooltip has the details. */
function summary(info: GitInfo): string {
  if (info.detached) return "Detached";
  if (!info.upstream) return "No upstream";
  if (info.ahead && info.behind) return `${info.ahead} ahead, ${info.behind} behind`;
  if (info.behind) return `${info.behind} behind`;
  if (info.ahead) return `${info.ahead} ahead`;
  return info.fetchFailed ? "Offline" : "Up to date";
}

/** Branch of an app and whether it is up to date with its upstream. */
export default function GitStatus({ appId, running, onError }: Props) {
  const { info, busy, refresh } = useGit(appId);
  const [branches, setBranches] = useState<GitBranches | null>(null);
  const [working, setWorking] = useState<"switch" | "pull" | null>(null);
  const ok = info?.state === "ok";
  const branch = info?.branch;
  useEffect(() => {
    if (!ok) return;
    api
      .gitBranches(appId)
      .then(setBranches)
      .catch(() => setBranches(null));
  }, [appId, ok, branch]);

  const act = async (kind: "switch" | "pull", f: () => Promise<unknown>) => {
    setWorking(kind);
    try {
      await f();
    } catch (e) {
      onError(`Git: ${String(e)}`);
    } finally {
      setWorking(null);
      void refresh();
    }
  };

  if (!info || info.state === "notrepo") return null;
  if (info.state === "missing") return <p className="ar-hint">Install Git to see branches</p>;

  const name = info.branch ?? (info.detached ? "detached HEAD" : "(no commits)");
  const tip = [
    name,
    info.upstream ? `Tracking ${info.upstream}` : "This branch has no upstream",
    info.fetchFailed ? "Could not reach the remote; counts may be out of date" : "",
    info.dirty ? "Uncommitted changes" : "",
  ]
    .filter(Boolean)
    .join("\n");
  const canPull = !!info.upstream && info.behind > 0 && !info.ahead;

  return (
    <div className="ar-git">
      <span className={`branch ${branches && !info.detached ? "" : "fixed"}`.trim()} title={tip}>
        <Icon name="branch" />
        <span>{working === "switch" ? "Switching…" : name}</span>
        {info.dirty && <span aria-label="Uncommitted changes">*</span>}
        {branches && !info.detached && (
          <select
            aria-label={`Branch ${name}`}
            value={info.branch ?? ""}
            disabled={!!working || running}
            title={running ? `${tip}\nStop the running configurations to switch branch` : `${tip}\nSwitch branch`}
            onChange={(e) => {
              const next = e.target.value;
              if (next && next !== info.branch) void act("switch", () => api.gitCheckout(appId, next));
            }}
          >
            <optgroup label="Local">
              {branches.local.map((b) => (
                <option key={b} value={b}>
                  {b}
                </option>
              ))}
            </optgroup>
            {branches.remote.length > 0 && (
              <optgroup label="Remote (creates a local branch)">
                {branches.remote.map((b) => (
                  <option key={b} value={b}>
                    {b}
                  </option>
                ))}
              </optgroup>
            )}
          </select>
        )}
      </span>
      {canPull ? (
        <button
          className="ar-btn small quiet"
          disabled={!!working || busy}
          aria-label={`Pull ${info.behind} ${info.behind === 1 ? "commit" : "commits"}`}
          title={
            running
              ? "Fast-forward to the latest. Running apps with hot reload will pick the changes up; others need a restart."
              : "Fast-forward to the latest"
          }
          onClick={() => void act("pull", () => api.gitPull(appId))}
        >
          <Icon name="pull" />
          <span>
            {working === "pull" ? (
              "Pulling…"
            ) : (
              <>
                <span className="ar-wide">Pull </span>
                {info.behind}
              </>
            )}
          </span>
        </button>
      ) : (
        <button
          className="ar-btn small quiet status"
          disabled={busy || !!working}
          title={`${tip}\nCheck for new commits`}
          onClick={() => void refresh()}
        >
          {busy ? "Checking…" : summary(info)}
        </button>
      )}
    </div>
  );
}
