import { useEffect, useState } from "react";
import { api, type LaunchConfig } from "../api";
import { Icon, IconButton, Menu } from "./ui";

interface Props {
  config: LaunchConfig;
  onChange: (c: LaunchConfig) => void;
  /** Fill the form column instead of fitting the header. */
  block?: boolean;
  id?: string;
}

const KEY = "profiles";
const PRESETS = "profilePresets";
const same = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x));
const chosenIn = (config: LaunchConfig) =>
  Array.isArray(config.values[KEY]) ? (config.values[KEY] as string[]) : [];

/** Searchable multi-select of Spring profiles, with saved combinations per configuration. */
export default function ProfilePicker({ config, onChange, block, id }: Props) {
  const chosen = chosenIn(config);
  return (
    <Menu
      label="Spring profiles"
      align={block ? "start" : "end"}
      block={block}
      button={(props) => (
        <button id={id} className="ar-btn" title="Spring profiles" {...props}>
          <span className={block ? "" : "ar-profile-label"}>
            {chosen.length ? chosen.join(", ") : "Default profile"}
          </span>
          <Icon name="down" />
        </button>
      )}
    >
      {() => <Choices config={config} onChange={onChange} />}
    </Menu>
  );
}

function Choices({ config, onChange }: Props) {
  const [options, setOptions] = useState<string[] | null>(null);
  const [q, setQ] = useState("");

  useEffect(() => {
    let live = true;
    api
      .configOptions(config.id, config.folder)
      .then((o) => live && setOptions(o[KEY] ?? []))
      .catch(() => live && setOptions([]));
    return () => {
      live = false;
    };
  }, [config.id, config.folder]);

  const chosen = chosenIn(config);
  const presets = Array.isArray(config.values[PRESETS]) ? (config.values[PRESETS] as string[][]) : [];
  const all = [...(options ?? []), ...chosen.filter((c) => !options?.includes(c))];
  const shown = all.filter((o) => o.toLowerCase().includes(q.trim().toLowerCase()));

  const setValues = (patch: Record<string, unknown>) =>
    onChange({ ...config, values: { ...config.values, ...patch } });
  const toggle = (o: string) =>
    setValues({ [KEY]: chosen.includes(o) ? chosen.filter((x) => x !== o) : [...chosen, o] });
  const canSave = chosen.length > 0 && !presets.some((p) => same(p, chosen));

  return (
    <>
      <div className="ar-search">
        <Icon name="search" />
        <input
          aria-label="Search profiles"
          placeholder="Search profiles"
          value={q}
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && shown.length === 1) toggle(shown[0]);
          }}
        />
      </div>
      {options && all.length === 0 && (
        <p className="ar-hint">No application-*.yml or .properties profiles found</p>
      )}
      {all.length > 0 && shown.length === 0 && <p className="ar-hint">No match</p>}
      {shown.map((o) => (
        <label
          key={o}
          className="ar-menu-item ar-check"
          title={!options || options.includes(o) ? undefined : `No application-${o} file found`}
        >
          <input type="checkbox" checked={chosen.includes(o)} onChange={() => toggle(o)} />
          {o}
        </label>
      ))}
      {(presets.length > 0 || chosen.length > 0) && <hr />}
      {presets.length > 0 && <h3>Saved combinations</h3>}
      {presets.map((p) => (
        <div key={p.join(",")} className="ar-menu-line">
          <button
            className="ar-menu-item"
            aria-pressed={same(p, chosen)}
            onClick={() => setValues({ [KEY]: p })}
          >
            {same(p, chosen) ? <Icon name="check" /> : <span className="ar-menu-gap" />}
            {p.join(" + ")}
          </button>
          <IconButton
            label={`Forget ${p.join(" + ")}`}
            icon="close"
            onClick={() => setValues({ [PRESETS]: presets.filter((x) => x !== p) })}
          />
        </div>
      ))}
      {canSave && (
        <button className="ar-menu-item" onClick={() => setValues({ [PRESETS]: [...presets, chosen] })}>
          <Icon name="plus" />
          Save this combination
        </button>
      )}
      {chosen.length > 0 && (
        <button className="ar-menu-item" onClick={() => setValues({ [KEY]: [] })}>
          <Icon name="close" />
          Clear profiles
        </button>
      )}
    </>
  );
}
