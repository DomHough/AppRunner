import { api, type App, type Field, type LaunchConfig, type PortRow, type Profile } from "./api";

/** Port arguments the backend looks for in a launch command, see `declared` in portmap.rs. */
const PORT_ARGUMENT = /(?:^|\s)(?:--port|-p)(?:=|\s+)\d|server\.port=/;

/**
 * The setting that decides which port a configuration uses, or undefined when changing it would have
 * no effect (custom commands, or a variable or argument that overrides it).
 */
export function portField(config: LaunchConfig, profile: Profile | undefined): Field | undefined {
  const field = profile?.fields.find((f) => f.kind === "port");
  if (!field) return undefined;
  const target = config.targets[field.key] ?? field.target;
  if (!target) return undefined;
  if ("env" in target && target.env in config.extraEnv) return undefined;
  const overridden = Object.entries(config.values).some(
    ([key, value]) => key !== field.key && typeof value === "string" && PORT_ARGUMENT.test(value),
  );
  return overridden ? undefined : field;
}

/** Port set in the configuration itself (project files are only known to the backend). */
export function configuredPort(config: LaunchConfig, profile: Profile | undefined): number | null {
  const field = portField(config, profile);
  const value = field && (config.values[field.key] === undefined ? field.default : config.values[field.key]);
  return typeof value === "number" ? value : null;
}

/** The app with one configuration moved to another port. */
export function withPort(app: App, configId: string, field: Field, port: number): App {
  return {
    ...app,
    configs: app.configs.map((c) =>
      c.id === configId ? { ...c, values: { ...c.values, [field.key]: port } } : c,
    ),
  };
}

/** First port after `from` that nothing listens on and no configuration has claimed. */
export async function nextFreePort(from: number, taken: ReadonlySet<number>): Promise<number | null> {
  let start = from;
  while (start <= 65535) {
    const port = await api.freePort(start);
    if (port === null || !taken.has(port)) return port;
    start = port + 1;
  }
  return null;
}

export interface PortIssue {
  key: string;
  tone: "red" | "amber";
  port: number;
  title: string;
  detail: string;
  /** The entry to move to a free port, when one can be moved from here. */
  move: PortRow | null;
  /** The configuration to look at. */
  open: PortRow | null;
}

const COUNT = ["Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];

export function list(names: string[]): string {
  return names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** Names of the rows, with the app in front where a name alone is ambiguous. */
export function rowName(rows: PortRow[]) {
  return (row: PortRow) =>
    rows.some((r) => r.id !== row.id && r.name === row.name && r.app !== row.app)
      ? `${row.app} / ${row.name}`
      : row.name;
}

const usesPort = (row: PortRow, port: number) => row.running && row.actual.includes(port);

/** A running configuration and the port of the address it printed. */
export interface LivePort {
  id: string;
  name: string;
  port: number;
}

/**
 * Who holds the port right now, as the start of a sentence; null when nobody is known to.
 * `live` is known at once, the rows only after the next look at the system's listeners.
 */
export function portHolder(
  rows: PortRow[],
  port: number,
  exceptId?: string,
  live: LivePort[] = [],
): string | null {
  const row = rows.find((r) => r.id !== exceptId && usesPort(r, port));
  if (row) return `${rowName(rows)(row)} is running on it`;
  const other = live.find((l) => l.id !== exceptId && l.port === port);
  if (other) return `${other.name} is running on it`;
  for (const r of rows) {
    const held = r.port === port && r.conflicts.find((c) => c.type === "inUse");
    if (held && held.type === "inUse") return `${held.process} (PID ${held.pid}) is using it`;
  }
  return null;
}

/** Conflicting rows, grouped into one problem per port with the change that solves it. */
export function portIssues(rows: PortRow[], movable: (configId: string) => boolean): PortIssue[] {
  const name = rowName(rows);
  const issues: PortIssue[] = [];
  const grouped = new Set<string>();
  const clash = (r: PortRow) => r.conflicts.some((c) => c.type === "duplicate" || c.type === "inUse");
  const ports = [...new Set(rows.filter(clash).map((r) => r.port!))].sort((a, b) => a - b);

  for (const port of ports) {
    const involved = rows.filter((r) => r.port === port && clash(r));
    involved.forEach((r) => grouped.add(r.id));
    const holder = involved.find((r) => usesPort(r, port));
    const others = involved.filter((r) => r !== holder);
    const waiting = others.filter((r) => !r.running);
    const elsewhere = others.filter((r) => r.running && r.actual.length > 0);
    const held = portHolder(rows, port);
    const sentences = [
      !held
        ? "Only one of them can run at a time."
        : waiting.length
          ? `${held}, so ${list(waiting.map(name))} cannot start.`
          : `${held}.`,
      ...elsewhere.map((r) => `${name(r)} is listening on ${r.actual.join(", ")} instead.`),
    ];
    // Move what is not running: a later configuration before an earlier one, and never the holder.
    const candidates = [...elsewhere, ...waiting].filter((r) => r.kind === "app" && movable(r.id));
    const apps = involved.filter((r) => r.kind === "app");
    issues.push({
      key: `port-${port}`,
      tone: "red",
      port,
      title:
        involved.length === 1
          ? `Port ${port} is already in use`
          : apps.length === involved.length
            ? `${COUNT[involved.length] ?? involved.length} configurations use port ${port}`
            : `${list(involved.map(name))} use port ${port}`,
      detail: sentences.join(" "),
      move: candidates[candidates.length - 1] ?? null,
      open: [...others].reverse().find((r) => r.kind === "app") ?? apps[0] ?? null,
    });
  }

  for (const r of rows) {
    const other = r.conflicts.find((c) => c.type === "different");
    if (!other || other.type !== "different" || grouped.has(r.id)) continue;
    issues.push({
      key: `different-${r.id}`,
      tone: "amber",
      port: r.port!,
      title: `${name(r)} is listening on ${other.actual.join(", ")}, not ${r.port}`,
      detail: "Its configured port and the one it opened are different.",
      move: null,
      open: r.kind === "app" ? r : null,
    });
  }
  return issues;
}

const PORT_ERRORS = [
  /port\s+(\d{2,5})\s+(?:is|was)\s+already\s+in\s+use/gi, // Vite, Spring Boot
  /EADDRINUSE[^\n]*?:(\d{2,5})\b/g, // Node
  /:(\d{2,5}):\s*bind:\s*address already in use/gi, // Go, Docker
  /\('[^']*',\s*(\d{2,5})\)[^\n]*address already in use/gi, // Python
];
const ANSI = /\x1b\[[0-9;?]*[ -/]*[@-~]/g;

/** Port that the last launch reported as taken, read from its output. */
export function busyPort(log: string): number | null {
  const text = log.replace(ANSI, "");
  let last: { at: number; port: number } | null = null;
  for (const pattern of PORT_ERRORS) {
    for (const match of text.matchAll(pattern)) {
      if (!last || match.index! >= last.at) last = { at: match.index!, port: Number(match[1]) };
    }
  }
  return last && last.port <= 65535 ? last.port : null;
}
