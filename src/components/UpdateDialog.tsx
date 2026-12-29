import Modal from "./Modal";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { api, type HostInfo, type UpdateProgress } from "../api";

export default function UpdateDialog({
  version,
  current,
  onClose,
  flush,
}: {
  flush: () => Promise<void>;
  version: string;
  current: string;
  onClose: () => void;
}) {
  const [p, setP] = useState<UpdateProgress>({ phase: "idle", log: "", version: null });
  const [error, setError] = useState<string | null>(null);
  const [host, setHost] = useState<HostInfo | null>(null);

  useEffect(() => {
    api
      .hostInfo()
      .then(setHost)
      .catch(() => {});
    let live = true;
    let timer: number;
    const refresh = async () => {
      try {
        const next = await api.updateProgress();
        if (live) setP(next);
      } catch (e) {
        if (live) setError(String(e));
      }
      if (live) timer = window.setTimeout(refresh, 500);
    };
    void refresh();
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, []);

  const start = async () => {
    setError(null);
    setP({ phase: "downloading", log: "Finding the release…", version });
    try {
      await api.updateStart(version);
    } catch (e) {
      setError(String(e));
    }
    setP(await api.updateProgress());
  };
  const restart = async (keepApps: boolean) => {
    setError(null);
    const installingVersion = p.version ?? version;
    setP({ phase: "installing", log: "Installing the release…", version: installingVersion });
    try {
      await flush();
      await api.updateRestart(keepApps, installingVersion);
    } catch (e) {
      setError(String(e));
      setP(await api.updateProgress());
    }
  };
  const canKeep = host?.active && host.enabled;
  const phase = p.phase;
  const busy = phase === "downloading" || phase === "installing";

  return createPortal(
    <Modal label="Update AppRunner" onClose={busy ? undefined : onClose}>
      <div className="modal" style={{ width: 620 }} onClick={(e) => e.stopPropagation()}>
        <h2>Update AppRunner to {p.version ?? version}</h2>
        <p>
          Installed version {current}. Download the published release, verify its signature and restart when ready.
        </p>
        {phase === "idle" &&
          (canKeep ? (
            <p>You can keep apps running in the background host while AppRunner restarts.</p>
          ) : (
            <p>
              <strong>Restarting stops all running apps.</strong> Enable “Keep apps running” before your next
              launch to leave them running across updates.
            </p>
          ))}
        {phase === "downloading" && <p>Downloading the release…</p>}
        {phase === "ready" && (
          <p>
            Download verified. Restart to install the release.
            {canKeep ? " Open terminals will close." : " Running apps will stop."}
          </p>
        )}
        {phase === "installing" && <p>Installing and restarting…</p>}
        {phase === "failed" && <p className="error">The update failed.</p>}
        {error && <p className="error">{error}</p>}
        {p.log && <pre className="update-log">{p.log}</pre>}
        <div className="modal-actions">
          {phase === "idle" && (
            <button className="primary" onClick={start}>
              Download update
            </button>
          )}
          {phase === "ready" && canKeep && (
            <>
              <button className="primary" onClick={() => restart(true)}>
                Continue: keep apps running
              </button>
              <button onClick={() => restart(false)}>Terminate apps and restart</button>
            </>
          )}
          {phase === "ready" && !canKeep && (
            <button className="primary" onClick={() => restart(false)}>
              Stop apps and restart
            </button>
          )}
          {phase === "failed" && <button onClick={start}>Retry</button>}
          <span className="grow" />
          {!busy && <button onClick={onClose}>{phase === "ready" ? "Later" : "Close"}</button>}
        </div>
      </div>
    </Modal>,
    document.body,
  );
}
