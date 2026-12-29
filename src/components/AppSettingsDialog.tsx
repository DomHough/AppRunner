import { useState } from "react";
import type { App } from "../api";
import Modal from "./Modal";

interface Props {
  app: App;
  onCancel: () => void;
  onSave: (patch: Pick<App, "name" | "waitForReady">) => void;
  onRemove: () => void;
}

/** Settings of an app as a whole; its configurations have their own Settings tab. */
export default function AppSettingsDialog({ app, onCancel, onSave, onRemove }: Props) {
  const [name, setName] = useState(app.name);
  const [waitForReady, setWaitForReady] = useState(app.waitForReady);
  return (
    <Modal
      label={`${app.name} settings`}
      onClose={onCancel}
      footer={
        <>
          <button className="ar-btn danger" onClick={onRemove}>
            Remove {app.name}
          </button>
          <span className="ar-grow" />
          <button className="ar-btn quiet" onClick={onCancel}>
            Cancel
          </button>
          <button
            className="ar-btn primary"
            disabled={!name.trim()}
            onClick={() => onSave({ name: name.trim(), waitForReady })}
          >
            Save
          </button>
        </>
      }
    >
      <div className="ar-field">
        <label htmlFor="app-name">Name</label>
        <input id="app-name" className="ar-input" value={name} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="ar-field">
        <span className="label">Folder</span>
        <code className="ar-code">{app.path}</code>
      </div>
      <label className="ar-check">
        <input type="checkbox" checked={waitForReady} onChange={(e) => setWaitForReady(e.target.checked)} />
        <span>Run all waits for each configuration to be ready before starting the next</span>
      </label>
      <p className="ar-hint">
        Removing {app.name} stops it and takes it out of AppRunner. Your project files are not touched.
      </p>
    </Modal>
  );
}
