import { invoke } from "@tauri-apps/api/core";

export type Target = { env: string } | { arg: string };
export type FieldKind = "port" | "select" | "multiselect" | "text" | "toggle";

export interface Field {
  key: string;
  label: string;
  kind: FieldKind;
  target?: Target;
  default?: unknown;
  targetEditable: boolean;
}

export interface Profile {
  id: string;
  name: string;
  fields: Field[];
}

/** One way of launching part of an app; its id is also its process/console id. */
export interface LaunchConfig {
  id: string;
  name: string;
  /** Working folder, relative to the app folder (empty = the app folder itself). */
  folder: string;
  profileId: string;
  values: Record<string, unknown>;
  targets: Record<string, Target>;
  extraEnv: Record<string, string>;
}

export interface App {
  id: string;
  name: string;
  path: string;
  configs: LaunchConfig[];
  waitForReady: boolean;
}

export interface Group {
  id: string;
  name: string;
  configIds: string[];
  waitForReady: boolean;
}

export type RunState = "stopped" | "starting" | "running" | "stopping" | "crashed";

export interface StateEvent {
  id: string;
  state: RunState;
  url: string | null;
  exitCode: number | null;
  pid?: number | null;
}

export interface Snapshot {
  configError?: string | null;
  config: { apps: App[]; groups: Group[] };
  profiles: Profile[];
  states: StateEvent[];
  /** Launch configuration id -> compose file, relative to the app folder. */
  compose: Record<string, string>;
}

export type DockerStatus = "running" | "stopped" | "missing";

export interface GitInfo {
  state: "ok" | "notrepo" | "missing";
  branch: string | null;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  dirty: boolean;
  fetchFailed: boolean;
}

export interface GitBranches {
  current: string | null;
  local: string[];
  remote: string[];
}

export type ReleaseChannel = "prod" | "dev";

export interface UpdateInfo {
  channel: ReleaseChannel;
  current: string;
  latest: string | null;
  available: boolean;
  error: string | null;
}

export interface UpdateProgress {
  phase: "idle" | "downloading" | "ready" | "installing" | "failed";
  log: string;
  version: string | null;
}

export interface HostInfo {
  /** Saved setting; applies on the next launch. */
  enabled: boolean;
  /** This session's apps run in the background host. */
  active: boolean;
  notice: string | null;
  stale: boolean;
}

export interface ComposeInfo {
  status: DockerStatus;
  running: string[];
  /** Every service of the compose file, running or not. */
  services: string[];
}

export type PortConflict =
  | { type: "duplicate"; with: string[] }
  | { type: "inUse"; pid: number; process: string }
  | { type: "different"; actual: number[] };

export interface PortRow {
  id: string;
  app: string;
  name: string;
  kind: "app" | "docker";
  port: number | null;
  source: string | null;
  running: boolean;
  actual: number[];
  conflicts: PortConflict[];
}

export interface PortOverview {
  rows: PortRow[];
  inventoryAvailable: boolean;
  dockerUnknown: string[];
}

export interface LogPage {
  data: string;
  cursor: string;
  reset: boolean;
}

export interface CommandPreview {
  customEnv?: string[];
  windows: boolean;
  program: string;
  args: string[];
  command: string;
  cwd: string;
  env: Record<string, string>;
}

export const api = {
  getState: () => invoke<Snapshot>("get_state"),
  addApp: (path: string) => invoke<App>("add_app", { path }),
  addConfig: (appId: string, folder: string, profileId?: string) =>
    invoke<LaunchConfig>("add_config", { appId, folder, profileId: profileId ?? null }),
  removeConfig: (appId: string, configId: string) => invoke<void>("remove_config", { appId, configId }),
  saveApp: (app: App) => invoke<Record<string, string>>("save_app", { app }),
  removeApp: (id: string) => invoke<void>("remove_app", { id }),
  saveGroup: (group: Group) => invoke<void>("save_group", { group }),
  removeGroup: (id: string) => invoke<void>("remove_group", { id }),
  configOptions: (id: string, folder: string) =>
    invoke<Record<string, string[]>>("config_options", { id, folder }),
  previewCommand: (appPath: string, config: LaunchConfig) =>
    invoke<CommandPreview>("preview_command", { appPath, config }),
  portsOverview: (refresh: boolean, dockerRunning: boolean) =>
    invoke<PortOverview>("ports_overview", { refresh, dockerRunning }),
  portIsFree: (port: number) => invoke<boolean>("port_is_free", { port }),
  freePort: (start: number) => invoke<number | null>("free_port", { start }),
  startConfig: (id: string) => invoke<void>("start_config", { id }),
  stopConfig: (id: string) => invoke<void>("stop_config", { id }),
  restartConfig: (id: string) => invoke<void>("restart_config", { id }),
  /** Run / stop every configuration of an app. */
  startApp: (id: string) => invoke<void>("start_app", { id }),
  stopApp: (id: string) => invoke<void>("stop_app", { id }),
  startGroup: (id: string) => invoke<void>("start_group", { id }),
  stopGroup: (id: string) => invoke<void>("stop_group", { id }),
  dockerStatus: () => invoke<DockerStatus>("docker_status"),
  startDocker: () => invoke<void>("start_docker"),
  gitStatus: (id: string, fetch: boolean) => invoke<GitInfo>("git_status", { id, fetch }),
  gitBranches: (id: string) => invoke<GitBranches>("git_branches", { id }),
  gitCheckout: (id: string, branch: string) => invoke<void>("git_checkout", { id, branch }),
  gitPull: (id: string) => invoke<string>("git_pull", { id }),
  updateCheck: () => invoke<UpdateInfo>("update_check"),
  setReleaseChannel: (channel: ReleaseChannel) => invoke<void>("set_release_channel", { channel }),
  updateStart: (version: string) => invoke<void>("update_start", { version }),
  updateProgress: () => invoke<UpdateProgress>("update_progress"),
  updateRestart: (keepApps: boolean, version: string) => invoke<void>("update_restart", { keepApps, version }),
  hostInfo: () => invoke<HostInfo>("host_info"),
  setBackgroundHost: (enabled: boolean) => invoke<void>("set_background_host", { enabled }),
  hostKillStale: () => invoke<void>("host_kill_stale"),
  composeInfo: (id: string, expected: string) => invoke<ComposeInfo>("compose_info", { id, expected }),
  composeUp: (id: string, expected: string) => invoke<string>("compose_up", { id, expected }),
  composeStop: (id: string, expected: string) => invoke<string>("compose_stop", { id, expected }),
  openShell: (appId: string, configId: string | null, rows: number, cols: number) =>
    invoke<string>("open_shell", { appId, configId, rows, cols }),
  writeShell: (id: string, data: string) => invoke<void>("write_shell", { id, data }),
  resizeShell: (id: string, rows: number, cols: number) => invoke<void>("resize_shell", { id, rows, cols }),
  closeShell: (id: string) => invoke<void>("close_shell", { id }),
  readLog: (id: string, cursor: string) => invoke<LogPage>("read_log", { id, cursor }),
  clearLog: (id: string) => invoke<void>("clear_log", { id }),
  storeSecret: (id: string, key: string, value: string) => invoke<void>("store_secret", { id, key, value }),
  closeLauncher: () => invoke<void>("close_launcher"),
};

/** Summary state of several configs: stopping and starting take precedence. */
export function combinedState(states: Array<RunState | undefined>): RunState {
  for (const s of ["stopping", "starting", "running", "crashed"] as RunState[]) if (states.includes(s)) return s;
  return "stopped";
}

export const isActive = (s?: RunState) => s === "starting" || s === "running" || s === "stopping";
