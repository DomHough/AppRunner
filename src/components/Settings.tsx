import { useEffect, useRef, useState } from "react";
import ProfilePicker from "./ProfilePicker";
import CommandPreview from "./CommandPreview";
import { api, type App, type Field, type LaunchConfig, type Profile, type Target } from "../api";
import { list, nextFreePort, rowName } from "../ports";
import type { Ports } from "../usePorts";
import { Icon, IconButton, Notice } from "./ui";

interface Props {
  app: App;
  config: LaunchConfig;
  profile: Profile;
  running: boolean;
  ports: Ports;
  onChange: (c: LaunchConfig) => void;
  onRestart: () => void;
  /** Left out for the last configuration of an app. */
  onRemove?: () => void;
}

const SECRET = "keyring://app-runner";
const WINDOWS = /Windows/.test(navigator.userAgent);
const KEYCHAIN = WINDOWS ? "Credential Manager" : "the keychain";
const basename = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;
const targetMode = (t?: Target) => (t && "arg" in t ? "arg" : "env");
const targetText = (t?: Target) => (!t ? "" : "arg" in t ? t.arg : t.env);

/** Settings of one launch configuration. Edits are saved as they are made. */
export default function Settings({
  app,
  config,
  profile,
  running,
  ports,
  onChange,
  onRestart,
  onRemove,
}: Props) {
  const [options, setOptions] = useState<Record<string, string[]>>({});
  useEffect(() => {
    let live = true;
    const timer = setTimeout(() => {
      api
        .configOptions(config.id, config.folder)
        .then((values) => live && setOptions(values))
        .catch(() => live && setOptions({}));
    }, 120);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [config.id, config.folder]);

  const set = (key: string, value: unknown) => {
    const values = { ...config.values, [key]: value };
    if (key === "kind" && value === "command") delete values.args;
    onChange({ ...config, values });
  };

  return (
    <div className="ar-page">
      {running && (
        <Notice
          actions={
            <button className="ar-btn small" onClick={onRestart}>
              <Icon name="restart" />
              Restart now
            </button>
          }
        >
          {config.name} is running. Changes apply after a restart.
        </Notice>
      )}
      <div className="ar-form">
        <div className="ar-form-main">
          <section className="ar-section">
            <h2 className="heading">Configuration</h2>
            <div className="ar-grid">
              <div className="ar-field">
                <label htmlFor="cfg-name">Name</label>
                <input
                  id="cfg-name"
                  className="ar-input"
                  value={config.name}
                  onChange={(e) => onChange({ ...config, name: e.target.value })}
                />
              </div>
              <div className="ar-field">
                <label htmlFor="cfg-folder">Working folder</label>
                <input
                  id="cfg-folder"
                  className="ar-input mono"
                  value={config.folder}
                  placeholder="(app folder)"
                  spellCheck={false}
                  onChange={(e) => onChange({ ...config, folder: e.target.value })}
                />
                <span className="ar-hint">Relative to the app folder</span>
              </div>
            </div>
          </section>

          <section className="ar-section">
            <h2 className="heading">{profile.name}</h2>
            <div className="ar-grid">
              {profile.id === "custom" && <CustomCommandEditor config={config} options={options} onValue={set} />}
              {profile.fields.map((f) => (
                <FieldEditor
                  key={f.key}
                  field={f}
                  config={config}
                  ports={ports}
                  running={running}
                  value={config.values[f.key] ?? f.default}
                  options={options[f.key] ?? []}
                  onValue={(v) => set(f.key, v)}
                  onConfig={onChange}
                  onTarget={(t) => onChange({ ...config, targets: { ...config.targets, [f.key]: t } })}
                />
              ))}
            </div>
          </section>

          <EnvEditor
            id={config.id}
            env={config.extraEnv}
            onChange={(extraEnv) => onChange({ ...config, extraEnv })}
          />

          {onRemove && (
            <div>
              <button className="ar-btn danger" onClick={onRemove}>
                Remove configuration
              </button>
            </div>
          )}
        </div>
        <CommandPreview app={app} config={config} />
      </div>
    </div>
  );
}

interface FieldProps {
  field: Field;
  config: LaunchConfig;
  ports: Ports;
  running: boolean;
  value: unknown;
  options: string[];
  onValue: (v: unknown) => void;
  onConfig: (c: LaunchConfig) => void;
  onTarget: (t: Target) => void;
}

function FieldEditor(p: FieldProps) {
  const { field: f, config, value, options, onValue } = p;
  const id = `field-${f.key}`;

  if (f.kind === "port") return <PortEditor {...p} id={id} />;

  if (f.kind === "select")
    return (
      <div className="ar-field">
        <label htmlFor={id}>{f.label}</label>
        <select
          id={id}
          className="ar-select"
          value={typeof value === "string" ? value : ""}
          onChange={(e) => onValue(e.target.value || null)}
        >
          <option value="">
            {f.key === "jdk"
              ? "Default (from PATH or JAVA_HOME)"
              : f.key === "python"
                ? "Auto (.venv if found, else PATH)"
                : "Auto-detect"}
          </option>
          {options.map((o) => (
            <option key={o} value={o}>
              {f.key === "python" ? o : basename(o)}
            </option>
          ))}
        </select>
      </div>
    );

  if (f.kind === "multiselect" && f.key === "profiles")
    return (
      <div className="ar-field">
        <label htmlFor={id}>{f.label}</label>
        <ProfilePicker id={id} block config={config} onChange={p.onConfig} />
      </div>
    );

  if (f.kind === "toggle")
    return (
      <label className="ar-check wide">
        <input type="checkbox" checked={value === true} onChange={(e) => onValue(e.target.checked)} />
        <span>{f.label}</span>
      </label>
    );

  return (
    <div className="ar-field">
      <label htmlFor={id}>{f.label}</label>
      <input
        id={id}
        className="ar-input mono"
        value={typeof value === "string" ? value : ""}
        spellCheck={false}
        onChange={(e) => onValue(e.target.value)}
      />
    </div>
  );
}

function PortEditor({ field: f, config, ports, running, value, id, onValue, onTarget }: FieldProps & { id: string }) {
  const [inUse, setInUse] = useState(false);
  const port = typeof value === "number" ? value : Number(value);
  const valid = Number.isInteger(port) && port > 0 && port <= 65535;

  useEffect(() => {
    if (running || !valid) return setInUse(false);
    let live = true;
    api
      .portIsFree(port)
      .then((free) => live && setInUse(!free))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [port, valid, running]);

  const others = valid ? ports.rows.filter((r) => r.id !== config.id && r.port === port) : [];
  const names = list(others.map(rowName(ports.rows)));
  const warnings = [
    inUse ? `Port ${port} is in use.` : "",
    others.length ? `${names} also ${others.length === 1 ? "uses" : "use"} it.` : "",
  ].filter(Boolean);
  const target = config.targets[f.key] ?? f.target;
  const pickFree = async () => {
    const next = await nextFreePort(valid ? port : 3000, ports.claimed(config.id)).catch(() => null);
    if (next) onValue(next);
  };
  return (
    <div className="ar-field">
      <label htmlFor={id}>{f.label}</label>
      <div className="ar-inline">
        <input
          id={id}
          className="ar-input mono port-input"
          type="number"
          min={1}
          max={65535}
          value={Number.isFinite(port) && value !== null ? port : ""}
          onChange={(e) => onValue(e.target.value === "" ? null : Number(e.target.value))}
        />
        <button className="ar-btn" onClick={() => void pickFree()}>
          Pick free port
        </button>
      </div>
      {warnings.length > 0 && <span className="ar-hint warn-text">{warnings.join(" ")}</span>}
      {f.targetEditable && (
        <details className="ar-target">
          <summary>
            Passed as {targetMode(target) === "arg" ? "an argument" : "a variable"}: <code>{targetText(target)}</code>
          </summary>
          <div className="ar-inline">
            <select
              className="ar-select"
              aria-label="Pass the port as"
              value={targetMode(target)}
              onChange={(e) => onTarget(e.target.value === "arg" ? { arg: "--port {value}" } : { env: "PORT" })}
            >
              <option value="env">Variable</option>
              <option value="arg">Argument</option>
            </select>
            <input
              className="ar-input mono"
              aria-label={targetMode(target) === "arg" ? "Argument" : "Variable name"}
              value={targetText(target)}
              spellCheck={false}
              onChange={(e) =>
                onTarget(targetMode(target) === "arg" ? { arg: e.target.value } : { env: e.target.value })
              }
            />
          </div>
        </details>
      )}
    </div>
  );
}

const KINDS: { id: string; label: string; hint: string; placeholder: string }[] = [
  {
    id: "command",
    label: "Generic command",
    hint: "Program and arguments; quotes group words. Shell operators (&&, |) are not interpreted.",
    placeholder: "uvicorn app.main:app --reload",
  },
  {
    id: "python-module",
    label: "Python module (python -m)",
    hint: "Runs python -u -m <module> in the working folder.",
    placeholder: "example.worker",
  },
  {
    id: "python-script",
    label: "Python script",
    hint: "Runs python -u <script> in the working folder.",
    placeholder: "scripts/worker.py",
  },
  {
    id: "package-script",
    label: "Package script (npm / pnpm / yarn / bun)",
    hint: "Runs <package manager> run <script>; the manager is detected from the lockfile.",
    placeholder: "worker",
  },
];

function CustomCommandEditor({
  config,
  options,
  onValue,
}: {
  config: LaunchConfig;
  options: Record<string, string[]>;
  onValue: (k: string, v: unknown) => void;
}) {
  const str = (k: string) => (typeof config.values[k] === "string" ? (config.values[k] as string) : "");
  const kind = KINDS.find((k) => k.id === (str("kind") || "command")) ?? KINDS[0];
  const venvs = options["python"] ?? [];
  return (
    <>
      <div className="ar-field wide">
        <label htmlFor="cmd-kind">Type of command</label>
        <select
          id="cmd-kind"
          className="ar-select"
          value={kind.id}
          onChange={(e) => onValue("kind", e.target.value)}
        >
          {KINDS.map((k) => (
            <option key={k.id} value={k.id}>
              {k.label}
            </option>
          ))}
        </select>
        <span className="ar-hint">{kind.hint}</span>
      </div>
      <div className={`ar-field ${kind.id === "command" ? "wide" : ""}`.trim()}>
        <label htmlFor="cmd-line">
          {kind.id === "command"
            ? "Command line"
            : kind.id === "python-module"
              ? "Module"
              : kind.id === "python-script"
                ? "Script"
                : "Script name"}
        </label>
        <input
          id="cmd-line"
          className="ar-input mono"
          value={str("command")}
          placeholder={kind.placeholder}
          spellCheck={false}
          onChange={(e) => onValue("command", e.target.value)}
        />
        {kind.id.startsWith("python") && venvs.length === 0 && !str("python") && (
          <span className="ar-hint">
            No .venv found in the working folder or its parents; python from PATH is used.
          </span>
        )}
      </div>
      {kind.id !== "command" && (
        <div className="ar-field">
          <label htmlFor="cmd-args">Arguments (optional)</label>
          <input
            id="cmd-args"
            className="ar-input mono"
            value={str("args")}
            spellCheck={false}
            onChange={(e) => onValue("args", e.target.value)}
          />
        </div>
      )}
      {kind.id === "package-script" && (
        <div className="ar-field">
          <label htmlFor="cmd-pm">Package manager</label>
          <select
            id="cmd-pm"
            className="ar-select"
            value={str("pm")}
            onChange={(e) => onValue("pm", e.target.value || null)}
          >
            <option value="">Auto-detect from lockfile</option>
            {["bun", "pnpm", "yarn", "npm"].map((o) => (
              <option key={o} value={o}>
                {o}
              </option>
            ))}
          </select>
        </div>
      )}
    </>
  );
}

function EnvEditor({
  id,
  env,
  onChange,
}: {
  id: string;
  env: Record<string, string>;
  onChange: (e: Record<string, string>) => void;
}) {
  const latest = useRef({ env, onChange });
  useEffect(() => {
    latest.current = { env, onChange };
  }, [env, onChange]);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [secret, setSecret] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const key = name.trim();
  const exists = key in env;
  const ready = key !== "" && !exists && (!secret || value !== "");

  const store = async (k: string, v: string) => {
    setBusy(true);
    setError("");
    try {
      await api.storeSecret(id, k, v);
      latest.current.onChange({ ...latest.current.env, [k]: SECRET });
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const add = async () => {
    if (!ready) return;
    if (secret) {
      if (!(await store(key, value))) return;
    } else onChange({ ...env, [key]: value });
    setName("");
    setValue("");
    setSecret(false);
  };
  const enter = (e: React.KeyboardEvent) => {
    if (e.key === "Enter") void add();
  };
  return (
    <section className="ar-section">
      <h2 className="heading">Environment variables</h2>
      <fieldset disabled={busy}>
        <table className="ar-table env-table">
          <thead>
            <tr>
              <th scope="col" style={{ width: "34%" }}>
                Name
              </th>
              <th scope="col" style={{ width: "42%" }}>
                Value
              </th>
              <th scope="col" style={{ width: "24%" }}>
                Actions
              </th>
            </tr>
          </thead>
          <tbody>
            {Object.entries(env).map(([k, v]) => (
              <tr key={k}>
                <td>
                  <code>{k}</code>
                </td>
                <td>
                  {v === SECRET ? (
                    <span className="ar-status ar-muted">
                      <Icon name="lock" />
                      Stored in {KEYCHAIN}
                    </span>
                  ) : (
                    <input
                      className="ar-input mono"
                      aria-label={`Value of ${k}`}
                      value={v}
                      spellCheck={false}
                      onChange={(e) => onChange({ ...env, [k]: e.target.value })}
                    />
                  )}
                </td>
                <td>
                  <div className="ar-inline actions">
                    {v !== SECRET && (
                      <IconButton
                        label={`Move ${k} to ${KEYCHAIN}`}
                        icon="lock"
                        className="large"
                        disabled={!v}
                        onClick={() => void store(k, v)}
                      />
                    )}
                    <IconButton
                      label={`Remove ${k}`}
                      icon="close"
                      className="large"
                      onClick={() => {
                        const { [k]: _gone, ...rest } = env;
                        onChange(rest);
                      }}
                    />
                  </div>
                </td>
              </tr>
            ))}
            <tr>
              <td>
                <input
                  className="ar-input mono"
                  aria-label="New variable name"
                  placeholder="NAME"
                  value={name}
                  spellCheck={false}
                  onChange={(e) => setName(e.target.value)}
                  onKeyDown={enter}
                />
              </td>
              <td>
                <input
                  className="ar-input mono"
                  aria-label="New variable value"
                  placeholder="value"
                  type={secret ? "password" : "text"}
                  autoComplete="off"
                  value={value}
                  spellCheck={false}
                  onChange={(e) => setValue(e.target.value)}
                  onKeyDown={enter}
                />
              </td>
              <td>
                <div className="ar-inline">
                  <button className="ar-btn" disabled={!ready} onClick={() => void add()}>
                    Add
                  </button>
                  <label className="ar-check" title={`Keep the value in ${KEYCHAIN}`}>
                    <input type="checkbox" checked={secret} onChange={(e) => setSecret(e.target.checked)} />
                    <span>Secret</span>
                  </label>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </fieldset>
      {exists && <span className="ar-hint warn-text">{key} is already in the list.</span>}
      {error && (
        <span className="ar-hint danger-text" role="alert">
          {error}
        </span>
      )}
      <span className="ar-hint">
        Plain values are saved in apps.json. Removing a secret here leaves its value in {KEYCHAIN}.
      </span>
    </section>
  );
}
