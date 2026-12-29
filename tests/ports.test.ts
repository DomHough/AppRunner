import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type LaunchConfig, type PortConflict, type PortRow, type Profile } from "../src/api";
import { busyPort, configuredPort, nextFreePort, portField, portIssues } from "../src/ports";

const row = (name: string, port: number | null, patch: Partial<PortRow> = {}): PortRow => ({
  id: name,
  app: "Store",
  name,
  kind: "app",
  port,
  source: "launch argument",
  running: false,
  actual: [],
  conflicts: [],
  ...patch,
});
const duplicate: PortConflict = { type: "duplicate", with: ["x"] };
const inUse: PortConflict = { type: "inUse", pid: 42, process: "java" };
const all = () => true;

describe("port conflicts", () => {
  it("groups both sides and moves the one that is not running", () => {
    const [issue, ...rest] = portIssues(
      [
        row("Shop", 3000, { running: true, actual: [3000], conflicts: [duplicate] }),
        row("Office", 3000, { conflicts: [duplicate, inUse] }),
        row("API", 8080, { running: true, actual: [8080] }),
      ],
      all,
    );
    expect(rest).toEqual([]);
    expect(issue.title).toBe("Two configurations use port 3000");
    expect(issue.detail).toBe("Shop is running on it, so Office cannot start.");
    expect(issue.move?.id).toBe("Office");
    expect(issue.open?.id).toBe("Office");
  });

  it("says that one of them can run while neither does", () => {
    const [issue] = portIssues([row("A", 3000, { conflicts: [duplicate] }), row("B", 3000, { conflicts: [duplicate] })], all);
    expect(issue.detail).toBe("Only one of them can run at a time.");
    expect(issue.move?.id).toBe("B");
  });

  it("does not claim that a configuration on another port cannot start", () => {
    const issues = portIssues(
      [
        row("Shop", 3000, { running: true, actual: [3000], conflicts: [duplicate] }),
        row("Office", 3000, {
          running: true,
          actual: [3001],
          conflicts: [duplicate, inUse, { type: "different", actual: [3001] }],
        }),
      ],
      all,
    );
    expect(issues).toHaveLength(1);
    expect(issues[0].detail).toBe("Shop is running on it. Office is listening on 3001 instead.");
  });

  it("names another program that holds the port, and offers no move that would not work", () => {
    const [issue] = portIssues([row("Gateway", 9090, { conflicts: [inUse] })], () => false);
    expect(issue.title).toBe("Port 9090 is already in use");
    expect(issue.detail).toBe("java (PID 42) is using it, so Gateway cannot start.");
    expect(issue.move).toBeNull();
  });

  it("never offers to move a Docker service", () => {
    const [issue] = portIssues(
      [
        row("postgres", 5432, { kind: "docker", running: true, actual: [5432], conflicts: [duplicate] }),
        row("Worker", 5432, { conflicts: [duplicate] }),
      ],
      all,
    );
    expect(issue.title).toBe("postgres and Worker use port 5432");
    expect(issue.move?.id).toBe("Worker");
  });

  it("tells configurations with the same name apart", () => {
    const [issue] = portIssues(
      [
        row("API", 8080, { id: "1", running: true, actual: [8080], conflicts: [duplicate] }),
        row("API", 8080, { id: "2", app: "Billing", conflicts: [duplicate] }),
      ],
      all,
    );
    expect(issue.detail).toBe("Store / API is running on it, so Billing / API cannot start.");
  });

  it("reports an unexpected port on its own", () => {
    const [issue] = portIssues(
      [row("Shop", 3000, { running: true, actual: [3001], conflicts: [{ type: "different", actual: [3001] }] })],
      all,
    );
    expect(issue.tone).toBe("amber");
    expect(issue.title).toBe("Shop is listening on 3001, not 3000");
  });
});

describe("changing a port", () => {
  const profile: Profile = {
    id: "spring-boot",
    name: "Spring Boot",
    fields: [
      { key: "port", label: "Port", kind: "port", default: 8080, targetEditable: true, target: { env: "SERVER_PORT" } },
    ],
  };
  const config: LaunchConfig = {
    id: "c",
    name: "API",
    folder: "",
    profileId: "spring-boot",
    values: {},
    targets: {},
    extraEnv: {},
  };
  afterEach(() => vi.restoreAllMocks());

  it("uses the port setting unless something overrides it", () => {
    expect(portField(config, profile)?.key).toBe("port");
    expect(portField({ ...config, extraEnv: { SERVER_PORT: "9000" } }, profile)).toBeUndefined();
    expect(portField({ ...config, values: { jvmArgs: "-Dserver.port=9000" } }, profile)).toBeUndefined();
    expect(portField({ ...config, values: { args: "-p 9000" } }, profile)).toBeUndefined();
    expect(portField({ ...config, values: { args: "--portal -profile" } }, profile)?.key).toBe("port");
    expect(portField(config, { ...profile, fields: [] })).toBeUndefined();
  });

  it("falls back to the default only when the field was never set", () => {
    expect(configuredPort(config, profile)).toBe(8080);
    expect(configuredPort({ ...config, values: { port: 8085 } }, profile)).toBe(8085);
    expect(configuredPort({ ...config, values: { port: null } }, profile)).toBeNull();
  });

  it("skips ports that another configuration has claimed", async () => {
    vi.spyOn(api, "freePort").mockImplementation(async (start) => (start === 3002 ? 3003 : start));
    expect(await nextFreePort(3001, new Set([3000, 3001, 3003]))).toBe(3004);
  });

  it("gives up when no port is left", async () => {
    vi.spyOn(api, "freePort").mockImplementation(async (start) => (start > 65535 ? null : start));
    expect(await nextFreePort(65535, new Set([65535]))).toBeNull();
  });
});

describe("reading a crash", () => {
  it.each([
    ["Vite", "\x1b[31merror when starting dev server:\x1b[39m\r\nError: Port \x1b[1m3000\x1b[22m is already in use", 3000],
    ["Spring Boot", "Web server failed to start. Port 8080 was already in use.", 8080],
    ["Node", "Error: listen EADDRINUSE: address already in use :::4000\n    at Server.setupListenHandle", 4000],
    ["Go", "listen tcp :9090: bind: address already in use", 9090],
    [
      "Python",
      "[Errno 48] error while attempting to bind on address ('127.0.0.1', 8000): address already in use",
      8000,
    ],
  ])("finds the port in the output of %s", (_name, log, port) => {
    expect(busyPort(log)).toBe(port);
  });

  it("does not take a port from ordinary output", () => {
    expect(busyPort("Tomcat started on port 8080 (http)\nError: Cannot find module 'vite'")).toBeNull();
  });
});
