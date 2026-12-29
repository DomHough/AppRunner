import Modal from "./Modal";
import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import type { App, Profile } from "../api";
import { Icon } from "./ui";

interface Props {
  app: App;
  profiles: Profile[];
  onCancel: () => void;
  onAdd: (folder: string, profileId?: string) => void;
}

const norm = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");

/** Folder relative to the app root when inside it (monorepo sub-project), else absolute. */
function relativeTo(root: string, dir: string) {
  const r = norm(root);
  const d = norm(dir);
  return d.toLowerCase() === r.toLowerCase()
    ? ""
    : d.toLowerCase().startsWith(r.toLowerCase() + "/")
      ? d.slice(r.length + 1)
      : dir;
}

export default function AddConfigDialog({ app, profiles, onCancel, onAdd }: Props) {
  const [folder, setFolder] = useState("");
  const [profileId, setProfileId] = useState("");

  const browse = async () => {
    const dir = await open({
      directory: true,
      defaultPath: app.path,
      title: "Choose the project folder for this configuration",
    });
    if (typeof dir === "string") setFolder(relativeTo(app.path, dir));
  };

  return (
    <Modal
      label={`Add configuration to ${app.name}`}
      onClose={onCancel}
      footer={
        <>
          <span className="ar-grow" />
          <button className="ar-btn quiet" onClick={onCancel}>
            Cancel
          </button>
          <button className="ar-btn primary" onClick={() => onAdd(folder.trim(), profileId || undefined)}>
            Add
          </button>
        </>
      }
    >
      <div className="ar-field">
        <label htmlFor="add-folder">Working folder</label>
        <div className="ar-inline" style={{ flexWrap: "nowrap" }}>
          <input
            id="add-folder"
            className="ar-input mono"
            value={folder}
            placeholder="(app folder) or e.g. apps/web"
            spellCheck={false}
            onChange={(e) => setFolder(e.target.value)}
          />
          <button className="ar-btn" onClick={() => void browse()}>
            <Icon name="folder" />
            Browse
          </button>
        </div>
        <span className="ar-hint">
          Relative to <code>{app.path}</code>. Use a sub-folder to run another project from the same repository.
        </span>
      </div>
      <div className="ar-field">
        <label htmlFor="add-type">Type</label>
        <select
          id="add-type"
          className="ar-select"
          value={profileId}
          onChange={(e) => setProfileId(e.target.value)}
        >
          <option value="">Auto-detect from folder</option>
          {profiles.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name}
            </option>
          ))}
        </select>
      </div>
    </Modal>
  );
}
