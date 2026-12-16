// PR #290 评审 P1 回归：daemon 的 S→R 冷恢复去重把别的格子已拥有的 R 还给第二个格子。
// 旧行为：第二个格子照样绑 R（同挂两格），回滚时 R !== S 还会把 R 杀掉。
// 新行为：认领失败 → 不绑、不杀，本格改为引用 R 的指针视图。
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Terminal } from "@xterm/xterm";
import { usePanesStore } from "@/stores";
import { markMountDead, markMountLive, useSessionOwnershipStore } from "@/stores/useSessionOwnershipStore";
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

function deps(tabId: string, instance = `inst-${tabId}`) {
  const ref = <T,>(current: T) => ({ current });
  markMountLive(instance, `l1::${tabId}::${tabId}-leaf`);
  return {
    ownershipViewRef: ref({ layoutId: "l1", tabId, leafId: `${tabId}-leaf`, instance }),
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
    expect(useSessionOwnershipStore.getState().owners.fresh).toEqual({ leafKey: "l1::tab-b::tab-b-leaf", instance: "inst-tab-b" });
  });

  // P1-1（re-review）：同一格子 remount。旧实例的冷恢复请求晚到，daemon 去重返回的 R
  // 已被新实例绑定——旧实例不认领、不改树，回滚也绝不能杀 R。
  it("stale mount never kills R that the same leaf's new mount already bound", async () => {
    install([tab("tab-b", {})]);
    const old = deps("tab-b", "inst-old");
    let mounted = true;
    old.isMounted = () => mounted;
    createSession.mockImplementation(async () => {
      // remount：旧实例卸载，新实例认领并绑定 R（同 tabId + leafId）
      mounted = false;
      markMountDead("inst-old");
      markMountLive("inst-new", "l1::tab-b::tab-b-leaf");
      useSessionOwnershipStore.getState().setOwner(R, "l1::tab-b::tab-b-leaf", "inst-new");
      usePanesStore.getState().updateTabSession("p1", "tab-b", R, "tab-b-leaf");
      return R;
    });
    await launchOrAttachTerminalSession(old as never);
    expect(old.killSessionOnUnmounted).not.toHaveBeenCalled();
    expect(old.killDuplicateSessionAfterCreate).not.toHaveBeenCalled();
    expect(old.bindSessionCallbacks).not.toHaveBeenCalled();
    const leaf = usePanesStore.getState().findTabAcrossLayouts("tab-b")!.tab.terminalRootPane as TerminalPaneLeaf;
    expect(leaf.sessionId).toBe(R);
    expect(useSessionOwnershipStore.getState().owners[R]).toEqual({ leafKey: "l1::tab-b::tab-b-leaf", instance: "inst-new" });
  });

  it("stale mount never kills R the new mount has claimed but not yet bound", async () => {
    install([tab("tab-b", {})]);
    const old = deps("tab-b", "inst-old");
    let mounted = true;
    old.isMounted = () => mounted;
    createSession.mockImplementation(async () => {
      mounted = false;
      markMountDead("inst-old");
      markMountLive("inst-new", "l1::tab-b::tab-b-leaf");
      useSessionOwnershipStore.getState().setOwner(R, "l1::tab-b::tab-b-leaf", "inst-new");
      return R;
    });
    await launchOrAttachTerminalSession(old as never);
    expect(old.killSessionOnUnmounted).not.toHaveBeenCalled();
  });

  it("a genuinely orphaned create from an unmounted view is still rolled back", async () => {
    install([tab("tab-b", {})]);
    const old = deps("tab-b", "inst-old");
    let mounted = true;
    old.isMounted = () => mounted;
    createSession.mockImplementation(async () => {
      mounted = false;
      markMountDead("inst-old");
      return "orphan";
    });
    await launchOrAttachTerminalSession(old as never);
    expect(old.killSessionOnUnmounted).toHaveBeenCalledWith("orphan");
    expect(useSessionOwnershipStore.getState().owners.orphan).toBeUndefined();
  });
});
