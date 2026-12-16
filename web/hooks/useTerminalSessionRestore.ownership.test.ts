// PR #290 评审 P1 回归：重启后两个格子都引用同一活会话 S，tab-1 有有效锚点。
// 旧行为：tab-1 attachSessionToAnchor 因 tab-2 也引用 S 被拒（attach-rejected），
// tab-2 被判 missing-provenance —— 两格都死，手动接管也失败。
// 新行为：锚点格子认领并挂接；另一个引用成为指针视图（不阻断）。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { reconcileTerminalSessions } from "./useTerminalSessionRestore";
import { usePanesStore } from "@/stores";
import { useSessionOwnershipStore } from "@/stores/useSessionOwnershipStore";
import { findSessionPointer, resolveSessionOwner } from "@/stores/panes/sessionReferences";
import { sessionRestoreService, terminalService } from "@/services";
import type { Panel, SavedSession, Tab, TerminalPaneLeaf } from "@/types";

vi.mock("@/services", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services")>()),
  terminalService: {
    getAdoptionSnapshot: vi.fn(),
    getDaemonClientInfo: vi.fn(async () => ({ mode: "daemon" })),
    adoptSession: vi.fn(async () => true),
    releaseSession: vi.fn(async () => {}),
    killSession: vi.fn(),
  },
  sessionRestoreService: { load: vi.fn(), prune: vi.fn(async () => {}) },
}));

const S = "session-1";

function leaf(id: string): TerminalPaneLeaf {
  return {
    type: "leaf", id, sessionId: null, restoring: true, savedSessionId: S,
    cliTool: "claude", resumeId: "resume-1",
  };
}

function tab(id: string, leafId: string): Tab {
  const l = leaf(leafId);
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/work/project",
    sessionId: null, cliTool: "claude", terminalRootPane: l, activeTerminalPaneId: l.id,
  };
}

function leafOf(tabId: string): TerminalPaneLeaf {
  return usePanesStore.getState().findTabAcrossLayouts(tabId)!.tab.terminalRootPane as TerminalPaneLeaf;
}

beforeEach(() => {
  useSessionOwnershipStore.setState({ owners: {} });
  const panel = (id: string, t: Tab): Panel => ({ type: "panel", id, tabs: [t], activeTabId: t.id });
  const first = panel("pane-1", tab("tab-1", "leaf-1"));
  usePanesStore.setState({
    rootPane: first, activePaneId: "pane-1", currentLayoutId: "layout-1", poppedOutTabs: new Set(), closedTabs: [],
    layouts: [
      { id: "layout-1", name: "One", kind: "normal", rootPane: first, activePaneId: "pane-1" },
      { id: "layout-2", name: "Two", kind: "normal", rootPane: panel("pane-2", tab("tab-2", "leaf-2")), activePaneId: "pane-2" },
    ],
  });
  vi.mocked(terminalService.getAdoptionSnapshot).mockResolvedValue({
    claimsSupported: true, daemonGeneration: 42, ownerInstanceId: "app-b", capturedAtMs: 1, complete: true,
    sessions: [{ sessionId: S, status: "idle", lastOutputAt: 1, updatedAt: 1 }],
    claims: {},
    provenance: {
      [S]: {
        sessionId: S, daemonGeneration: 42, birthNonce: "birth-1", originInstanceId: "app-a",
        originLayoutId: "layout-1", originTabId: "tab-1", originTerminalPaneId: "leaf-1",
        projectPath: "/work/project", runtimeKind: "local", cliTool: "claude", resumeId: "resume-1", createdAtMs: 1,
      },
    },
  } as never);
  vi.mocked(sessionRestoreService.load).mockResolvedValue([{
    sessionId: S, tabId: "tab-1", paneId: "pane-1", terminalPaneId: "leaf-1", layoutId: "layout-1",
    projectPath: "/work/project", cliTool: "claude", runtimeKind: "local", resumeId: "resume-1",
    daemonGeneration: 42, birthNonce: "birth-1", originLayoutId: "layout-1", originTabId: "tab-1",
    originTerminalPaneId: "leaf-1", createdAt: "", savedAt: "", hasOutput: false,
  } as SavedSession]);
});

describe("reconcileTerminalSessions with a duplicate saved reference", () => {
  it("attaches the anchored leaf and leaves the other as an unblocked pointer", async () => {
    const report = await reconcileTerminalSessions({ autoAdopt: true });
    expect(report.attached).toBe(1);
    expect(report.blocked).toBe(0);
    expect(leafOf("tab-1").restoreBlockedReason).toBeUndefined();
    expect(leafOf("tab-2").restoreBlockedReason).toBeUndefined();
    const state = usePanesStore.getState();
    expect(resolveSessionOwner(state, S)?.tabId).toBe("tab-1");
    expect(findSessionPointer(state, { tabId: "tab-2", leafId: "leaf-2" }, leafOf("tab-2"))?.tabId).toBe("tab-1");
  });
});
