import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceSummary } from "@/types/device";

vi.mock("@/services/deviceService", () => ({
  attachDeviceSession: vi.fn(async () => undefined),
  createDeviceSession: vi.fn(async () => "remote-new"),
}));

import { attachDeviceSession, createDeviceSession } from "@/services/deviceService";
import { collectPanels } from "@/lib/paneTree";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { openRemoteSession, startRemoteSession } from "./openRemoteSession";

const device: DeviceSummary = {
  id: "dev-1",
  name: "gpu-box",
  connection: { kind: "ssh", machineId: "m1", remotePort: 18765 },
  createdAt: "",
  hasToken: true,
  targetLabel: "dev@gpu-box",
};

describe("openRemoteSession", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useTerminalStatusStore.setState({ statusMap: new Map() });
  });

  it("registers the session, marks it live and adopts it as a reattaching tab", async () => {
    const tabId = await openRemoteSession(device, "remote-1", {
      projectPath: "/srv/api",
      projectName: "api",
      cliTool: "claude",
    });

    expect(attachDeviceSession).toHaveBeenCalledWith("dev-1", "remote-1");
    // 没有 live 标记，恢复路径会把它当死会话在本机新建（用的是对端路径）
    expect(useTerminalStatusStore.getState().statusMap.has("remote-1")).toBe(true);
    const tab = collectPanels(usePanesStore.getState().rootPane)
      .flatMap((panel) => panel.tabs)
      .find((item) => item.id === tabId);
    expect(tab?.title).toBe("gpu-box · api");
    const leaf = tab?.terminalRootPane;
    // 写成待重连的 savedSession，由恢复路径接到对端 PTY，而不是新建
    expect(leaf?.type === "leaf" ? leaf.savedSessionId : null).toBe("remote-1");
  });

  it("focuses the matching device tab instead of reattaching the same live session", async () => {
    const store = usePanesStore.getState();
    const pane = store.rootPane.id;
    const path = "D:\\code\\api";
    store.addTab(pane, { projectId: "device:dev-1:" + path, projectPath: path, sessionId: "win-live" });
    const id = usePanesStore.getState().findTabBySessionAcrossLayouts("win-live")!.tab.id;
    store.addTab(pane, { projectId: "local", projectPath: path, sessionId: "local-live" });

    expect(await openRemoteSession(device, "win-live", { projectPath: path })).toBe(id);
    expect(attachDeviceSession).not.toHaveBeenCalled();
    expect(usePanesStore.getState().activePane()?.activeTabId).toBe(id);
  });

  it("leaves an occupied PTY unopened and retries ordinary attachment on the next click", async () => {
    const session = "claimed-old";
    const meta = { projectPath: "D:\\code\\old" };
    vi.mocked(attachDeviceSession).mockRejectedValueOnce({ code: "SESSION_CLAIMED" });
    await expect(openRemoteSession(device, session, meta)).rejects.toMatchObject({ code: "SESSION_CLAIMED" });
    expect(useTerminalStatusStore.getState().statusMap.has(session)).toBe(false);
    expect(usePanesStore.getState().findTabBySessionAcrossLayouts(session)).toBeFalsy();
    expect(await openRemoteSession(device, session, meta)).toBeTruthy();
    expect(attachDeviceSession).toHaveBeenCalledTimes(2);
    expect(createDeviceSession).not.toHaveBeenCalled();
  });

  it("keeps a read-only tab locked until an explicit device retry succeeds", async () => {
    const session = "claimed-tab";
    const meta = { projectPath: "D:\\code\\readonly" };
    const state = usePanesStore.getState();
    state.addTab(state.rootPane.id, { ...meta, projectId: "device:dev-1:" + meta.projectPath, sessionId: session });
    state.setSessionLeaseReadOnly(session, true);
    const current = () => usePanesStore.getState().findTabBySessionAcrossLayouts(session)!.tab;
    const initial = current().id;
    vi.mocked(attachDeviceSession).mockRejectedValueOnce({ code: "SESSION_CLAIMED" });
    await expect(openRemoteSession(device, session, meta)).rejects.toMatchObject({ code: "SESSION_CLAIMED" });
    expect(current().leaseReadOnly).toBe(true);
    expect(await openRemoteSession(device, session, meta)).toBe(initial);
    expect(current().leaseReadOnly).toBe(false);
    expect(attachDeviceSession).toHaveBeenCalledTimes(2);
    expect(createDeviceSession).not.toHaveBeenCalled();
  });

  it("creates the session on the device before opening it", async () => {
    await startRemoteSession(device, { path: "/srv/web", name: "web" }, { name: "prod", path: "/srv" }, "codex");

    expect(createDeviceSession).toHaveBeenCalledWith("dev-1", expect.objectContaining({
      projectPath: "/srv/web",
      workspaceName: "prod",
      cliTool: "codex",
    }));
    expect(useTerminalStatusStore.getState().statusMap.has("remote-new")).toBe(true);
  });
});
