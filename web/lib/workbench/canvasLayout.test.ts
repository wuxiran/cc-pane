import { describe, expect, it } from "vitest";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import {
  CANVAS_STORAGE_KEY,
  CARD_H,
  CARD_W,
  childSlot,
  emptyCanvas,
  footprint,
  groupZones,
  loadCanvas,
  nextFarMode,
  parseCanvas,
  placeMissing,
  prunePositions,
  saveCanvas,
  tidyLayout,
  translate,
  WORKER_H,
  zoneRect,
  ZONE_HEADER,
  ZONE_PAD,
} from "./canvasLayout";

function overlaps(a: { x: number; y: number; w: number; h: number }, b: { x: number; y: number; w: number; h: number }) {
  return a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
}

describe("workbench canvas layout", () => {
  const parent = makeThread({ id: "p", relations: { children: ["c1", "c2"] } });
  const c1 = makeThread({ id: "c1", relations: { parent: "p" } });
  const c2 = makeThread({ id: "c2", relations: { parent: "p" } });
  const other = makeThread({ id: "o", project: { workspace: "ws-b", path: "/repo/beta" } });

  it("远景切换带滞回，不在阈值附近抖动", () => {
    expect(nextFarMode(false, 0.5)).toBe(false);
    expect(nextFarMode(false, 0.4)).toBe(true);
    expect(nextFarMode(true, 0.5)).toBe(true);
    expect(nextFarMode(true, 0.6)).toBe(false);
  });

  it("按工作空间分区", () => {
    expect(groupZones([other, parent, c1]).map((zone) => [zone.label, zone.taskIds])).toEqual([
      ["ws-a", ["p", "c1"]],
      ["ws-b", ["o"]],
    ]);
  });

  it("整理：子任务在父任务下方，卡片互不重叠，区域不相交", () => {
    const threads = [parent, c1, c2, other];
    const positions = tidyLayout(threads);
    expect(positions.c1.y).toBeGreaterThan(positions.p.y);
    expect(positions.c2.y).toBe(positions.c1.y);
    const boxes = threads.map((thread) => ({ ...positions[thread.id], w: footprint(thread).width, h: footprint(thread).height }));
    for (let i = 0; i < boxes.length; i += 1) {
      for (let j = i + 1; j < boxes.length; j += 1) expect(overlaps(boxes[i], boxes[j])).toBe(false);
    }
    const zoneA = zoneRect([parent, c1, c2], positions)!;
    const zoneB = zoneRect([other], positions)!;
    expect(overlaps({ ...zoneA, w: zoneA.width, h: zoneA.height }, { ...zoneB, w: zoneB.width, h: zoneB.height })).toBe(false);
  });

  it("新卡找位置时不动已有的卡", () => {
    const existing = { p: { x: 500, y: 300 } };
    const placed = placeMissing([parent, c1, other], existing);
    expect(placed.p).toEqual({ x: 500, y: 300 });
    expect(placed.c1.y).toBeGreaterThan(300);
    expect(placed.o.x).toBeGreaterThan(500 + CARD_W);
  });

  it("worker 小条算进卡片占地", () => {
    const withWorker = makeThread({ sessions: [makeSession({ role: "worker" })] });
    expect(footprint(withWorker).height).toBeGreaterThan(CARD_H + WORKER_H);
    expect(footprint(makeThread()).height).toBe(CARD_H);
  });

  it("区域外框包住成员并留出标题栏", () => {
    const rect = zoneRect([makeThread()], { t1: { x: 100, y: 100 } })!;
    expect(rect).toEqual({ x: 100 - ZONE_PAD, y: 100 - ZONE_PAD - ZONE_HEADER, width: CARD_W + ZONE_PAD * 2, height: CARD_H + ZONE_PAD * 2 + ZONE_HEADER });
    expect(zoneRect([makeThread()], {})).toBeNull();
  });

  it("整体平移、子任务落点、剪掉已删除任务的位置", () => {
    expect(translate({ a: { x: 1, y: 1 }, b: { x: 5, y: 5 } }, ["a"], { x: 10, y: 20 })).toEqual({ a: { x: 11, y: 21 }, b: { x: 5, y: 5 } });
    const slot = childSlot(parent, [c1], { p: { x: 0, y: 0 }, c1: { x: 0, y: CARD_H + 36 + 12 } })!;
    expect(slot.x).toBeGreaterThan(0);
    expect(prunePositions({ a: { x: 0, y: 0 }, gone: { x: 1, y: 1 } }, new Set(["a"]))).toEqual({ a: { x: 0, y: 0 } });
  });

  it("视图存档：坏数据按缺省处理，往返一致", () => {
    expect(parseCanvas(null)).toEqual(emptyCanvas());
    expect(parseCanvas("{oops")).toEqual(emptyCanvas());
    const parsed = parseCanvas(JSON.stringify({ positions: { a: { x: 1, y: 2 }, bad: { x: "1" } }, viewport: { x: 0, y: 0, zoom: 0 } }));
    expect(parsed.positions).toEqual({ a: { x: 1, y: 2 } });
    expect(parsed.viewport).toBeNull();

    const store = new Map<string, string>();
    const storage = { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, value: string) => void store.set(key, value) };
    const state = { version: 1 as const, positions: { a: { x: 3, y: 4 } }, viewport: { x: 1, y: 2, zoom: 0.8 }, panel: { x: 5, y: 6, width: 300, height: 400 } };
    saveCanvas(state, storage);
    expect(store.has(CANVAS_STORAGE_KEY)).toBe(true);
    expect(loadCanvas(storage)).toEqual(state);
  });
});
