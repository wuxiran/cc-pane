// 事故 770cae85 回归：一个 PTY 被两个 tab 同挂。
// - 接管（adoptSession）必须认出未激活布局里只带 savedSessionId 的待恢复格子；
// - restoreLiveDaemonSessions 同一会话只认领给一个格子；
// - 关闭其中一个 tab / 一格时不得 kill、不得 detach 仍被别处引用的会话。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore } from "../usePanesStore";
import { useTerminalStatusStore } from "../useTerminalStatusStore";
import { terminalService } from "@/services/terminalService";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";
import {
  collectSessionsReferencedElsewhere,
  findOtherLeafBoundToSession,
  findTabReferencingSessionAcrossLayouts,
} from "./sessionReferences";

vi.mock("@/services/terminalService", () => ({
  killedSessions: new Set<string>(),
  ensureListeners: vi.fn(async () => {}),
  terminalService: {
    detachOutput: vi.fn(), detachExit: vi.fn(), killSession: vi.fn(async () => {}),
    getAllStatus: vi.fn(async () => []),
  },
}));

const SID = "770cae85-504c-4065-af02-3ad91ec591de";

function leaf(id: string, fields: Partial<TerminalPaneLeaf>): TerminalPaneLeaf {
  return { type: "leaf", id, sessionId: null, ...fields };
}

function terminalTab(id: string, leaves: TerminalPaneLeaf[]): Tab {
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/ws/sub2api-product",
    sessionId: null,
    terminalRootPane: leaves.length === 1 ? leaves[0] : {
      type: "split", id: `${id}-split`, direction: "horizontal", children: leaves, sizes: [50, 50],
    },
    activeTerminalPaneId: leaves[0].id,
  };
}

function install(current: Tab[], other: Tab[]) {
  const panel = (id: string, tabs: Tab[]): Panel => ({
    type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "",
  });
  const first = panel("p1", current);
  usePanesStore.setState({
    rootPane: first, activePaneId: "p1", currentLayoutId: "l1", poppedOutTabs: new Set(), closedTabs: [],
    layouts: [
      { id: "l1", name: "One", kind: "normal", rootPane: first, activePaneId: "p1" },
      { id: "l2", name: "Two", kind: "normal", rootPane: panel("p2", other), activePaneId: "p2" },
    ],
  });
}

function allTabIds(): string[] {
  const state = usePanesStore.getState();
  return state.layouts.flatMap((layout) => {
    const tree = (layout.id === state.currentLayoutId ? state.rootPane : layout.rootPane) as Panel;
    return tree.tabs.map((tab) => tab.id);
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  useTerminalStatusStore.setState({ statusMap: new Map() });
});

describe("findTabReferencingSessionAcrossLayouts", () => {
  it("finds a pending (savedSessionId-only) leaf in an inactive layout", () => {
    install(
      [terminalTab("tab-other", [leaf("lo", { sessionId: "unrelated" })])],
      [terminalTab("tab-99e38cb5", [leaf("terminal-pane-4a6eeece", { savedSessionId: SID, restoring: true })])],
    );
    const state = usePanesStore.getState();
    // 旧查询只认 leaf.sessionId —— 正是它让接管又建了第二个 tab。
    expect(state.findTabBySessionAcrossLayouts(SID)).toBeNull();
    expect(findTabReferencingSessionAcrossLayouts(state, SID)?.tab.id).toBe("tab-99e38cb5");
    expect(state.findTabReferencingSessionAcrossLayouts(SID)?.layoutId).toBe("l2");
  });

  it("prefers the bound leaf over a pending reference", () => {
    install(
      [terminalTab("tab-live", [leaf("a", { sessionId: SID })])],
      [terminalTab("tab-pending", [leaf("b", { savedSessionId: SID, restoring: true })])],
    );
    expect(findTabReferencingSessionAcrossLayouts(usePanesStore.getState(), SID)?.tab.id).toBe("tab-live");
  });
});

describe("adoptSession", () => {
  it("returns the pending tab instead of creating a duplicate tab for the same PTY", () => {
    install(
      [terminalTab("tab-other", [leaf("lo", { sessionId: "unrelated" })])],
      [terminalTab("tab-99e38cb5", [leaf("terminal-pane-4a6eeece", { savedSessionId: SID, restoring: true })])],
    );
    const before = allTabIds();
    const tabId = usePanesStore.getState().adoptSession(SID, { projectPath: "/ws/sub2api-product" });
    expect(tabId).toBe("tab-99e38cb5");
    expect(allTabIds()).toEqual(before);
  });
});

describe("restoreLiveDaemonSessions", () => {
  it("adopts a live saved session into only one leaf", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: SID, restoring: true })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: SID, restoring: true })])],
    );
    const restored = usePanesStore.getState().restoreLiveDaemonSessions([
      { sessionId: SID, status: "idle", lastOutputAt: 0, updatedAt: 0 },
    ]);
    expect(restored).toBe(1);
    const state = usePanesStore.getState();
    expect(findOtherLeafBoundToSession(state, SID, { tabId: "none", leafId: "none" })).not.toBeNull();
    const bound = ["tab-a", "tab-b"].filter((id) => {
      const found = state.findTabAcrossLayouts(id)?.tab.terminalRootPane as TerminalPaneLeaf;
      return found.sessionId === SID;
    });
    expect(bound).toHaveLength(1);
  });

  it("does not adopt a saved session that is already bound elsewhere", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { sessionId: SID })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: SID, restoring: true })])],
    );
    const restored = usePanesStore.getState().restoreLiveDaemonSessions([
      { sessionId: SID, status: "idle", lastOutputAt: 0, updatedAt: 0 },
    ]);
    expect(restored).toBe(0);
  });
});

describe("closing one of two tabs that share a PTY", () => {
  it("does not kill or detach the session the other tab still shows", async () => {
    install(
      [terminalTab("tab-c386f262", [leaf("b8baf43c", { sessionId: SID })])],
      [terminalTab("tab-99e38cb5", [leaf("4a6eeece", { sessionId: SID })])],
    );
    usePanesStore.getState().removeTabsInternal(["tab-c386f262"], "user-close");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(terminalService.killSession).not.toHaveBeenCalled();
    expect(terminalService.detachOutput).not.toHaveBeenCalled();
    expect(allTabIds()).not.toContain("tab-c386f262");
    expect(allTabIds()).toContain("tab-99e38cb5");
  });

  it("still kills the session when the closed tab is its only owner", async () => {
    install(
      [terminalTab("tab-c386f262", [leaf("b8baf43c", { sessionId: SID })])],
      [terminalTab("tab-99e38cb5", [leaf("4a6eeece", { sessionId: "other" })])],
    );
    usePanesStore.getState().removeTabsInternal(["tab-c386f262"], "user-close");
    await vi.waitFor(() => expect(terminalService.killSession).toHaveBeenCalledWith(SID, "user-close"));
    expect(terminalService.killSession).not.toHaveBeenCalledWith("other", expect.anything());
  });

  it("closing one split leaf keeps a PTY another tab still references", () => {
    install(
      [terminalTab("tab-split", [leaf("x", { sessionId: SID }), leaf("y", { sessionId: "solo" })])],
      [terminalTab("tab-99e38cb5", [leaf("4a6eeece", { savedSessionId: SID, restoring: true })])],
    );
    usePanesStore.getState().removeTerminalLeafInternal("tab-split", "x", "user-close");
    expect(terminalService.killSession).not.toHaveBeenCalled();
    expect(terminalService.detachOutput).not.toHaveBeenCalled();
  });

  it("collectSessionsReferencedElsewhere ignores the excluded tab and leaf", () => {
    install(
      [terminalTab("tab-split", [leaf("x", { sessionId: SID }), leaf("y", { sessionId: "solo" })])],
      [],
    );
    const state = usePanesStore.getState();
    expect([...collectSessionsReferencedElsewhere(state, new Set(["tab-split"]))]).toEqual([]);
    expect([...collectSessionsReferencedElsewhere(state, new Set(), { tabId: "tab-split", leafId: "x" })])
      .toEqual(["solo"]);
  });
});
