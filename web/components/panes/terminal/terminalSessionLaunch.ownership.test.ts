// PR #290 评审 P1 回归：daemon 的 S→R 冷恢复去重把别的格子已拥有的 R 还给第二个格子。
// 旧行为：第二个格子照样绑 R（同挂两格），回滚时 R !== S 还会把 R 杀掉。
// 新行为：认领失败 → 不绑、不杀，本格改为引用 R 的指针视图。
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { usePanesStore } from "@/stores";
import { useSessionOwnershipStore } from "@/stores/useSessionOwnershipStore";
import { createTerminalSlotHolder } from "@/lib/terminalSlot";
import { findSessionPointer } from "@/stores/panes/sessionReferences";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";

const createSession = vi.fn();
vi.mock("@/services", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services")>()),
  terminalService: { createSession: (...args: unknown[]) => createSession(...args) },
  sessionRestoreService: { clearOutput: vi.fn(async () => {}) },
  getRecoverySnapshot: vi.fn(async () => null),
}));
vi.mock("@/services/terminalService", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/terminalService")>()),
  ensureListeners: vi.fn(async () => {}),
}));
vi.mock("@/services/terminalRestoreBarrier", () => ({
  waitForTerminalRestoreBarrierWithDeadline: vi.fn(async () => {}),
}));

const { launchOrAttachTerminalSession } = await import("./terminalSessionLaunch");

const R = "replacement-r";

function tab(id: string, leafFields: Partial<TerminalPaneLeaf>): Tab {
  const leaf: TerminalPaneLeaf = { type: "leaf", id: `${id}-leaf`, sessionId: null, ...leafFields };
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/ws/p",
    sessionId: leaf.sessionId ?? null, terminalRootPane: leaf, activeTerminalPaneId: leaf.id,
  };
}

function install(tabs: Tab[]) {
  const panel: Panel = { type: "panel", id: "p1", tabs, activeTabId: tabs[0].id };
  usePanesStore.setState({
    rootPane: panel, activePaneId: "p1", currentLayoutId: "l1", poppedOutTabs: new Set(), closedTabs: [],
    layouts: [{ id: "l1", name: "One", kind: "normal", rootPane: panel, activePaneId: "p1" }],
  });
}

function deps(tabId: string) {
  const ref = <T,>(current: T) => ({ current });
  return {
    props: { projectPath: "/ws/p", tabId, paneId: `${tabId}-leaf` },
    term: { cols: 80, rows: 24, write: (_d: string, cb?: () => void) => cb?.() } as unknown as Terminal,
    slot: createTerminalSlotHolder(),
    isMounted: () => true,
    initGeometryEpoch: 0,
    drivesBackendPty: false,
    currentSessionIdRef: ref<string | null>(null),
    wakeStateRef: ref(null),
    geometryEpochRef: ref(0),
    readOnlyRef: ref(false),
    resizeBackendPtyRef: ref(false),
    isSshRef: ref(false),
    onReconnectRef: ref(undefined),
    onSessionCreatedRef: ref(vi.fn()),
    onLaunchErrorRef: ref(vi.fn()),
    restoreLaunchStartedRef: ref(false),
    deferredRestoreRef: ref(false),
    layoutSchedulerRef: ref(null),
    debugLog: vi.fn(),
    logRestoreEvent: vi.fn(),
    reportRestoreLaunchState: vi.fn(),
    renderTerminalData: (d: string) => d,
    renderCheckpointData: (d: string) => d,
    writeTerminalData: vi.fn(async () => {}),
    syncTrackedBufferType: vi.fn(),
    bindSessionCallbacks: vi.fn(async () => {}),
    unbindSessionCallbacks: vi.fn(),
    killDuplicateSessionAfterCreate: vi.fn(async () => {}),
    killSessionOnUnmounted: vi.fn(),
  };
}

describe("launchOrAttachTerminalSession ownership", () => {
  beforeEach(() => {
    createSession.mockReset();
    useSessionOwnershipStore.setState({ owners: {} });
  });

  it("does not bind or kill a replacement session another leaf already owns", async () => {
    install([tab("tab-a", { sessionId: R }), tab("tab-b", {})]);
    createSession.mockResolvedValue(R);
    const d = deps("tab-b");
    await launchOrAttachTerminalSession(d as never);
    expect(d.bindSessionCallbacks).not.toHaveBeenCalled();
    expect(d.onSessionCreatedRef.current).not.toHaveBeenCalled();
    expect(d.killDuplicateSessionAfterCreate).not.toHaveBeenCalled();
    expect(d.killSessionOnUnmounted).not.toHaveBeenCalled();
    const state = usePanesStore.getState();
    const leafB = state.findTabAcrossLayouts("tab-b")!.tab.terminalRootPane as TerminalPaneLeaf;
    expect(leafB).toMatchObject({ sessionId: null, savedSessionId: R, restoring: true });
    expect(findSessionPointer(state, { tabId: "tab-b", leafId: "tab-b-leaf" }, leafB)?.tabId).toBe("tab-a");
  });

  it("does not attach to a live saved session another leaf owns", async () => {
    install([tab("tab-a", { sessionId: R }), tab("tab-b", {})]);
    const d = deps("tab-b");
    d.props = { ...d.props, sessionId: R } as typeof d.props;
    await launchOrAttachTerminalSession(d as never);
    expect(d.bindSessionCallbacks).not.toHaveBeenCalled();
    expect(createSession).not.toHaveBeenCalled();
  });

  it("binds and claims a freshly created session nobody else owns", async () => {
    install([tab("tab-b", {})]);
    createSession.mockResolvedValue("fresh");
    const d = deps("tab-b");
    await launchOrAttachTerminalSession(d as never);
    expect(d.onSessionCreatedRef.current).toHaveBeenCalledWith("fresh");
    expect(d.bindSessionCallbacks).toHaveBeenCalledWith("fresh");
    expect(useSessionOwnershipStore.getState().owners.fresh).toBe("tab-b::tab-b-leaf");
  });
});
