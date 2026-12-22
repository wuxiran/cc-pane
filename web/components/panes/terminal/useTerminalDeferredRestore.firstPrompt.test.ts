import type { TerminalEngine } from "./engine/types";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { usePanesStore } from "@/stores";
import { createPanel, collectTerminalLeaves } from "@/lib/paneTree";
import { resetTestDataCounter } from "@/test/utils/testData";
import type { Panel } from "@/types";
import type { TerminalViewProps } from "./terminalViewTypes";

const createSession = vi.fn(async (_req: { initialPrompt?: string }) => "new-session");

vi.mock("@/services", () => ({
  terminalService: { createSession: (req: { initialPrompt?: string }) => createSession(req) },
  sessionRestoreService: { clearOutput: vi.fn(async () => undefined) },
  getRecoverySnapshot: vi.fn(async () => null),
}));
vi.mock("@/services/terminalService", () => ({ ensureListeners: vi.fn(async () => undefined) }));
vi.mock("@/services/terminalRestoreBarrier", () => ({
  waitForTerminalRestoreBarrierWithDeadline: vi.fn(async () => undefined),
}));
vi.mock("../terminalLaunchBackfill", () => ({ startLaunchBackfillIfNeeded: vi.fn() }));
vi.mock("../terminalSessionGeometry", () => ({ syncTerminalGeometry: vi.fn() }));
vi.mock("../terminalViewHelpers", () => ({ findLiveSavedSessionId: vi.fn(async () => undefined) }));

const { useTerminalDeferredRestore } = await import("./useTerminalDeferredRestore");

function openWithPrompt(prompt: string) {
  usePanesStore.getState().openProject({
    projectId: "proj-1",
    launchId: "launch-1",
    projectPath: "/tmp/proj1",
    cliTool: "claude",
    launchExtras: { initialPrompt: prompt },
  });
  const panel = usePanesStore.getState().rootPane as Panel;
  const tab = panel.tabs[panel.tabs.length - 1];
  const leaf = collectTerminalLeaves(tab.terminalRootPane)[0];
  return { tabId: tab.id, leaf };
}

function runActivation(props: TerminalViewProps) {
  const ref = <T,>(current: T) => ({ current });
  const term = { cols: 120, rows: 40, writeln: vi.fn() } as unknown as TerminalEngine;
  renderHook(() => useTerminalDeferredRestore({
    props,
    terminalReady: true,
    drivesBackendPty: true,
    terminalInstanceRef: ref<TerminalEngine | null>(term),
    fitAddonRef: ref(null),
    layoutSchedulerRef: ref(null),
    currentSessionIdRef: ref<string | null>(null),
    deferredRestoreRef: ref(true), // init 路径在隐藏布局里推迟过
    everHiddenRef: ref(true),
    restoreLaunchStartedRef: ref(false),
    isUnmountedRef: ref(false),
    geometryEpochRef: ref(0),
    trackedBufferTypeRef: ref<"unknown" | "normal" | "alternate">("unknown"),
    readOnlyRef: ref(false),
    resizeBackendPtyRef: ref(false),
    onSessionCreatedRef: ref(() => {}),
    onLaunchErrorRef: ref(undefined),
    isRenderVisible: () => true,
    isViewActive: () => true,
    renderTerminalData: (data) => data,
    renderCheckpointData: (data) => data,
    writeTerminalData: async () => {},
    syncTrackedBufferType: () => {},
    bindSessionCallbacks: async () => {},
    unbindSessionCallbacks: () => {},
    debugLog: () => {},
    logRestoreEvent: () => {},
    reportRestoreLaunchState: () => {},
    killDuplicateSessionAfterCreate: async () => {},
    killSessionOnUnmounted: () => {},
    ownershipViewRef: ref(null),
  }));
}

describe("deferred activation creation and the first prompt", () => {
  beforeEach(() => {
    resetTestDataCounter();
    createSession.mockClear();
    const panel = createPanel();
    usePanesStore.setState({
      rootPane: panel,
      activePaneId: panel.id,
      layouts: [{ id: "layout-1", name: "布局 1", rootPane: panel, activePaneId: panel.id }],
      currentLayoutId: "layout-1",
      closedTabs: [],
    });
  });

  it("a fresh tab first created on activation sends its first prompt, then clears it", async () => {
    const { tabId, leaf } = openWithPrompt("fix the login bug");
    runActivation({
      projectPath: "/tmp/proj1", tabId, paneId: leaf.id, layoutActive: true, cliTool: "claude",
      initialPrompt: "fix the login bug",
    } as TerminalViewProps);

    await waitFor(() => expect(createSession).toHaveBeenCalledTimes(1));
    expect(createSession.mock.calls[0][0].initialPrompt).toBe("fix the login bug");
    await waitFor(() => {
      const tab = usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab;
      expect(collectTerminalLeaves(tab?.terminalRootPane)[0].launchExtras?.initialPrompt).toBeUndefined();
    });
  });

  it("a real restore created on activation never replays the prompt", async () => {
    // 待重连的恢复标签（savedSessionId + restoring），props 上仍残留一句旧首句
    const tabId = usePanesStore.getState().adoptSession("old-session", {
      projectPath: "/tmp/proj1", cliTool: "claude",
    })!;
    const tab = usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab;
    const leaf = collectTerminalLeaves(tab?.terminalRootPane)[0];
    runActivation({
      projectPath: "/tmp/proj1", tabId, paneId: leaf.id, layoutActive: true, cliTool: "claude",
      restoring: true, savedSessionId: "old-session", initialPrompt: "stale prompt",
    } as TerminalViewProps);

    await waitFor(() => expect(createSession).toHaveBeenCalledTimes(1));
    expect(createSession.mock.calls[0][0].initialPrompt).toBeUndefined();
  });
});
