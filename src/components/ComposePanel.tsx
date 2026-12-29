import { useCallback, useState } from "react";
import { api, type ComposeInfo, type DockerStatus } from "../api";

import { usePoll } from "../usePoll";

interface Props {
  flush: () => Promise<void>;
  configId: string;
  file: string;
  dockerStatus: DockerStatus | null;
  dockerStarting: boolean;
  onStartDocker: () => void;
  onError: (msg: string) => void;
}

/** Shown when the configuration needs Docker (a compose file was found). */
export default function ComposePanel({
  flush,
  configId,
  file,
  dockerStatus,
  dockerStarting,
  onStartDocker,
  onError,
}: Props) {
  const [info, setInfo] = useState<ComposeInfo | null>(null);
  const [busy, setBusy] = useState<"up" | "stop" | null>(null);

  const load = useCallback(() => api.composeInfo(configId, file), [configId, file]);
  usePoll(load, setInfo, dockerStatus === "running" && !busy ? 10000 : null, file);

  const act = async (kind: "up" | "stop") => {
    setBusy(kind);
    try {
      await flush();
      await (kind === "up" ? api.composeUp(configId, file) : api.composeStop(configId, file));
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const running = info?.running ?? [];
  const dockerUp = dockerStatus === "running";
  return (
    <div className="compose-bar">
      <span className="badge">Docker</span>
      <span>
        Needs services from <code>{file}</code>
        {dockerUp &&
          (!info
            ? " (status unavailable)"
            : running.length
              ? ` (running: ${running.join(", ")})`
              : " (not running)")}
      </span>
      <span className="grow" />
      {!dockerUp ? (
        <button disabled={dockerStarting || dockerStatus !== "stopped"} onClick={onStartDocker}>
          {dockerStarting ? "Docker starting…" : "Start Docker first"}
        </button>
      ) : (
        <>
          <button disabled={busy !== null} onClick={() => void act("up")}>
            {busy === "up" ? "Starting services…" : "Start services"}
          </button>
          <button disabled={busy !== null || running.length === 0} onClick={() => void act("stop")}>
            {busy === "stop" ? "Stopping…" : "Stop services"}
          </button>
        </>
      )}
    </div>
  );
}
