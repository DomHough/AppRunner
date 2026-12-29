import { useState } from "react";
import type { App, Group } from "../api";
import Modal from "./Modal";
import { IconButton } from "./ui";

interface Props {
  group: Group;
  apps: App[];
  isNew: boolean;
  onCancel: () => void;
  onSave: (g: Group) => void;
  onDelete: (id: string) => void;
}

export default function GroupDialog({ group, apps, isNew, onCancel, onSave, onDelete }: Props) {
  const [g, setG] = useState(group);
  const configs = apps.flatMap((a) => a.configs.map((c) => ({ id: c.id, name: c.name, app: a.name })));
  const members = g.configIds.map((id) => configs.find((c) => c.id === id) ?? { id, name: id, app: "" });
  const rest = configs.filter((c) => !g.configIds.includes(c.id));
  const setIds = (change: (ids: string[]) => string[]) =>
    setG((cur) => ({ ...cur, configIds: change(cur.configIds) }));
  const move = (index: number, dir: -1 | 1) =>
    setIds((ids) => {
      const next = [...ids];
      [next[index], next[index + dir]] = [next[index + dir], next[index]];
      return next;
    });
  const valid = g.name.trim() !== "" && g.configIds.length > 0;

  return (
    <Modal
      label={isNew ? "New group" : "Edit group"}
      onClose={onCancel}
      footer={
        <>
          {!isNew && (
            <button className="ar-btn danger" onClick={() => onDelete(g.id)}>
              Delete group
            </button>
          )}
          <span className="ar-grow" />
          <button className="ar-btn quiet" onClick={onCancel}>
            Cancel
          </button>
          <button
            className="ar-btn primary"
            disabled={!valid}
            onClick={() => onSave({ ...g, name: g.name.trim() })}
          >
            Save
          </button>
        </>
      }
    >
      <div className="ar-field">
        <label htmlFor="group-name">Name</label>
        <input
          id="group-name"
          className="ar-input"
          value={g.name}
          onChange={(e) => setG({ ...g, name: e.target.value })}
          placeholder="API + frontend"
        />
      </div>
      <div className="ar-field">
        <span className="label" id="group-members">
          Starts in this order
        </span>
        {members.length === 0 ? (
          <p className="ar-hint">Add configurations from the list below.</p>
        ) : (
          <ol className="ar-list" aria-labelledby="group-members">
            {members.map((c, i) => (
              <li key={c.id}>
                <span className="ar-row-meta port">{i + 1}</span>
                <span className="ar-grow">
                  {c.name} <span className="ar-muted">{c.app}</span>
                </span>
                <IconButton label={`Move ${c.name} up`} icon="up" disabled={i === 0} onClick={() => move(i, -1)} />
                <IconButton
                  label={`Move ${c.name} down`}
                  icon="down"
                  disabled={i === members.length - 1}
                  onClick={() => move(i, 1)}
                />
                <IconButton
                  label={`Remove ${c.name} from the group`}
                  icon="close"
                  onClick={() => setIds((ids) => ids.filter((x) => x !== c.id))}
                />
              </li>
            ))}
          </ol>
        )}
      </div>
      {rest.length > 0 && (
        <div className="ar-field">
          <span className="label" id="group-rest">
            Not in this group
          </span>
          <ul className="ar-list" aria-labelledby="group-rest">
            {rest.map((c) => (
              <li key={c.id}>
                <span className="ar-grow">
                  {c.name} <span className="ar-muted">{c.app}</span>
                </span>
                <IconButton
                  label={`Add ${c.name} to the group`}
                  icon="plus"
                  onClick={() => setIds((ids) => [...ids, c.id])}
                />
              </li>
            ))}
          </ul>
        </div>
      )}
      <label className="ar-check">
        <input
          type="checkbox"
          checked={g.waitForReady}
          onChange={(e) => setG({ ...g, waitForReady: e.target.checked })}
        />
        <span>Wait for each configuration to be ready before starting the next</span>
      </label>
    </Modal>
  );
}
