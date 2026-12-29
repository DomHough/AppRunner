import { useEffect, useState } from "react";
import { api, type App, type CommandPreview as Preview, type LaunchConfig } from "../api";

const secret = "keyring://app-runner";
const sensitive = /pass(word|wd)?|secret|token|credential|api.?key|private.?key|auth|connection.?string/i;
const isPrivate = (p: Preview, key: string) => sensitive.test(key) || p.customEnv?.includes(key);

export function copyScript(p: Preview, includeValues: boolean) {
  const quote = (value: string) => "'" + value.replaceAll("'", p.windows ? "''" : "'\\''") + "'";
  const lines = [(p.windows ? "Set-Location -LiteralPath " : "cd -- ") + quote(p.cwd)];
  for (const [key, value] of Object.entries(p.env)) {
    if (!/^[a-z_][a-z0-9_]*$/i.test(key)) throw new Error("Invalid variable name for script export");
    if (value === secret || (isPrivate(p, key) && !includeValues)) {
      lines.push("# Set " + key + " separately");
    } else {
      lines.push((p.windows ? "$env:" : "export ") + key + "=" + quote(value));
    }
  }
  lines.push((p.windows ? "& " : "") + [p.program, ...p.args].map(quote).join(" "));
  return lines.join(p.windows ? "\r\n" : "\n");
}

export default function CommandPreview({ app, config }: { app: App; config: LaunchConfig }) {
  const [pv, setPv] = useState<Preview | null>(null);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [reveal, setReveal] = useState(false);
  useEffect(() => {
    let live = true;
    setPv(null);
    setReveal(false);
    setCopied(false);
    const t = setTimeout(() => {
      api
        .previewCommand(app.path, config)
        .then((p) => {
          if (live) {
            setPv(p);
            setError("");
          }
        })
        .catch((e) => {
          if (live) setError(String(e));
        });
    }, 150);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [app.path, config]);

  const copy = async () => {
    if (!pv) return;
    try {
      await navigator.clipboard.writeText(copyScript(pv, reveal));
      setCopied(true);
      setTimeout(() => setCopied(false), 2500);
    } catch (e) {
      setError(String(e));
    }
  };
  const sensitiveArgs = pv && pv.args.some((a) => sensitive.test(a) || /:\/\/[^/]+:[^/]+@/.test(a));
  return (
    <div className="field">
      <span>Launch command (read-only)</span>
      {error && <small className="warn">{error}</small>}
      {pv && (
        <>
          <pre className="cmd">{sensitiveArgs && !reveal ? pv.program + " [arguments hidden]" : pv.command}</pre>
          <small className="muted">in {pv.cwd}</small>
          <pre className="cmd env-lines">
            {Object.entries(pv.env)
              .map(
                ([key, value]) =>
                  key +
                  "=" +
                  (value === secret ? "[OS credential]" : isPrivate(pv, key) && !reveal ? "••••" : value),
              )
              .join("\n")}
          </pre>
          <label>
            <input type="checkbox" checked={reveal} onChange={(e) => setReveal(e.target.checked)} /> Reveal and
            copy custom variables and sensitive plain values
          </label>
          <div>
            <button disabled={!!sensitiveArgs && !reveal} onClick={() => void copy()}>
              {copied ? "Copied" : pv.windows ? "Copy PowerShell script" : "Copy shell script"}
            </button>
          </div>
        </>
      )}
    </div>
  );
}
