// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import Modal from "../src/components/Modal";
import PortsView from "../src/components/PortsView";
import Sidebar from "../src/components/Sidebar";
import { api } from "../src/api";
import { useRunner } from "../src/useRunner";
import { usePoll } from "../src/usePoll";
import { confirm } from "@tauri-apps/plugin-dialog";
const windowMock = vi.hoisted(() => ({
  onCloseRequested: vi.fn(async (_listener: (e: { preventDefault: () => void }) => void) => () => {}),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => windowMock }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: vi.fn() }));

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
  fireEvent(screen.getByRole("dialog", { name: "Edit" }), new Event("cancel", { cancelable: true }));
  expect(close).toHaveBeenCalledOnce();
  view.unmount();
  expect(document.activeElement).toBe(button);
  button.remove();
});

it("does not call unavailable listener data conflict-free", () => {
  render(<PortsView rows={[]} loading={false} available={false} dockerUnknown={[]} onRefresh={vi.fn()} />);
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
          compose={{}}
          profiles={[]}
          states={{}}
          selectedConfigId="c"
          onSelect={vi.fn()}
          onAdd={vi.fn()}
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
  fireEvent.click(screen.getByTitle("Run"));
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
