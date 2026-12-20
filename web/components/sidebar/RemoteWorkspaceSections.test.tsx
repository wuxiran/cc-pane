import "@/i18n";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useDevicesStore } from "@/stores/useDevicesStore";
import { getDeviceSnapshot, listDevices } from "@/services/deviceService";
import { isTauriRuntime } from "@/services/runtime";
import { openRemoteSession, startRemoteSession } from "@/components/devices/openRemoteSession";
import type { DeviceSnapshot, DeviceSummary } from "@/types/device";
import RemoteWorkspaceSections from "./RemoteWorkspaceSections";

vi.mock("@/services/runtime", async (original) => ({
  ...await original<typeof import("@/services/runtime")>(),
  isTauriRuntime: vi.fn(() => true),
}));
vi.mock("@/services/deviceService", () => ({ listDevices: vi.fn(), getDeviceSnapshot: vi.fn() }));
vi.mock("@/components/devices/openRemoteSession", () => ({
  openRemoteSession: vi.fn(async () => "attached"),
  startRemoteSession: vi.fn(async () => "new"),
}));

const win: DeviceSummary = {
  id: "win", name: "Windows 5090", hasToken: true, createdAt: "",
  targetLabel: "studio.ts.net", connection: { kind: "direct", baseUrl: "https://studio.ts.net" },
};
const root = "D:\\Drive\\erp";
const project = root + "\\server";
const online: DeviceSnapshot = {
  deviceId: win.id, online: true, errorKind: null, error: null, info: null,
  environment: {
    node: { installed: false, version: null }, git: { installed: true, version: "2" },
    cliTools: [
      { id: "claude", displayName: "Claude Code", installed: true, version: "2" },
      { id: "codex", installed: false, version: null },
    ],
  },
  workspaces: [{ id: "w", name: "erp", alias: "ERP Team", path: root, projects: [{ id: "p", path: project }] }],
  sessions: [{ sessionId: "s1", status: "idle", lastOutputAt: 10 }],
  launches: [{ ptySessionId: "s1", projectName: "server", projectPath: project, cliTool: "claude",
    workspaceName: "erp", lastPrompt: null, launchedAt: "" }],
};

describe("remote workspaces in Explorer", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useDevicesStore.setState({ devices: [], loaded: false, snapshots: {}, refreshing: {} });
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    vi.mocked(listDevices).mockResolvedValue([win]);
    vi.mocked(getDeviceSnapshot).mockResolvedValue(online);
  });
  afterEach(() => vi.useRealTimers());

  it("uses the target's CLI list, real workspace name and exact Windows paths", async () => {
    const user = userEvent.setup();
    render(<RemoteWorkspaceSections active />);
    await user.click(await screen.findByText(win.name));
    await user.click(await screen.findByText("ERP Team"));
    const row = screen.getByTitle(project);
    expect(within(row).getByText("server")).toBeVisible();
    await user.click(within(row).getByRole("button"));
    expect(screen.queryByText("codex")).toBeNull();
    await user.click(screen.getByRole("menuitem", { name: "Claude Code" }));
    expect(startRemoteSession).toHaveBeenCalledWith(win, { path: project, name: "server" },
      { name: "erp", path: root }, "claude");
    await user.click(screen.getByRole("button", { name: /server.*claude.*idle/i }));
    expect(openRemoteSession).toHaveBeenCalledWith(win, "s1", {
      projectPath: project, projectName: "server", cliTool: "claude",
    });
  });

  it("launches a remote project from the right-click menu like a local one", async () => {
    const user = userEvent.setup();
    render(<RemoteWorkspaceSections active />);
    await user.click(await screen.findByText(win.name));
    await user.click(await screen.findByText("ERP Team"));
    fireEvent.contextMenu(screen.getByTitle(project));
    await user.click(await screen.findByRole("menuitem", { name: "Claude Code" }));
    expect(startRemoteSession).toHaveBeenCalledWith(win, { path: project, name: "server" },
      { name: "erp", path: root }, "claude");
  });

  it("keeps duplicate names on different devices separate and hides stale projects when offline", async () => {
    const user = userEvent.setup();
    const other = { ...win, name: "Second", id: "other" };
    vi.mocked(listDevices).mockResolvedValue([win, other]);
    vi.mocked(getDeviceSnapshot).mockImplementation(async (id) => ({ ...online, deviceId: id }));
    render(<RemoteWorkspaceSections active />);
    await user.click(await screen.findByText(win.name));
    await user.click(screen.getByText(other.name));
    const second = within(screen.getByRole("region", { name: other.name }));
    await user.click(second.getByText("ERP Team"));
    expect(screen.getAllByTitle(project)).toHaveLength(1);
    await user.click(second.getByText("idle"));
    expect(openRemoteSession).toHaveBeenCalledWith(other, "s1", expect.anything());
    act(() => useDevicesStore.setState((state) => ({ snapshots: { ...state.snapshots,
      other: { ...online, deviceId: other.id, online: false, errorKind: "unauthorized" },
    } })));
    expect(second.queryByTitle(project)).toBeNull();
    expect(second.getByRole("status")).toHaveTextContent(/令牌|token/i);
    expect(screen.getAllByText("ERP Team")).toHaveLength(1);
  });

  it("skips archived entries and empty system workspaces, and allows shell without a remote CLI", async () => {
    const user = userEvent.setup();
    const other = { id: "other", name: "other", projects: [] };
    vi.mocked(getDeviceSnapshot).mockResolvedValue({
      ...online, environment: null, sessions: [], workspaces: [
        { ...other, archivedAt: "2026-12-01" },
        { ...other, id: "sys", name: "default", isDefault: true },
        { ...other, id: "chat", name: "agent-chat", isAgentChat: true },
        { id: "w", name: "erp", path: root, projects: [
          { id: "archived", path: "old", archivedAt: "2026-12-01" },
          { id: "live", path: project, alias: "Server alias" },
        ] },
      ],
    });
    render(<RemoteWorkspaceSections active />);
    await user.click(await screen.findByText(win.name));
    await user.click(await screen.findByText("erp"));
    expect(screen.queryByText(/^(default|agent-chat|other|old)$/)).toBeNull();
    expect(screen.getByText("Server alias")).toBeVisible();
    await user.click(within(screen.getByTitle(project)).getByRole("button"));
    await user.click(screen.getByRole("menuitem"));
    expect(startRemoteSession).toHaveBeenCalledWith(win, { path: project, name: "Server alias" },
      { name: "erp", path: root }, "none");
  });

  it("polls only expanded devices in the active workspace view and stops on unmount", async () => {
    vi.useFakeTimers();
    useDevicesStore.setState({ devices: [win], loaded: true });
    const view = render(<RemoteWorkspaceSections active />);
    const toggle = () => fireEvent.click(screen.getByText(win.name));
    const tick = () => act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    await tick();
    expect(getDeviceSnapshot).not.toHaveBeenCalled();
    toggle();
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(2);
    view.rerender(<RemoteWorkspaceSections active={false} />);
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(2);
    view.rerender(<RemoteWorkspaceSections active />);
    toggle();
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(3);
    toggle();
    view.unmount();
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(4);
  });

  it("does not fetch devices in web mode or add an empty group on an unpaired desktop", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    const view = render(<RemoteWorkspaceSections active />);
    expect(listDevices).not.toHaveBeenCalled();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    vi.mocked(listDevices).mockResolvedValue([]);
    await act(async () => view.rerender(<RemoteWorkspaceSections active />));
    expect(listDevices).toHaveBeenCalledOnce();
    expect(view.container).toBeEmptyDOMElement();
    expect(getDeviceSnapshot).not.toHaveBeenCalled();
  });
});
