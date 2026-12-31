import "@/i18n";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useDevicesStore } from "@/stores/useDevicesStore";
import { getDeviceSnapshot, listDevices } from "@/services/deviceService";
import { isTauriRuntime } from "@/services/runtime";
import { openRemoteSession, startRemoteSession } from "@/components/devices/openRemoteSession";
import type { DeviceSnapshot, DeviceSummary } from "@/types/device";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useExplorerSectionsStore } from "@/stores/useExplorerSectionsStore";
import { prepareRemoteWorkspace } from "@/services/sshMachineService";
import { useDialogStore } from "@/stores/useDialogStore";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { useSshMachinesStore } from "@/stores/useSshMachinesStore";
import type { LaunchProfile, SshMachine } from "@/types";
import ExplorerView from "./ExplorerView";

vi.mock("@/services/runtime", async (original) => ({
  ...await original<typeof import("@/services/runtime")>(),
  isTauriRuntime: vi.fn(() => true),
}));
vi.mock("@/services/deviceService", () => ({ listDevices: vi.fn(), getDeviceSnapshot: vi.fn() }));
vi.mock("@/components/devices/openRemoteSession", () => ({
  openRemoteSession: vi.fn(async () => "attached"),
  startRemoteSession: vi.fn(async () => "new"),
}));

vi.mock("./WorkspaceTree", async () => {
  const { default: Switcher } = await import("./WorkspaceDeviceSwitcher");
  return { default: () => <div><Switcher device={null} />local-tree</div> };
});
vi.mock("./RecentSessionsSection", () => ({ default: () => null }));
vi.mock("./TaskBoardView", () => ({ default: () => null }));

vi.mock("@/services/sshMachineService", async (original) => ({
  ...await original<typeof import("@/services/sshMachineService")>(),
  listSshMachines: vi.fn(async () => []),
  prepareRemoteWorkspace: vi.fn(async () => "/data/remote-workspaces/ab/server@win"),
}));

const view = () => <TooltipProvider><ExplorerView onOpenTerminal={vi.fn()} /></TooltipProvider>;
async function pick(user: ReturnType<typeof userEvent.setup>, from: RegExp, to: RegExp) {
  await user.click(screen.getByRole("button", { name: from }));
  await user.click(await screen.findByRole("menuitemradio", { name: to }));
}
const LOCAL = /本机工作空间|Local workspaces/;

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
    useSshMachinesStore.setState({ machines: [] });
    useDevicesStore.setState({ devices: [], loaded: false, snapshots: {}, refreshing: {} });
    useExplorerSectionsStore.setState({ explorerMode: "workspaces", workspacesCollapsed: false, workspaceDeviceId: win.id });
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    vi.mocked(listDevices).mockResolvedValue([win]);
    vi.mocked(getDeviceSnapshot).mockResolvedValue(online);
  });
  afterEach(() => vi.useRealTimers());

  it("uses the target's CLI list, real workspace name and exact Windows paths", async () => {
    const user = userEvent.setup();
    render(view());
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
    render(view());
    await user.click(await screen.findByText("ERP Team"));
    fireEvent.contextMenu(screen.getByTitle(project));
    await user.click(await screen.findByRole("menuitem", { name: "Claude Code" }));
    expect(startRemoteSession).toHaveBeenCalledWith(win, { path: project, name: "server" },
      { name: "erp", path: root }, "claude");
  });

  const machine = { id: "m1", name: "Win", host: "studio.ts.net", port: 22, authMethod: "key", tags: [] } as unknown as SshMachine;
  const profile = (id: string, targetTools: string[]) => ({ id, name: id, targetTools }) as unknown as LaunchProfile;

  it("opens a remote project with Claude on this computer and the chosen credentials", async () => {
    const user = userEvent.setup();
    useSshMachinesStore.setState({ machines: [machine] });
    useLaunchProfilesStore.setState({ loaded: true, profiles: [profile("work", ["claude"]), profile("codex-only", ["codex"])] });
    useDialogStore.setState({ pendingLaunch: null, launcherOpen: false, launcherContext: null });
    render(view());
    await user.click(await screen.findByText("ERP Team"));
    const openMenu = async () => {
      await user.click(within(screen.getByTitle(project)).getByRole("button"));
      screen.getByRole("menuitem", { name: /本机 Claude|Claude on this computer/ }).focus();
      await user.keyboard("{ArrowRight}");
    };

    await openMenu();
    expect(screen.queryByRole("menuitem", { name: "codex-only" })).toBeNull();
    await user.click(await screen.findByRole("menuitem", { name: "work" }));
    expect(prepareRemoteWorkspace).toHaveBeenCalledWith("m1", project);
    await waitFor(() => expect(useDialogStore.getState().pendingLaunch).toMatchObject({
      path: "/data/remote-workspaces/ab/server@win", cliTool: "claude", launchProfileId: "work",
    }));
    // 会话在本机跑，不能走对端启动
    expect(startRemoteSession).not.toHaveBeenCalled();

    await openMenu();
    await user.click(await screen.findByRole("menuitem", { name: /供应商与账号|provider and account/ }));
    await waitFor(() => expect(useDialogStore.getState().launcherContext).toEqual({
      manualPath: "/data/remote-workspaces/ab/server@win", cliTool: "claude",
    }));
  });

  it("asks which SSH host to use when several share the device's host name", async () => {
    const user = userEvent.setup();
    useSshMachinesStore.setState({ machines: [
      { ...machine, user: "root" },
      { ...machine, id: "m2", name: "Other", user: "me", port: 2222 },
      { ...machine, id: "m3", name: "Elsewhere", host: "nas.ts.net" },
    ] });
    useLaunchProfilesStore.setState({ loaded: true, profiles: [] });
    useDialogStore.setState({ pendingLaunch: null });
    render(view());
    await user.click(await screen.findByText("ERP Team"));
    await user.click(within(screen.getByTitle(project)).getByRole("button"));
    screen.getByRole("menuitem", { name: /本机 Claude|Claude on this computer/ }).focus();
    await user.keyboard("{ArrowRight}");
    expect(await screen.findByRole("menuitem", { name: "Win (root@studio.ts.net:22)" })).toBeVisible();
    expect(screen.queryByRole("menuitem", { name: /Elsewhere/ })).toBeNull();
    screen.getByRole("menuitem", { name: "Other (me@studio.ts.net:2222)" }).focus();
    await user.keyboard("{ArrowRight}");
    await user.click(await screen.findByRole("menuitem", { name: /默认|default/i }));
    expect(prepareRemoteWorkspace).toHaveBeenCalledWith("m2", project);
  });

  it("opens a typed folder over SSH while the device's CC-Panes is not running", async () => {
    const user = userEvent.setup();
    useSshMachinesStore.setState({ machines: [machine] });
    useLaunchProfilesStore.setState({ loaded: true, profiles: [] });
    useDialogStore.setState({ pendingLaunch: null });
    vi.mocked(getDeviceSnapshot).mockResolvedValue({ ...online, online: false, errorKind: "error" });
    render(view());
    await user.type(await screen.findByRole("textbox", { name: /远程目录|Remote folder/ }), "D:/app");
    await user.click(screen.getByRole("button", { name: /^(打开|Open)$/ }));
    await user.click((await screen.findAllByRole("menuitem"))[0]);
    expect(prepareRemoteWorkspace).toHaveBeenCalledWith("m1", "D:/app");
    await waitFor(() => expect(useDialogStore.getState().pendingLaunch?.launchProfileId).toBeUndefined());
  });

  it("switches between this computer and devices, showing one at a time", async () => {
    const user = userEvent.setup();
    const other = { ...win, name: "Second", id: "other" };
    useExplorerSectionsStore.setState({ workspaceDeviceId: null, workspacesCollapsed: true });
    vi.mocked(listDevices).mockResolvedValue([win, other]);
    vi.mocked(getDeviceSnapshot).mockImplementation(async (id) => ({ ...online, deviceId: id }));
    render(view());
    await waitFor(() => expect(useDevicesStore.getState().loaded).toBe(true));
    expect(screen.getByText("local-tree")).toBeVisible();
    expect(screen.queryByText(win.name)).toBeNull();
    expect(getDeviceSnapshot).not.toHaveBeenCalled();

    // 收起状态下切换也会展开
    await pick(user, LOCAL, /Second/);
    expect(useExplorerSectionsStore.getState()).toMatchObject({ workspaceDeviceId: "other", workspacesCollapsed: false });
    expect(screen.getByText("local-tree")).not.toBeVisible();
    await user.click(await screen.findByText("ERP Team"));
    await user.click(screen.getByText("idle"));
    expect(openRemoteSession).toHaveBeenCalledWith(other, "s1", expect.anything());

    await pick(user, /Second/, /Windows 5090/);
    expect(screen.getByRole("region", { name: win.name })).toBeVisible();
    expect(screen.queryByRole("region", { name: other.name })).toBeNull();
    expect(screen.queryByTitle(project)).toBeNull();

    await pick(user, /Windows 5090/, /^(本机|This computer)$/);
    expect(screen.getByText("local-tree")).toBeVisible();
    expect(screen.queryByRole("region", { name: win.name })).toBeNull();
  });

  it("hides stale projects when offline and falls back to local when the device is removed", async () => {
    const user = userEvent.setup();
    render(view());
    await user.click(await screen.findByText("ERP Team"));
    expect(screen.getByTitle(project)).toBeVisible();
    act(() => useDevicesStore.setState({ snapshots: {
      win: { ...online, online: false, errorKind: "unauthorized" },
    } }));
    expect(screen.queryByTitle(project)).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent(/令牌|token/i);
    act(() => useDevicesStore.setState({ devices: [] }));
    expect(screen.queryByRole("region", { name: win.name })).toBeNull();
    expect(screen.getByText("local-tree")).toBeVisible();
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
    render(view());
    await user.click(await screen.findByText("erp"));
    expect(screen.queryByText(/^(default|agent-chat|other|old)$/)).toBeNull();
    expect(screen.getByText("Server alias")).toBeVisible();
    await user.click(within(screen.getByTitle(project)).getByRole("button"));
    await user.click(screen.getByRole("menuitem", { name: /Shell/i }));
    expect(startRemoteSession).toHaveBeenCalledWith(win, { path: project, name: "Server alias" },
      { name: "erp", path: root }, "none");
  });

  it("polls only the selected device while its list is visible", async () => {
    vi.useFakeTimers();
    useDevicesStore.setState({ devices: [win, { ...win, id: "other", name: "Second" }], loaded: true });
    useExplorerSectionsStore.setState({ workspaceDeviceId: null });
    const rendered = render(view());
    const tick = () => act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    const update = (state: Partial<ReturnType<typeof useExplorerSectionsStore.getState>>) =>
      act(async () => useExplorerSectionsStore.setState(state));
    await tick();
    expect(getDeviceSnapshot).not.toHaveBeenCalled();
    await update({ workspaceDeviceId: win.id });
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(2);
    await update({ explorerMode: "tasks" });
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(2);
    await update({ explorerMode: "workspaces" });
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(3);
    await update({ workspacesCollapsed: true });
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(3);
    await update({ workspacesCollapsed: false });
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(4);
    rendered.unmount();
    await tick();
    expect(getDeviceSnapshot).toHaveBeenCalledTimes(4);
    expect(vi.mocked(getDeviceSnapshot).mock.calls.every(([id]) => id === win.id)).toBe(true);
  });

  it("shows only the local tree in web mode", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    useDevicesStore.setState({ devices: [win] });
    await act(async () => { render(view()); });
    expect(listDevices).not.toHaveBeenCalled();
    expect(getDeviceSnapshot).not.toHaveBeenCalled();
    expect(screen.getByText("local-tree")).toBeVisible();
    expect(screen.queryByRole("region", { name: win.name })).toBeNull();
  });
});
