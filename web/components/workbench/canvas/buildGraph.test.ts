import { describe, expect, it, vi } from "vitest";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { buildGraph, WORKER_PREFIX, ZONE_PREFIX } from "./buildGraph";
import { LINK_EDGE_PREFIX, linkEdgeData } from "./linkEdges";

const base = {
  selected: new Set<string>(),
  far: false,
  now: 0,
  matches: null,
  flashing: new Set<string>(),
  followsLabel: "接续",
  onMarkDone: vi.fn(),
};

describe("buildGraph · worker 小条", () => {
  it("带上会话 id 和 worker 自己的最后一次输入；进程已退出的不画", () => {
    const thread = makeThread({
      id: "t",
      sessions: [
        makeSession({ sessionId: "live", role: "worker", lastPrompt: "  实现登录页  ", status: "thinking" }),
        makeSession({ sessionId: "dead", role: "worker", alive: false }),
      ],
    });
    const graph = buildGraph([thread], { ...base, positions: { t: { x: 0, y: 0 } } });
    const workers = graph.nodes.filter((node) => node.type === "worker");
    expect(workers.map((node) => node.id)).toEqual([`${WORKER_PREFIX}t:live`]);
    expect(workers[0].data).toMatchObject({ sessionId: "live", label: "实现登录页", status: "thinking", cli: "claude" });
    expect(graph.edges.some((edge) => edge.id.includes("dead"))).toBe(false);
  });

  it("已完成的任务下面不挂 worker", () => {
    const thread = makeThread({ id: "t", state: "done", sessions: [makeSession({ role: "worker" })] });
    const graph = buildGraph([thread], { ...base, positions: { t: { x: 0, y: 0 } } });
    expect(graph.nodes.some((node) => node.type === "worker")).toBe(false);
  });
});

describe("buildGraph", () => {
  const parent = makeThread({ id: "p", relations: { children: ["c"] } });
  const child = makeThread({ id: "c", relations: { parent: "p" }, sessions: [makeSession({ sessionId: "w1", role: "worker" })] });
  const next = makeThread({ id: "n", relations: { follows: "p" }, project: { workspace: "ws-b" } });
  const positions = { p: { x: 0, y: 0 }, c: { x: 0, y: 200 }, n: { x: 600, y: 0 } };

  it("每个工作空间一个区域框，卡片、worker 小条都在", () => {
    const graph = buildGraph([parent, child, next], { ...base, positions });
    const ids = graph.nodes.map((node) => node.id);
    expect(ids).toEqual(expect.arrayContaining([`${ZONE_PREFIX}ws:ws-a`, `${ZONE_PREFIX}ws:ws-b`, "p", "c", "n", `${WORKER_PREFIX}c:w1`]));
    expect(graph.zoneMembers.get("ws:ws-a")).toEqual(["p", "c"]);
    const zone = graph.nodes.find((node) => node.id === `${ZONE_PREFIX}ws:ws-a`)!;
    // 工作空间区域垫在最底下（手动区域框 -1 在它上面）
    expect(zone.zIndex).toBe(-2);
  });

  it("父子实线、接续紫色虚线箭头、worker 虚线", () => {
    const graph = buildGraph([parent, child, next], { ...base, positions });
    const parentEdge = graph.edges.find((edge) => edge.id === "e-parent:p->c")!;
    expect(parentEdge.style?.strokeDasharray).toBeUndefined();
    const follows = graph.edges.find((edge) => edge.id === "e-follows:p->n")!;
    expect(follows).toMatchObject({ label: "接续", sourceHandle: "right", targetHandle: "left" });
    expect(follows.style?.strokeDasharray).toBeTruthy();
    expect(follows.markerEnd).toBeTruthy();
    expect(graph.edges.some((edge) => edge.id === `e-worker:${WORKER_PREFIX}c:w1`)).toBe(true);
  });

  it("没有位置的卡不出边；搜索未命中的卡变暗；选中态透传", () => {
    const graph = buildGraph([parent, child, next], {
      ...base,
      positions: { p: positions.p, c: positions.c },
      matches: { cards: new Set(["c"]), directCards: new Set(["c"]), zones: new Set<string>(), frames: new Set<string>() },
      selected: new Set(["p"]),
    });
    expect(graph.nodes.some((node) => node.id === "n")).toBe(false);
    expect(graph.edges.some((edge) => edge.id.startsWith("e-follows"))).toBe(false);
    const p = graph.nodes.find((node) => node.id === "p")!;
    expect(p.selected).toBe(true);
    expect((p.data as { dimmed: boolean }).dimmed).toBe(true);
    const c = graph.nodes.find((node) => node.id === "c")!.data as { dimmed: boolean; searchHit: boolean };
    expect(c.dimmed).toBe(false);
    expect(c.searchHit).toBe(true);
    expect((p.data as { searchHit: boolean }).searchHit).toBe(false);
  });

  it("搜索命中的区域 / 区域框带 searchHit", () => {
    const a = makeThread({ id: "a", project: { path: "/repo/a", workspace: "ws-a" } });
    const graph = buildGraph([a], {
      ...base,
      positions: { a: { x: 0, y: 0 } },
      matches: { cards: new Set(["a"]), directCards: new Set<string>(), zones: new Set(["ws:ws-a"]), frames: new Set(["f1"]) },
      frames: {
        zones: [{ id: "f1", name: "前端", x: 0, y: 0, width: 400, height: 300 }],
        bindings: {},
        editingZoneId: null,
        dropZoneId: null,
        handlers: { onRename: vi.fn(), onEditDone: vi.fn(), onResizeStart: vi.fn(), onResizeEnd: vi.fn() },
      },
    });
    const zone = graph.nodes.find((node) => node.type === "zone")!;
    const frame = graph.nodes.find((node) => node.type === "frame")!;
    expect(zone.id.startsWith(ZONE_PREFIX)).toBe(true);
    expect((frame.data as { searchHit: boolean }).searchHit).toBe(true);
    const card = graph.nodes.find((node) => node.id === "a")!.data as { dimmed: boolean; searchHit: boolean };
    expect(card.dimmed).toBe(false);
    expect(card.searchHit).toBe(false);
  });
});

describe("buildGraph · 工作空间区域「+」", () => {
  it("点「+」把区域里的一张卡交出去（带出工作空间）", () => {
    const a = makeThread({ id: "a", project: { path: "/repo/a", workspace: "ws-a" } });
    const onNewTaskInZone = vi.fn();
    const graph = buildGraph([a], { ...base, positions: { a: { x: 0, y: 0 } }, onNewTaskInZone });
    const zone = graph.nodes.find((node) => node.id === `${ZONE_PREFIX}ws:ws-a`);
    (zone?.data as { onNewTask?: () => void }).onNewTask?.();
    expect(onNewTaskInZone).toHaveBeenCalledWith(a);
  });
});

describe("buildGraph · 连线", () => {
  const link = (id: string, from: string, to: string, kind: "flow" | "related") => ({
    id,
    from,
    to,
    kind,
    createdAt: "2026-01-01T00:00:00Z",
    createdBy: "user",
  });
  const flow = link("wl-1", "a", "b", "flow");
  const related = link("wl-2", "b", "c", "related");
  const a = makeThread({ id: "a", relations: { links: [flow] } });
  const b = makeThread({ id: "b", relations: { parent: "a", links: [flow, related] } });
  const c = makeThread({ id: "c", relations: { links: [related] } });
  const positions = { a: { x: 0, y: 0 }, b: { x: 400, y: 0 }, c: { x: 800, y: 0 } };
  const options = {
    ...base,
    positions,
    linkLabels: { flow: "流程", parent: "父子", related: "关联" },
  };

  it("流程实线箭头、关联点线无箭头，右口连左口，两端各出现一次也只画一条", () => {
    const graph = buildGraph([a, b, c], options);
    const flowEdges = graph.edges.filter((edge) => edge.id === `${LINK_EDGE_PREFIX}wl-1`);
    expect(flowEdges).toHaveLength(1);
    expect(flowEdges[0]).toMatchObject({ source: "a", target: "b", sourceHandle: "right", targetHandle: "left", label: "流程" });
    expect(flowEdges[0].style?.strokeDasharray).toBeUndefined();
    expect(flowEdges[0].markerEnd).toBeTruthy();
    expect(linkEdgeData(flowEdges[0])).toEqual({ linkId: "wl-1", kind: "flow" });
    const relatedEdge = graph.edges.find((edge) => edge.id === `${LINK_EDGE_PREFIX}wl-2`)!;
    expect(relatedEdge).toMatchObject({ label: "关联", selectable: true });
    expect(relatedEdge.style?.strokeDasharray).toBeTruthy();
    expect(relatedEdge.markerEnd).toBeUndefined();
    // 各种类颜色不同
    const colors = new Set(graph.edges.filter((edge) => linkEdgeData(edge)).map((edge) => edge.style?.stroke));
    expect(colors.size).toBe(2 + 1);
  });

  it("父子线可选中、带后端 id；接续线只读；worker 线不可交互", () => {
    const next = makeThread({ id: "n", relations: { follows: "c" } });
    const worker = makeThread({ id: "w", sessions: [makeSession({ sessionId: "s", role: "worker" })] });
    const graph = buildGraph([a, b, c, next, worker], {
      ...options,
      positions: { ...positions, n: { x: 1200, y: 0 }, w: { x: 0, y: 400 } },
    });
    const parent = graph.edges.find((edge) => edge.id === "e-parent:a->b")!;
    expect(parent).toMatchObject({ selectable: true, focusable: true, label: "父子" });
    expect(linkEdgeData(parent)).toEqual({ linkId: "parent:b", kind: "parent" });
    const follows = graph.edges.find((edge) => edge.id === "e-follows:c->n")!;
    expect(follows).toMatchObject({ selectable: false, focusable: false });
    expect(linkEdgeData(follows)).toEqual({ linkId: "follows:n", kind: "follows" });
    const workerEdge = graph.edges.find((edge) => edge.id.startsWith("e-worker:"))!;
    expect(workerEdge).toMatchObject({ selectable: false, focusable: false });
    expect(linkEdgeData(workerEdge)).toBeNull();
  });

  it("选中的线加粗；一端没位置的线不画", () => {
    const graph = buildGraph([a, b, c], { ...options, selectedLinkId: "wl-1" });
    const selected = graph.edges.find((edge) => edge.id === `${LINK_EDGE_PREFIX}wl-1`)!;
    expect(selected.selected).toBe(true);
    expect(Number(selected.style?.strokeWidth)).toBeGreaterThan(2);
    const partial = buildGraph([a, b, c], { ...options, positions: { a: positions.a, b: positions.b } });
    expect(partial.edges.some((edge) => edge.id === `${LINK_EDGE_PREFIX}wl-2`)).toBe(false);
  });
});
