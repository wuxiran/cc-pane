// 归属规则回归（事故 770cae85 + PR #290 评审的各条复现）：
// 任一会话只有一个格子拥有并挂接；其他引用它的格子是指针视图；拥有者关闭后转移；
// 只有没有任何引用时才允许 kill。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore } from "../usePanesStore";
import { useTerminalStatusStore } from "../useTerminalStatusStore";
import { useSessionOwnershipStore } from "../useSessionOwnershipStore";
import { terminalService } from "@/services/terminalService";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";
import { collectTerminalLeaves } from "@/lib/paneSessions";
import {
  claimSessionOwnership,
  collectSessionsReferencedElsewhere,
  collectSessionsReferencedOutsideLayout,
  findSessionPointer,
  findTabReferencingSessionAcrossLayouts,
  isSessionHeldElsewhere,
  mayRollbackKillSession,
  resolveSessionOwner,
} from "./sessionReferences";
import { markMountDead, markMountLive } from "../useSessionOwnershipStore";

vi.mock("@/services/terminalService", () => ({
  killedSessions: new Set<string>(),
  ensureListeners: vi.fn(async () => {}),
  terminalService: {
    detachOutput: vi.fn(), detachExit: vi.fn(), killSession: vi.fn(async () => {}),
    getAllStatus: vi.fn(async () => []),
  },
}));

const S = "770cae85-504c-4065-af02-3ad91ec591de";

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

function leafOf(tabId: string, leafId?: string): TerminalPaneLeaf {
  const root = usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab.terminalRootPane;
  if (!root) throw new Error(`missing ${tabId}`);
  if (root.type === "leaf") return root;
  return root.children.find((child) => child.id === leafId) as TerminalPaneLeaf;
}

function pointerOf(tabId: string, leafId: string) {
  return findSessionPointer(usePanesStore.getState(), { tabId, leafId }, leafOf(tabId, leafId));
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
  useSessionOwnershipStore.setState({ owners: {} });
});

describe("ownership resolution", () => {
  it("first claim wins; the other reference becomes a pointer to the owner", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    expect(pointerOf("tab-a", "a")).toBeNull();
    expect(pointerOf("tab-b", "b")).toBeNull();
    expect(claimSessionOwnership(usePanesStore.getState(), S, { tabId: "tab-a", leafId: "a" })).toBe(true);
    expect(claimSessionOwnership(usePanesStore.getState(), S, { tabId: "tab-b", leafId: "b" })).toBe(false);
    expect(pointerOf("tab-b", "b")).toMatchObject({ tabId: "tab-a", leafId: "a", layoutName: "One" });
    expect(pointerOf("tab-a", "a")).toBeNull();
  });

  it("a bound leaf owns the session even without a registry entry", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { sessionId: S })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    expect(resolveSessionOwner(usePanesStore.getState(), S)?.tabId).toBe("tab-a");
    expect(pointerOf("tab-b", "b")?.tabId).toBe("tab-a");
  });

  it("a blocked leaf cannot own; its stale registry entry no longer counts", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true, restoreBlockedReason: "attach-rejected" })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    useSessionOwnershipStore.getState().setOwner(S, "l1::tab-a::a");
    expect(resolveSessionOwner(usePanesStore.getState(), S)).toBeNull();
    expect(claimSessionOwnership(usePanesStore.getState(), S, { tabId: "tab-b", leafId: "b" })).toBe(true);
  });

  it("a starred mirror (same tab + leaf) is the same view, not a pointer", () => {
    const mirrored = terminalTab("tab-x", [leaf("x", { sessionId: S })]);
    install([mirrored], []);
    usePanesStore.setState((state) => ({
      layouts: [...state.layouts, {
        id: "star", name: "Star", kind: "starred",
        rootPane: { type: "panel", id: "ps", tabs: [mirrored], activeTabId: "tab-x" }, activePaneId: "ps",
      }],
    }));
    expect(pointerOf("tab-x", "x")).toBeNull();
    expect(claimSessionOwnership(usePanesStore.getState(), S, { tabId: "tab-x", leafId: "x" })).toBe(true);
  });
});

describe("P2: ownership transfers when the owner closes (no stranded PTY)", () => {
  it("closing the owning tab keeps the PTY and lets the pointer leaf claim and attach", async () => {
    install(
      [terminalTab("tab-a", [leaf("a", { sessionId: S })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    expect(pointerOf("tab-b", "b")?.tabId).toBe("tab-a");
    usePanesStore.getState().removeTabsInternal(["tab-a"], "user-close");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(terminalService.killSession).not.toHaveBeenCalled();
    expect(terminalService.detachOutput).not.toHaveBeenCalled();
    // 不再是指针：TerminalView 挂载 → 认领成功 → reattach（restoring + savedSessionId 保留）。
    expect(pointerOf("tab-b", "b")).toBeNull();
    expect(leafOf("tab-b")).toMatchObject({ savedSessionId: S, restoring: true });
    expect(claimSessionOwnership(usePanesStore.getState(), S, { tabId: "tab-b", leafId: "b" })).toBe(true);
    // 最后一个引用关掉才杀。
    usePanesStore.getState().removeTabsInternal(["tab-b"], "user-close");
    await vi.waitFor(() => expect(terminalService.killSession).toHaveBeenCalledWith(S, "user-close"));
  });

  it("closing one split leaf keeps a PTY another tab still references", () => {
    install(
      [terminalTab("tab-split", [leaf("x", { sessionId: S }), leaf("y", { sessionId: "solo" })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    usePanesStore.getState().removeTerminalLeafInternal("tab-split", "x", "user-close");
    expect(terminalService.killSession).not.toHaveBeenCalled();
    expect(terminalService.detachOutput).not.toHaveBeenCalled();
    expect(pointerOf("tab-b", "b")).toBeNull();
  });

  it("still kills when the closed tab is the session's only reference", async () => {
    install(
      [terminalTab("tab-a", [leaf("a", { sessionId: S })])],
      [terminalTab("tab-b", [leaf("b", { sessionId: "other" })])],
    );
    usePanesStore.getState().removeTabsInternal(["tab-a"], "user-close");
    await vi.waitFor(() => expect(terminalService.killSession).toHaveBeenCalledWith(S, "user-close"));
    expect(terminalService.killSession).not.toHaveBeenCalledWith("other", expect.anything());
  });
});

describe("P1: rollback never kills a session another leaf owns", () => {
  it("isSessionHeldElsewhere is true for an S→R replacement already owned by another leaf", () => {
    const R = "replacement-r";
    install(
      [terminalTab("tab-a", [leaf("a", { sessionId: R })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    expect(isSessionHeldElsewhere(usePanesStore.getState(), R, { tabId: "tab-b", leafId: "b" })).toBe(true);
    expect(isSessionHeldElsewhere(usePanesStore.getState(), "fresh", { tabId: "tab-b", leafId: "b" })).toBe(false);
  });

  it("an in-flight claim (owner leaf not bound yet) also protects the session", () => {
    const R = "replacement-r";
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    expect(claimSessionOwnership(usePanesStore.getState(), R, { tabId: "tab-a", leafId: "a" })).toBe(true);
    expect(isSessionHeldElsewhere(usePanesStore.getState(), R, { tabId: "tab-b", leafId: "b" })).toBe(true);
  });
});

describe("P1: reconciliation anchor attach with a competing saved reference", () => {
  it("attaches the anchored leaf and turns the other reference into a pointer", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    const attached = usePanesStore.getState().attachSessionToAnchor({
      sessionId: S, layoutId: "l1", tabId: "tab-a", terminalPaneId: "a",
      expectedProjectPath: "/ws/sub2api-product",
    });
    expect(attached).toBe(true);
    expect(resolveSessionOwner(usePanesStore.getState(), S)?.tabId).toBe("tab-a");
    expect(pointerOf("tab-b", "b")?.tabId).toBe("tab-a");
  });

  it("rejects the anchor when another leaf already owns the session", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true })])],
      [terminalTab("tab-b", [leaf("b", { sessionId: S })])],
    );
    expect(usePanesStore.getState().attachSessionToAnchor({
      sessionId: S, layoutId: "l1", tabId: "tab-a", terminalPaneId: "a",
      expectedProjectPath: "/ws/sub2api-product",
    })).toBe(false);
  });
});

describe("adoptSession / lookups", () => {
  it("finds a pending (savedSessionId-only) leaf in an inactive layout", () => {
    install(
      [terminalTab("tab-other", [leaf("lo", { sessionId: "unrelated" })])],
      [terminalTab("tab-99e38cb5", [leaf("terminal-pane-4a6eeece", { savedSessionId: S, restoring: true })])],
    );
    const state = usePanesStore.getState();
    expect(state.findTabBySessionAcrossLayouts(S)).toBeNull();
    expect(findTabReferencingSessionAcrossLayouts(state, S)?.tab.id).toBe("tab-99e38cb5");
  });

  it("returns the existing pending tab instead of creating a second tab for the same PTY", () => {
    install(
      [terminalTab("tab-other", [leaf("lo", { sessionId: "unrelated" })])],
      [terminalTab("tab-99e38cb5", [leaf("terminal-pane-4a6eeece", { savedSessionId: S, restoring: true })])],
    );
    const before = allTabIds();
    expect(usePanesStore.getState().adoptSession(S, { projectPath: "/ws/sub2api-product" })).toBe("tab-99e38cb5");
    expect(allTabIds()).toEqual(before);
  });

  it("revives a blocked-only reference instead of focusing a dead panel or duplicating", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true, restoreBlockedReason: "missing-provenance" })])],
      [],
    );
    // 只剩被阻断的引用：查找返回 null，调用方走接管。
    expect(findTabReferencingSessionAcrossLayouts(usePanesStore.getState(), S)).toBeNull();
    const before = allTabIds();
    expect(usePanesStore.getState().adoptSession(S, { projectPath: "/ws/sub2api-product" })).toBe("tab-a");
    expect(allTabIds()).toEqual(before);
    expect(leafOf("tab-a").restoreBlockedReason).toBeUndefined();
    expect(resolveSessionOwner(usePanesStore.getState(), S)?.tabId).toBe("tab-a");
  });

  it("restoreLiveDaemonSessions binds a live saved session to one leaf; the other is a pointer", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { savedSessionId: S, restoring: true })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])],
    );
    expect(usePanesStore.getState().restoreLiveDaemonSessions([
      { sessionId: S, status: "idle", lastOutputAt: 0, updatedAt: 0 },
    ])).toBe(1);
    expect(leafOf("tab-a").sessionId).toBe(S);
    expect(leafOf("tab-b").sessionId).toBeNull();
    expect(pointerOf("tab-b", "b")?.tabId).toBe("tab-a");
  });
});

describe("reference collectors", () => {
  it("collectSessionsReferencedElsewhere ignores the excluded tab and leaf", () => {
    install([terminalTab("tab-split", [leaf("x", { sessionId: S }), leaf("y", { sessionId: "solo" })])], []);
    const state = usePanesStore.getState();
    expect([...collectSessionsReferencedElsewhere(state, new Set(["tab-split"]))]).toEqual([]);
    expect([...collectSessionsReferencedElsewhere(state, new Set(), { tabId: "tab-split", leafId: "x" })])
      .toEqual(["solo"]);
  });

  it("collectSessionsReferencedOutsideLayout keeps sessions other layouts still use", () => {
    install(
      [terminalTab("tab-a", [leaf("a", { sessionId: S })])],
      [terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })]), terminalTab("tab-c", [leaf("c", { sessionId: "only-b" })])],
    );
    const keep = collectSessionsReferencedOutsideLayout(usePanesStore.getState(), "l2");
    expect(keep.has(S)).toBe(true);
    expect(keep.has("only-b")).toBe(false);
  });
});

describe("re-review P1-2: layoutId is part of the leaf identity", () => {
  // 历史快照互覆盖：两个普通布局里有同 tabId + leafId 的副本，都引用 S。
  function installDuplicates(otherLeaf: Partial<TerminalPaneLeaf> = { savedSessionId: S, restoring: true }) {
    install(
      [terminalTab("tab-dup", [leaf("x", { savedSessionId: S, restoring: true }), leaf("y", { sessionId: "solo" })])],
      [terminalTab("tab-dup", [leaf("x", otherLeaf), leaf("y2", { sessionId: "solo2" })])],
    );
  }

  it("the copy in the other layout cannot claim and becomes a pointer", () => {
    installDuplicates();
    const state = usePanesStore.getState();
    expect(claimSessionOwnership(state, S, { layoutId: "l1", tabId: "tab-dup", leafId: "x" })).toBe(true);
    expect(claimSessionOwnership(state, S, { layoutId: "l2", tabId: "tab-dup", leafId: "x" })).toBe(false);
    const other = findSessionPointer(state, { layoutId: "l2", tabId: "tab-dup", leafId: "x" }, { savedSessionId: S, sessionId: null });
    expect(other).toMatchObject({ layoutId: "l1", tabId: "tab-dup", leafId: "x" });
    expect(findSessionPointer(state, { layoutId: "l1", tabId: "tab-dup", leafId: "x" }, { savedSessionId: S, sessionId: null })).toBeNull();
  });

  it("closing the split in one layout protects the same-id copy in the other", () => {
    installDuplicates();
    const state = usePanesStore.getState();
    expect(collectSessionsReferencedElsewhere(state, new Set(), { layoutId: "l1", tabId: "tab-dup", leafId: "x" }).has(S)).toBe(true);
    usePanesStore.getState().removeTerminalLeafInternal("tab-dup", "x", "user-close");
    expect(terminalService.killSession).not.toHaveBeenCalled();
    expect(terminalService.detachOutput).not.toHaveBeenCalled();
    // 摘掉的正是被排除的那一份（当前布局 l1），l2 的副本仍在树上引用 S。
    const after = usePanesStore.getState();
    const ids = (panel: Panel) => collectTerminalLeaves(panel.tabs[0].terminalRootPane).map((l) => l.id);
    expect(ids(after.rootPane as Panel)).toEqual(["y"]);
    expect(ids(after.layouts.find((layout) => layout.id === "l2")!.rootPane as Panel)).toEqual(["x", "y2"]);
  });

  it("a bound copy in another layout is a different leaf: rollback for the l1 copy may not kill it", () => {
    installDuplicates({ sessionId: S });
    const state = usePanesStore.getState();
    expect(isSessionHeldElsewhere(state, S, { layoutId: "l1", tabId: "tab-dup", leafId: "x" })).toBe(true);
  });
});

describe("re-review P1-1: rollback identity is the mount instance", () => {
  const R = "replacement-r";
  const key = "l1::tab-b::b";

  it("never kills R bound to the same leaf by a newer mount", () => {
    install([terminalTab("tab-b", [leaf("b", { sessionId: R })])], []);
    expect(mayRollbackKillSession(usePanesStore.getState(), R, { layoutId: "l1", tabId: "tab-b", leafId: "b" }, "old", false)).toBe(false);
  });

  it("never kills R claimed by another instance of the same leaf", () => {
    install([terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])], []);
    markMountLive("new", key);
    useSessionOwnershipStore.getState().setOwner(R, key, "new");
    expect(mayRollbackKillSession(usePanesStore.getState(), R, { layoutId: "l1", tabId: "tab-b", leafId: "b" }, "old", true)).toBe(false);
    markMountDead("new");
  });

  it("a stale shared-restore create is kept while a newer live mount of the leaf may still receive it", () => {
    install([terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])], []);
    markMountLive("new", key);
    const ref = { layoutId: "l1", tabId: "tab-b", leafId: "b" };
    expect(mayRollbackKillSession(usePanesStore.getState(), R, ref, "old", true)).toBe(false);
    // 非恢复创建（不会被 daemon 去重共享）照常回滚。
    expect(mayRollbackKillSession(usePanesStore.getState(), "fresh", ref, "old", false)).toBe(true);
    markMountDead("new");
    expect(mayRollbackKillSession(usePanesStore.getState(), R, ref, "old", true)).toBe(true);
  });

  it("an unmounted instance cannot claim, and cannot release a newer instance's claim", () => {
    install([terminalTab("tab-b", [leaf("b", { savedSessionId: S, restoring: true })])], []);
    markMountLive("new", key);
    const state = usePanesStore.getState();
    const ref = { layoutId: "l1", tabId: "tab-b", leafId: "b" };
    expect(claimSessionOwnership(state, R, ref, "new")).toBe(true);
    expect(claimSessionOwnership(state, R, ref, "old")).toBe(false);
    useSessionOwnershipStore.getState().clearOwner(R, key, "old");
    expect(useSessionOwnershipStore.getState().owners[R]).toEqual({ leafKey: key, instance: "new" });
    markMountDead("new");
  });
});

describe("re-review P2-5: protect set has the destroy collector's semantics", () => {
  it("a stale tab-level savedSessionId on a tab with a leaf tree protects nothing", () => {
    const stale = terminalTab("tab-b", [leaf("b", { sessionId: "Z" })]);
    stale.savedSessionId = "R";
    install([terminalTab("tab-a", [leaf("a", { sessionId: "R" })])], [stale]);
    const state = usePanesStore.getState();
    const keep = collectSessionsReferencedOutsideLayout(state, "l1");
    expect(keep.has("R")).toBe(false);
    expect(keep.has("Z")).toBe(true);
    expect(collectSessionsReferencedElsewhere(state, new Set(["tab-a"])).has("R")).toBe(false);
  });

  it("legacy tabs without a leaf tree still count their tab-level ids", () => {
    const legacy: Tab = {
      id: "tab-legacy", title: "legacy", contentType: "terminal", projectId: "p", projectPath: "/ws/p",
      sessionId: null, savedSessionId: "R",
    };
    install([terminalTab("tab-a", [leaf("a", { sessionId: "R" })])], [legacy]);
    expect(collectSessionsReferencedOutsideLayout(usePanesStore.getState(), "l1").has("R")).toBe(true);
  });
});
