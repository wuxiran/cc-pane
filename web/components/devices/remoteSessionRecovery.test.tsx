import "@/i18n";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import TerminalTabContent from "@/components/panes/TerminalTabContent";
import { TooltipProvider } from "@/components/ui/tooltip";
import { collectTerminalLeaves, createPanel } from "@/lib/paneTree";
import { collectTabs } from "@/lib/paneSessions";
import { attachDeviceSession, createDeviceSession } from "@/services/deviceService";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import type { DeviceSummary } from "@/types/device";
import { openRemoteSession, startRemoteSession } from "./openRemoteSession";

vi.mock("@/services/deviceService", () => ({
  attachDeviceSession: vi.fn(async () => undefined),
  createDeviceSession: vi.fn(async () => "created-on-windows"),
}));
vi.mock("@/components/panes/TerminalView", () => ({
  default: ({ sessionId, readOnly }: { sessionId?: string; readOnly?: boolean }) =>
    <div data-testid="terminal" data-read-only={Boolean(readOnly)}>{sessionId || "local launch"}</div>,
}));

const device: DeviceSummary = {
  id: "win", name: "Windows", connection: { kind: "direct", baseUrl: "http://127.0.0.1:1" },
  createdAt: "", hasToken: true, targetLabel: "Windows",
};
const project = { projectPath: "D:\\code\\fixture" };
const sessionId = "remote-pty";
const current = () => usePanesStore.getState();
const deviceTabs = () => current().exportLayoutSnapshotPayload().layouts
  .flatMap((layout) => collectTabs(layout.rootPane))
  .filter((tab) => tab.projectId?.startsWith("device:win:"));

function restoreWindow(readOnly: boolean) {
  current().addTab(current().rootPane.id, {
    ...project, projectId: "device:win:" + project.projectPath, sessionId,
  });
  const id = current().findTabBySessionAcrossLayouts(sessionId)!.tab.id;
  current().setSessionLeaseReadOnly(sessionId, readOnly);
  const payload = structuredClone(current().exportLayoutSnapshotPayload());
  expect(current().applyLayoutSnapshotPayload(payload)).toBe(true);
  const leaf = collectTerminalLeaves(deviceTabs()[0].terminalRootPane)[0];
  expect(leaf.savedSessionId).toBe(sessionId);
  expect(leaf.sessionId).toBeNull();
  return id;
}

function RemotePanel({ tabId }: { tabId: string }) {
  const tab = usePanesStore((s) => s.findTabAcrossLayouts(tabId)?.tab);
  if (!tab) return null;
  return (
    <TooltipProvider>
      <TerminalTabContent tab={tab} layoutActive onSessionCreated={vi.fn()} onTerminalRef={vi.fn()} />
    </TooltipProvider>
  );
}

describe("paired terminal recovery on a Mac", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    const pane = createPanel();
    usePanesStore.setState({
      rootPane: pane, activePaneId: pane.id, currentLayoutId: "base",
      layouts: [{ id: "base", name: "Base", rootPane: pane, activePaneId: pane.id }],
    });
    useTerminalStatusStore.setState({ statusMap: new Map() });
  });
  afterEach(() => { vi.restoreAllMocks(); });

  it("mounts the Web-created PTY without applying the Mac launch preflight to a Windows path", async () => {
    const id = await startRemoteSession(device, { path: project.projectPath }, null, "none");
    render(<RemotePanel tabId={id!} />);
    expect(screen.getByTestId("terminal")).toHaveTextContent("created-on-windows");
    expect(createDeviceSession).toHaveBeenCalledTimes(1);
  });

  it("keeps the restored read-only tab in its original layout until ordinary adoption succeeds", async () => {
    const id = restoreWindow(true);
    current().createLayout("Another");
    vi.mocked(attachDeviceSession).mockRejectedValueOnce({ code: "SESSION_CLAIMED", message: "held" });
    await expect(openRemoteSession(device, sessionId, project)).rejects.toMatchObject({ code: "SESSION_CLAIMED" });
    expect(deviceTabs()).toHaveLength(1);
    expect(deviceTabs()[0].leaseReadOnly).toBe(true);
    expect(await openRemoteSession(device, sessionId, project)).toBe(id);
    expect(current().currentLayoutId).toBe("base");
    expect(deviceTabs()).toHaveLength(1);
    expect(deviceTabs()[0].sessionId).toBe(sessionId);
    expect(deviceTabs()[0].leaseReadOnly).toBeFalsy();
    expect(createDeviceSession).not.toHaveBeenCalled();
  });

  it("shares the same tab between clicks before the terminal view has mounted", async () => {
    const ids = await Promise.all([openRemoteSession(device, sessionId, project), openRemoteSession(device, sessionId, project)]);
    expect(ids[0]).toBe(ids[1]);
    expect(attachDeviceSession).toHaveBeenCalledTimes(1);
    expect(deviceTabs()).toHaveLength(1);
  });

  it("ignores local daemon status when rehydrating a saved device session", () => {
    restoreWindow(false);
    expect(current().restoreLiveDaemonSessions([{ sessionId, status: "idle", updatedAt: 1, lastOutputAt: 1 }])).toBe(0);
    expect(current().getRestorableTabs().some(({ tab }) => tab.projectId?.startsWith("device:"))).toBe(false);
    expect(deviceTabs()[0].sessionId).toBeNull();
  });

  it.each([true, false])("requires explicit confirmation after refresh (previously read only: %s)", async (readOnly) => {
    const user = userEvent.setup();
    const id = restoreWindow(readOnly);
    render(<RemotePanel tabId={id} />);
    expect(attachDeviceSession).not.toHaveBeenCalled();
    expect(screen.queryByTestId("terminal")).toBeNull();
    vi.mocked(attachDeviceSession).mockRejectedValueOnce({ code: "SESSION_CLAIMED", message: "held" });
    await user.click(screen.getByRole("button", { name: /打开|Open/ }));
    expect(await screen.findByText(/30/)).toBeVisible();
    expect(screen.queryByTestId("terminal")).toBeNull();
    let approve!: () => void;
    vi.mocked(attachDeviceSession).mockImplementationOnce(() => new Promise<void>((resolve) => { approve = resolve; }));
    await user.click(screen.getByRole("button", { name: /打开|Open/ }));
    expect(screen.queryByTestId("terminal")).toBeNull();
    await act(async () => { approve(); });
    await waitFor(() => expect(screen.getByTestId("terminal")).toHaveTextContent(sessionId));
    expect(deviceTabs()).toHaveLength(1);
    expect(await openRemoteSession(device, sessionId, project)).toBe(id);
    expect(attachDeviceSession).toHaveBeenCalledTimes(2);
    expect(createDeviceSession).not.toHaveBeenCalled();
  });
});
