import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore } from "@/stores";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";
import { blockIfSessionMountedElsewhere } from "./duplicateSessionGuard";

const SID = "770cae85-504c-4065-af02-3ad91ec591de";

function tab(id: string, leaf: TerminalPaneLeaf): Tab {
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/ws/p",
    sessionId: leaf.sessionId ?? null, terminalRootPane: leaf, activeTerminalPaneId: leaf.id,
  };
}

function install(current: Tab[], other: Tab[]) {
  const panel = (id: string, tabs: Tab[]): Panel => ({ type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" });
  const first = panel("p1", current);
  usePanesStore.setState({
    rootPane: first, activePaneId: "p1", currentLayoutId: "l1", poppedOutTabs: new Set(), closedTabs: [],
    layouts: [
      { id: "l1", name: "One", kind: "normal", rootPane: first, activePaneId: "p1" },
      { id: "l2", name: "Two", kind: "normal", rootPane: panel("p2", other), activePaneId: "p2" },
    ],
  });
}

function leafOf(tabId: string): TerminalPaneLeaf {
  return usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab.terminalRootPane as TerminalPaneLeaf;
}

describe("blockIfSessionMountedElsewhere", () => {
  const log = vi.fn();
  beforeEach(() => log.mockClear());

  it("blocks a restoring leaf whose live saved session is already bound in another tab", () => {
    install(
      [tab("tab-99e38cb5", { type: "leaf", id: "pane-4a6e", sessionId: null, savedSessionId: SID, restoring: true })],
      [tab("tab-c386f262", { type: "leaf", id: "pane-b8ba", sessionId: SID })],
    );
    const owner = blockIfSessionMountedElsewhere(SID, "tab-99e38cb5", "pane-4a6e", log);
    expect(owner).toEqual({ tabId: "tab-c386f262", leafId: "pane-b8ba" });
    const blocked = leafOf("tab-99e38cb5");
    expect(blocked.restoreBlockedReason).toBe("attach-rejected");
    // 不给「接管」按钮：会话已在别处正常显示，接管只会失败。
    expect(blocked.restoreBlockedSessionId).toBeUndefined();
    expect(blocked.sessionId).toBeNull();
    expect(log).toHaveBeenCalledWith("init.attach.duplicate-blocked", expect.objectContaining({ sessionId: SID }));
  });

  it("lets the leaf attach when nobody else holds the session", () => {
    install(
      [tab("tab-99e38cb5", { type: "leaf", id: "pane-4a6e", sessionId: null, savedSessionId: SID, restoring: true })],
      [tab("tab-c386f262", { type: "leaf", id: "pane-b8ba", sessionId: null, savedSessionId: SID, restoring: true })],
    );
    expect(blockIfSessionMountedElsewhere(SID, "tab-99e38cb5", "pane-4a6e", log)).toBeNull();
    expect(leafOf("tab-99e38cb5").restoreBlockedReason).toBeUndefined();
  });

  it("treats a starred mirror of the same tab + leaf as the same view", () => {
    const mirrored = tab("tab-x", { type: "leaf", id: "pane-x", sessionId: SID });
    install([mirrored], []);
    usePanesStore.setState((state) => ({
      layouts: [
        ...state.layouts,
        { id: "star", name: "Star", kind: "starred", rootPane: { type: "panel", id: "ps", tabs: [mirrored], activeTabId: "tab-x" }, activePaneId: "ps" },
      ],
    }));
    expect(blockIfSessionMountedElsewhere(SID, "tab-x", "pane-x", log)).toBeNull();
  });
});
