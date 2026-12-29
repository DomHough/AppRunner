import { confirm } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import { api, type DockerStatus, type HostInfo, type ReleaseChannel, type RunState } from "../api";
import { useUpdate } from "../useUpdate";
import UpdateDialog from "./UpdateDialog";
import { Icon, Mark, Menu } from "./ui";

interface Props {
  flush: () => Promise<void>;
  onError: (message: string) => void;
  docker: { status: DockerStatus | null; starting: boolean; start: () => void };
}

const CHANNELS: { id: ReleaseChannel; name: string }[] = [
  { id: "prod", name: "Production" },
  { id: "dev", name: "Development" },
];

function dockerState(status: DockerStatus | null, starting: boolean): [RunState, string] {
  if (status === "running") return ["running", "Docker running"];
  if (starting) return ["starting", "Docker starting"];
  if (status === "missing") return ["stopped", "Docker not found"];
  if (status === "stopped") return ["stopped", "Docker stopped"];
  return ["stopped", "Checking Docker"];
}

/** Launcher-wide state and settings, along the bottom of the window. */
export default function StatusBar({ flush, onError, docker }: Props) {
  const [mark, text] = dockerState(docker.status, docker.starting);
  const update = useUpdate();
  const [updating, setUpdating] = useState<{ version: string; current: string } | null>(null);
  const [host, setHost] = useState<HostInfo | null>(null);
  useEffect(() => {
    api
      .hostInfo()
      .then(setHost)
      .catch((e) => onError(String(e)));
  }, [onError]);
  const toggleHost = async (enabled: boolean) => {
    try {
      if (
        !enabled &&
        host?.active &&
        !(await confirm("Your apps will stop when you close or update AppRunner. Turn off background mode?", {
          title: "Keep apps running",
          okLabel: "Turn off",
          cancelLabel: "Keep running",
        }))
      )
        return;
      await api.setBackgroundHost(enabled);
      setHost(await api.hostInfo());
    } catch (e) {
      onError(String(e));
    }
  };
  const terminateOld = async () => {
    try {
      if (
        !(await confirm("This will stop every app managed by the previous host.", {
          title: "Terminate previous host?",
          kind: "warning",
          okLabel: "Stop apps",
          cancelLabel: "Cancel",
        }))
      )
        return;
      await api.hostKillStale();
      setHost(await api.hostInfo());
    } catch (e) {
      onError(String(e));
    }
  };
  const pending = host && host.enabled !== host.active && !host.stale && !host.notice;
  const info = update.info;
  const channel = CHANNELS.find((c) => c.id === info?.channel);
  return (
    <footer className="ar-statusbar">
      <span>
        <Mark state={mark} />
        {text}
      </span>
      {docker.status === "stopped" && !docker.starting && (
        <button className="ar-btn quiet update" onClick={docker.start}>
          Start Docker
        </button>
      )}
      {host && (
        <label
          className="ar-switch"
          title="Runs apps in a small background process so they keep running when the launcher closes or updates, and are reattached when it starts again."
        >
          <input
            type="checkbox"
            role="switch"
            checked={host.enabled}
            onChange={(e) => void toggleHost(e.target.checked)}
          />
          <span>
            Keep apps running when closed
            {pending ? (host.active ? " (off after this session)" : " (after a restart)") : ""}
          </span>
        </label>
      )}
      {host?.notice && (
        <span className="danger-text" title={host.notice}>
          <Icon name="warning" />
          Background host unavailable
        </span>
      )}
      {host?.stale && (
        <button className="ar-btn quiet update" onClick={() => void terminateOld()} title={host.notice ?? ""}>
          Terminate old host
        </button>
      )}
      <span className="ar-grow" />
      {update.error && (
        <button className="ar-btn quiet update" title={update.error} onClick={() => void update.check()}>
          Update check failed, retry
        </button>
      )}
      {info && (
        <Menu
          label="Version and releases"
          button={(props) => (
            <button
              className="ar-btn quiet"
              title={`Version ${info.current}. Choose which releases to install.`}
              disabled={!!updating || update.changing}
              {...props}
            >
              <span>
                {info.current}
                <span className="ar-wide">, {channel?.name}</span>
              </span>
              <Icon name="down" />
            </button>
          )}
        >
          {(close) => (
            <>
              <h3>Releases</h3>
              {CHANNELS.map((c) => (
                <button
                  key={c.id}
                  className="ar-menu-item"
                  aria-pressed={c.id === info.channel}
                  onClick={() => {
                    close();
                    if (c.id !== info.channel) void update.setChannel(c.id);
                  }}
                >
                  {c.id === info.channel ? <Icon name="check" /> : <span className="ar-menu-gap" />}
                  {c.name}
                </button>
              ))}
              <hr />
              <button
                className="ar-menu-item"
                onClick={() => {
                  close();
                  void update.check();
                }}
              >
                <Icon name="refresh" />
                Check for updates
              </button>
            </>
          )}
        </Menu>
      )}
      {info?.available && info.latest && (
        <button
          className="ar-btn quiet update"
          onClick={() => setUpdating({ version: info.latest!, current: info.current })}
        >
          Update to {info.latest}
        </button>
      )}
      {updating && (
        <UpdateDialog
          flush={flush}
          {...updating}
          onClose={() => {
            setUpdating(null);
            void update.check();
          }}
        />
      )}
    </footer>
  );
}
