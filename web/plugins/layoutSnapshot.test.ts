// host.layout 快照：窗格 → 位置 / 会话 / 状态 / 焦点，编排父子连线，管道事件解析到窗格。
import { describe, expect, it } from "vitest";
import type { PaneNode, TaskBinding, TerminalStatusInfo } from "@/types";
import type { PipeEvent } from "@/types/canvas";
import { buildLayoutSnapshot, emptyLayoutSnapshot, sameLayoutSnapshot, toPluginPipeEvent, type LayoutSnapshotInput } from "./layoutSnapshot";

function terminalTab(id: string, sessionId: string | null, extra: Record<string, unknown> = {}) {
  return {
    id,
    title: `T ${id}`,
    contentType: "terminal",
    projectPath: "/p",
    sessionId,
    terminalRootPane: { type: "leaf", id: `leaf-${id}`, sessionId },
    ...extra,
  };
}

const root = {
  type: "split",
  id: "root",
  direction: "horizontal",
  sizes: [50, 50],
  children: [
    { type: "panel", id: "p1", activeTabId: "t1", tabs: [terminalTab("t1", "s1")] },
    {
      type: "panel",
      id: "p2",
      activeTabId: "t2",
      tabs: [terminalTab("t2", "s2", { parentTabId: "t1" }), { id: "web", title: "Web", contentType: "browser", sessionId: null }],
    },
    { type: "panel", id: "p3", activeTabId: "web3", tabs: [{ id: "web3", title: "Docs", contentType: "browser", sessionId: null }] },
  ],
} as unknown as PaneNode;

const rects: Record<string, { x: number; y: number; width: number; height: number }> = {
  p1: { x: 0, y: 0, width: 400, height: 600 },
  p2: { x: 400, y: 0, width: 400, height: 600 },
};

function input(overrides: Partial<LayoutSnapshotInput> = {}): LayoutSnapshotInput {
  return {
    layoutId: "L1",
    rootPane: root,
    activePaneId: "p2",
    statuses: new Map([["s1", { sessionId: "s1", status: "thinking" } as unknown as TerminalStatusInfo]]),
    bindings: [],
    visible: true,
    container: { x: 44, y: 30, width: 800, height: 600 },
    measure: (paneId) => rects[paneId] ?? null,
    ...overrides,
  };
}

describe("buildLayoutSnapshot", () => {
  it("lists measured panes with their active tab, session, focus and raw status", () => {
    const snapshot = buildLayoutSnapshot(input());
    expect(snapshot.visible).toBe(true);
    expect(snapshot.container).toEqual({ x: 44, y: 30, width: 800, height: 600 });
    // p3 没量到（未渲染）→ 不进快照
    expect(snapshot.panes.map((pane) => pane.paneId)).toEqual(["p1", "p2"]);
    expect(snapshot.panes[0]).toEqual({
      paneId: "p1",
      tabId: "t1",
      sessionId: "s1",
      title: "T t1",
      parentTabId: null,
      rect: rects.p1,
      focused: false,
      status: "thinking",
    });
    expect(snapshot.panes[1]).toMatchObject({ paneId: "p2", sessionId: "s2", focused: true, status: "none", parentTabId: "t1" });
  });

  it("derives parent → child edges between panes like the canvas pipes", () => {
    expect(buildLayoutSnapshot(input()).edges).toEqual([{ fromPaneId: "p1", toPaneId: "p2" }]);
  });

  it("derives edges from orchestrator bindings too", () => {
    const plain = { ...root } as unknown as { children: Array<{ tabs: Array<Record<string, unknown>> }> };
    const noParent = JSON.parse(JSON.stringify(plain));
    delete noParent.children[1].tabs[0].parentTabId;
    const bindings = [
      { id: "b1", status: "running", title: "lead", sessionId: "s1", role: "leader" },
      { id: "b2", status: "running", title: "worker", sessionId: "s2", parentId: "b1", role: "worker" },
    ] as unknown as TaskBinding[];
    const snapshot = buildLayoutSnapshot(input({ rootPane: noParent as PaneNode, bindings }));
    expect(snapshot.edges).toEqual([{ fromPaneId: "p1", toPaneId: "p2" }]);
  });

  it("compares snapshots structurally", () => {
    const a = buildLayoutSnapshot(input());
    const b = buildLayoutSnapshot(input());
    expect(a).not.toBe(b);
    expect(sameLayoutSnapshot(a, b)).toBe(true);
    const moved = buildLayoutSnapshot(input({ measure: (id) => (id === "p1" ? { ...rects.p1, width: 401 } : rects[id] ?? null) }));
    expect(sameLayoutSnapshot(a, moved)).toBe(false);
    expect(sameLayoutSnapshot(a, buildLayoutSnapshot(input({ activePaneId: "p1" })))).toBe(false);
    expect(sameLayoutSnapshot(emptyLayoutSnapshot(), emptyLayoutSnapshot())).toBe(true);
  });
});

describe("toPluginPipeEvent", () => {
  const event = {
    schemaVersion: 1,
    eventId: "e1",
    correlationId: "c1",
    sequence: 3,
    workspaceId: "w",
    kind: "dispatch",
    phase: "flowing",
    fromSession: "s1",
    toBinding: "b2",
    summary: "go",
    createdAt: "now",
    sourceId: "binding:b1",
    targetId: "binding:b2",
  } as PipeEvent;

  it("keeps the wire payload and resolves both ends to panes", () => {
    const snapshot = buildLayoutSnapshot(input());
    const bindings = [{ id: "b2", sessionId: "s2" }] as unknown as TaskBinding[];
    const result = toPluginPipeEvent(event, snapshot, bindings);
    expect(result).toMatchObject({ eventId: "e1", kind: "dispatch", phase: "flowing", summary: "go", fromPaneId: "p1", toPaneId: "p2" });
    expect(result).not.toHaveProperty("sourceId");
    expect(toPluginPipeEvent({ ...event, fromSession: "gone", toBinding: undefined }, snapshot, []).fromPaneId).toBeNull();
  });
});
