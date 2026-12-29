// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import Modal from "../src/components/Modal";
import PortsView from "../src/components/PortsView";
import Sidebar from "../src/components/Sidebar";
import { api, type Profile, type StateEvent } from "../src/api";
import App from "../src/App";
import GroupDialog from "../src/components/GroupDialog";
import type { Ports } from "../src/usePorts";
import { useRunner } from "../src/useRunner";
import { usePoll } from "../src/usePoll";
import { confirm } from "@tauri-apps/plugin-dialog";
const windowMock = vi.hoisted(() => ({
  onCloseRequested: vi.fn(async (_listener: (e: { preventDefault: () => void }) => void) => () => {}),
}));

// The terminal needs a real layout; its data flow is covered in logic.test.ts.
vi.mock("../src/components/ConsoleView", () => ({ default: () => <p>Console output</p> }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => windowMock }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: vi.fn(), open: vi.fn() }));

const config = { id: "c", name: "API", folder: "", profileId: "custom", values: {}, targets: {}, extraEnv: {} };
const app = { id: "a", name: "Example", path: "/", configs: [config], waitForReady: true };

beforeAll(() => {
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("names the modal, supports Escape cancellation, and restores focus", () => {
  const button = document.createElement("button");
  document.body.append(button);
  button.focus();
  const close = vi.fn();
  const view = render(
    <Modal label="Edit" onClose={close}>
      <input />
    </Modal>,
  );
  expect(document.activeElement).toBe(screen.getByRole("textbox"));
  const dialog = screen.getByRole("dialog", { name: "Edit" });
  fireEvent.mouseDown(screen.getByRole("textbox"));
  fireEvent.click(dialog);
  expect(close).not.toHaveBeenCalled();
  fireEvent(dialog, new Event("cancel", { cancelable: true }));
  expect(close).toHaveBeenCalledOnce();
  view.unmount();
  expect(document.activeElement).toBe(button);
  button.remove();
});

it("does not call unavailable listener data conflict-free", () => {
  const ports: Ports = {
    rows: [],
    issues: [],
    fieldOf: () => undefined,
    portOf: () => null,
    claimed: () => new Set(),
    holderOf: () => null,
    loading: false,
    available: false,
    dockerUnknown: [],
    refresh: vi.fn(),
  };
  render(<PortsView ports={ports} stateOf={() => "stopped"} onMove={vi.fn()} onOpen={vi.fn()} />);
  expect(screen.getByText("Listener data unavailable")).toBeTruthy();
  expect(screen.queryByText("No detected conflicts")).toBeNull();
});

it("saves a just-edited setting before a sidebar launch, even across selection changes", async () => {
  vi.spyOn(api, "getState").mockResolvedValue({
    config: { apps: [app], groups: [] },
    states: [],
    profiles: [],
    compose: {},
  });
  const saved = vi.spyOn(api, "saveApp").mockResolvedValue({});
  const started = vi.spyOn(api, "startConfig").mockResolvedValue();
  function Fixture() {
    const r = useRunner();
    return (
      <>
        <button onClick={() => r.edit({ ...app, name: "Changed" })}>Edit</button>
        <Sidebar
          apps={r.apps}
          groups={[]}
          states={{}}
          portOf={() => null}
          conflicts={0}
          portsOpen={false}
          selectedConfigId="c"
          onPorts={vi.fn()}
          onSelect={vi.fn()}
          onAdd={vi.fn()}
          onAddConfig={vi.fn()}
          onAppSettings={vi.fn()}
          onError={vi.fn()}
          onNewGroup={vi.fn()}
          onEditGroup={vi.fn()}
          onStartConfig={(id) => void r.run(() => api.startConfig(id))}
          onStopConfig={vi.fn()}
          onStartApp={vi.fn()}
          onStopApp={vi.fn()}
          onStartGroup={vi.fn()}
          onStopGroup={vi.fn()}
        />
      </>
    );
  }
  render(<Fixture />);
  fireEvent.click(await screen.findByRole("button", { name: "Example" }));
  fireEvent.click(screen.getByText("Edit"));
  fireEvent.click(screen.getByRole("button", { name: "Run API" }));
  await waitFor(() => expect(started).toHaveBeenCalledWith("c"));
  expect(saved).toHaveBeenCalledWith({ ...app, name: "Changed" });
  expect(saved.mock.invocationCallOrder[0]).toBeLessThan(started.mock.invocationCallOrder[0]);
});

it("keeps the app open on a failed save and retries before closing", async () => {
  vi.spyOn(api, "getState").mockResolvedValue({
    config: { apps: [app], groups: [] },
    states: [],
    profiles: [],
    compose: {},
  });
  const save = vi.spyOn(api, "saveApp").mockRejectedValueOnce("disk full").mockResolvedValue({});
  const close = vi.spyOn(api, "closeLauncher").mockResolvedValue();
  vi.mocked(confirm).mockResolvedValue(false);
  const { result } = renderHook(() => useRunner());
  await waitFor(() => expect(result.current.apps.length).toBe(1));
  act(() => result.current.edit({ ...app, name: "Changed" }));
  const request = windowMock.onCloseRequested.mock.calls.slice(-1)[0][0];
  const preventDefault = vi.fn();
  await act(async () => request({ preventDefault }));
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(confirm).toHaveBeenCalledOnce();
  expect(close).not.toHaveBeenCalled();
  await act(async () => request({ preventDefault }));
  expect(save).toHaveBeenCalledTimes(2);
  expect(close).toHaveBeenCalledOnce();
});

it("coalesces refreshes during a slow poll and rejects a stale response", async () => {
  let complete!: (value: string) => void;
  const load = vi.fn(
    async () =>
      new Promise<string>((resolve) => {
        complete = resolve;
      }),
  );
  const apply = vi.fn();
  const { result } = renderHook(() => usePoll(load, apply, 60000));
  await waitFor(() => expect(load).toHaveBeenCalledOnce());
  act(() => {
    result.current();
    result.current();
  });
  expect(load).toHaveBeenCalledOnce();
  await act(async () => complete("old"));
  expect(apply).not.toHaveBeenCalled();
  expect(load).toHaveBeenCalledTimes(2);
  await act(async () => complete("current"));
  expect(apply).toHaveBeenCalledExactlyOnceWith("current");
});

const web: Profile = {
  id: "web",
  name: "Web",
  fields: [
    { key: "port", label: "Port", kind: "port", default: 3000, targetEditable: true, target: { arg: "--port {value}" } },
  ],
};
const shop = { ...config, id: "shop", name: "Shop", profileId: "web", values: { port: 3000 } };
const office = { ...config, id: "office", name: "Office", profileId: "web", values: { port: 3000 } };

/** The whole window with a running Shop that holds port 3000 and an Office that crashed on it. */
function openWindow({ log = "", values = {} as Record<string, unknown>, spare = 0 } = {}) {
  const other = { ...shop, id: "spare", name: "Spare", values: { port: spare } };
  const configs = [{ ...office, values: { ...office.values, ...values } }, shop, ...(spare ? [other] : [])];
  const store = { ...app, configs };
  const states: StateEvent[] = [
    { id: "shop", state: "running", url: "http://localhost:3000", exitCode: null },
    { id: "office", state: "crashed", url: null, exitCode: 1 },
  ];
  vi.spyOn(api, "getState").mockResolvedValue({
    config: { apps: [store], groups: [] },
    states,
    profiles: [web],
    compose: {},
  });
  vi.spyOn(api, "portsOverview").mockResolvedValue({
    inventoryAvailable: true,
    dockerUnknown: [],
    rows: [
      {
        id: "office",
        app: "Example",
        name: "Office",
        kind: "app",
        port: 3000,
        source: "launch argument",
        running: false,
        actual: [],
        conflicts: [
          { type: "duplicate", with: ["Example / Shop"] },
          { type: "inUse", pid: 7, process: "node" },
        ],
      },
      {
        id: "shop",
        app: "Example",
        name: "Shop",
        kind: "app",
        port: 3000,
        source: "launch argument",
        running: true,
        actual: [3000],
        conflicts: [{ type: "duplicate", with: ["Example / Office"] }],
      },
    ],
  });
  vi.spyOn(api, "gitStatus").mockResolvedValue({
    state: "notrepo",
    branch: null,
    detached: false,
    upstream: null,
    ahead: 0,
    behind: 0,
    dirty: false,
    fetchFailed: false,
  });
  vi.spyOn(api, "dockerStatus").mockResolvedValue("missing");
  vi.spyOn(api, "hostInfo").mockResolvedValue({ enabled: false, active: false, notice: null, stale: false });
  vi.spyOn(api, "updateCheck").mockRejectedValue("offline");
  vi.spyOn(api, "configOptions").mockResolvedValue({});
  vi.spyOn(api, "previewCommand").mockRejectedValue("no preview");
  vi.spyOn(api, "readLog").mockResolvedValue({ data: log, cursor: "1", reset: false });
  vi.spyOn(api, "freePort").mockImplementation(async (from) => from);
  const calls: string[] = [];
  const free = vi.spyOn(api, "portIsFree").mockImplementation(async (port) => port !== 3000);
  const saved = vi.spyOn(api, "saveApp").mockImplementation(async () => {
    calls.push("save");
    return {};
  });
  const started = vi.spyOn(api, "startConfig").mockImplementation(async () => {
    calls.push("start");
  });
  render(<App />);
  return { calls, free, saved, started };
}

it("explains a crash on a taken port, then saves a free port before running on it", async () => {
  const { calls, saved, started } = openWindow({ log: "Error: Port 3000 is already in use\r\n" });
  fireEvent.click(await screen.findByRole("button", { name: "Office, crashed" }));
  const notice = await screen.findByRole("alert");
  expect(within(notice).getByText("Port 3000 is already in use")).toBeTruthy();
  expect(notice.textContent).toContain("Shop is running on it.");
  fireEvent.click(await within(notice).findByRole("button", { name: "Run on port 3001" }));
  await waitFor(() => expect(started).toHaveBeenCalledWith("office"));
  expect(calls).toEqual(["save", "start"]);
  const config = saved.mock.calls[0][0].configs;
  expect(config.map((c) => [c.id, c.values.port])).toEqual([
    ["office", 3001],
    ["shop", 3000],
  ]);
});

it("names the holder and avoids claimed ports before the listeners are known", async () => {
  openWindow({ log: "Error: listen EADDRINUSE: address already in use 127.0.0.1:3000\r\n", spare: 3001 });
  vi.mocked(api.portsOverview).mockReturnValue(new Promise(() => {}));
  fireEvent.click(await screen.findByRole("button", { name: "Office, crashed" }));
  const notice = await screen.findByRole("alert");
  expect(notice.textContent).toContain("Shop is running on it.");
  expect(await within(notice).findByRole("button", { name: "Run on port 3002" })).toBeTruthy();
});

it("offers the next port when the suggested one was taken in the meantime", async () => {
  const { free, saved, started } = openWindow();
  fireEvent.click(await screen.findByRole("button", { name: "Office, crashed" }));
  const button = await screen.findByRole("button", { name: "Run on port 3001" });
  free.mockImplementation(async (port) => port > 3001);
  vi.mocked(api.freePort).mockImplementation(async (from) => Math.max(from, 3002));
  fireEvent.click(button);
  expect(await screen.findByRole("button", { name: "Run on port 3002" })).toBeTruthy();
  expect(saved).not.toHaveBeenCalled();
  expect(started).not.toHaveBeenCalled();
});

it("sends to Settings when the port field would not change the port", async () => {
  const { saved } = openWindow({ values: { args: "--port 3000" } });
  fireEvent.click(await screen.findByRole("button", { name: "Office, crashed" }));
  const notice = await screen.findByRole("alert");
  expect(within(notice).queryByRole("button", { name: /Run on port/ })).toBeNull();
  fireEvent.click(within(notice).getByRole("button", { name: "Open Settings" }));
  expect(await screen.findByLabelText("Working folder")).toBeTruthy();
  expect(saved).not.toHaveBeenCalled();
});

it("moves the stopped configuration from the Ports view without starting it", async () => {
  const { saved, started } = openWindow();
  const ports = await screen.findByRole("button", { name: /Ports/ });
  await waitFor(() => expect(ports.textContent).toContain("1 conflict"));
  fireEvent.click(ports);
  expect(await screen.findByText("Two configurations use port 3000")).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Move Office to 3001" }));
  await waitFor(() => expect(saved).toHaveBeenCalledOnce());
  expect(saved.mock.calls[0][0].configs[0].values.port).toBe(3001);
  expect(started).not.toHaveBeenCalled();
});

it("keeps a new secret out of the saved settings", async () => {
  const { saved } = openWindow();
  const secret = vi.spyOn(api, "storeSecret").mockResolvedValue();
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  fireEvent.change(screen.getByLabelText("New variable name"), { target: { value: "API_KEY" } });
  fireEvent.click(screen.getByLabelText("Secret"));
  fireEvent.change(screen.getByLabelText("New variable value"), { target: { value: "hunter2" } });
  expect(screen.getByLabelText("New variable value").getAttribute("type")).toBe("password");
  fireEvent.click(screen.getByRole("button", { name: "Add" }));
  await waitFor(() => expect(saved).toHaveBeenCalled());
  expect(secret).toHaveBeenCalledWith("office", "API_KEY", "hunter2");
  expect(JSON.stringify(saved.mock.calls)).not.toContain("hunter2");
});

it("edits the order of a group", () => {
  const save = vi.fn();
  const store = { ...app, configs: [office, shop, config] };
  const group = { id: "g", name: "Checkout", configIds: ["office", "shop"], waitForReady: true };
  render(
    <GroupDialog group={group} apps={[store]} isNew={false} onCancel={vi.fn()} onSave={save} onDelete={vi.fn()} />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Move Office down" }));
  fireEvent.click(screen.getByRole("button", { name: "Add API to the group" }));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect(save).toHaveBeenCalledWith({ ...group, configIds: ["shop", "office", "c"] });
});
