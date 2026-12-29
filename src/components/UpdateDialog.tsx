import Modal from "./Modal";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { api, type HostInfo, type UpdateProgress } from "../api";
import { Notice } from "./ui";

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
    <Modal
      label={`Update AppRunner to ${p.version ?? version}`}
      onClose={busy ? undefined : onClose}
      large
      footer={
        <>
          {phase === "ready" && canKeep && (
            <button className="ar-btn danger" onClick={() => restart(false)}>
              Terminate apps and restart
            </button>
          )}
          <span className="ar-grow" />
          {!busy && (
            <button className="ar-btn quiet" onClick={onClose}>
              {phase === "ready" ? "Later" : "Close"}
            </button>
          )}
          {phase === "idle" && (
            <button className="ar-btn primary" onClick={start}>
              Download update
            </button>
          )}
          {phase === "ready" && (
            <button className="ar-btn primary" onClick={() => restart(!!canKeep)}>
              {canKeep ? "Continue: keep apps running" : "Stop apps and restart"}
            </button>
          )}
          {phase === "failed" && (
            <button className="ar-btn primary" onClick={start}>
              Retry
            </button>
          )}
        </>
      }
    >
      <p>
        Installed version {current}. Download the published release, verify its signature and restart when ready.
      </p>
      {phase === "idle" &&
        (canKeep ? (
          <p>You can keep apps running in the background host while AppRunner restarts.</p>
        ) : (
          <Notice tone="amber">
            <strong>Restarting stops all running apps.</strong> Turn on “Keep apps running when closed” before your
            next launch to leave them running across updates.
          </Notice>
        ))}
      {phase === "downloading" && <p role="status">Downloading the release…</p>}
      {phase === "ready" && (
        <p role="status">
          Download verified. Restart to install the release.
          {canKeep ? " Open terminals will close." : " Running apps will stop."}
        </p>
      )}
      {phase === "installing" && <p role="status">Installing and restarting…</p>}
      {(error || phase === "failed") && <Notice tone="red">{error ?? "The update failed."}</Notice>}
      {p.log && <pre className="ar-code update-log">{p.log}</pre>}
    </Modal>,
    document.body,
  );
}
