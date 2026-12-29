import { useEffect, useState } from "react";
import { api, type App, type CommandPreview as Preview, type LaunchConfig } from "../api";
import { Icon } from "./ui";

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
    <section className="ar-form-side ar-section">
      <h2 className="heading">What will run</h2>
      {error && (
        <span className="ar-hint warn-text" role="status">
          {error}
        </span>
      )}
      {pv && (
        <>
          <pre className="ar-code">{sensitiveArgs && !reveal ? pv.program + " [arguments hidden]" : pv.command}</pre>
          <p className="ar-hint">
            In <code>{pv.cwd}</code>
          </p>
          {Object.keys(pv.env).length > 0 && (
            <pre className="ar-code">
              {Object.entries(pv.env)
                .map(
                  ([key, value]) =>
                    key + "=" + (value === secret ? "[stored secret]" : isPrivate(pv, key) && !reveal ? "••••" : value),
                )
                .join("\n")}
            </pre>
          )}
          <div>
            <button className="ar-btn" disabled={!!sensitiveArgs && !reveal} onClick={() => void copy()}>
              <Icon name={copied ? "check" : "copy"} />
              {copied ? "Copied" : pv.windows ? "Copy as PowerShell script" : "Copy as shell script"}
            </button>
          </div>
          <label className="ar-check">
            <input type="checkbox" checked={reveal} onChange={(e) => setReveal(e.target.checked)} />
            <span>Show and copy custom and sensitive values</span>
          </label>
        </>
      )}
    </section>
  );
}
