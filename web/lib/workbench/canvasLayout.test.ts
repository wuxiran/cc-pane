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
  workerSessions,
  zoneRect,
  ZONE_GAP,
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

  describe("整理分行铺满一屏", () => {
    // 每个工作空间 3 张卡：一行排满的区域，便于算比例。
    const zoneThreads = (count: number) =>
      Array.from({ length: count }, (_, zone) =>
        Array.from({ length: 3 }, (_, card) =>
          makeThread({
            id: `z${zone}-${card}`,
            project: { workspace: `ws-${String(zone).padStart(2, "0")}`, path: `/repo/${zone}` },
          }),
        ),
      );
    const zoneRects = (zones: ReturnType<typeof zoneThreads>, positions: Record<string, { x: number; y: number }>) =>
      zones.map((members) => zoneRect(members, positions)!);
    const bounds = (rects: Array<{ x: number; y: number; width: number; height: number }>) => {
      const minX = Math.min(...rects.map((rect) => rect.x));
      const minY = Math.min(...rects.map((rect) => rect.y));
      const maxX = Math.max(...rects.map((rect) => rect.x + rect.width));
      const maxY = Math.max(...rects.map((rect) => rect.y + rect.height));
      return { width: maxX - minX, height: maxY - minY };
    };

    it("8 个区域按 16:9 排成多行，整体比例接近目标，区域互不相交", () => {
      const zones = zoneThreads(8);
      const positions = tidyLayout(zones.flat(), { aspect: 16 / 9 });
      const rects = zoneRects(zones, positions);
      expect(new Set(rects.map((rect) => rect.y)).size).toBeGreaterThanOrEqual(2);
      const box = bounds(rects);
      const aspect = box.width / box.height;
      expect(aspect).toBeGreaterThan(16 / 9 / 2);
      expect(aspect).toBeLessThan((16 / 9) * 2);
      for (let i = 0; i < rects.length; i += 1) {
        for (let j = i + 1; j < rects.length; j += 1) {
          const a = rects[i];
          const b = rects[j];
          expect(overlaps({ ...a, w: a.width, h: a.height }, { ...b, w: b.width, h: b.height })).toBe(false);
        }
      }
    });

    it("区域按名字顺序逐行摆放（行内从左到右，下一行在下方）", () => {
      const zones = zoneThreads(8);
      const rects = zoneRects(zones, tidyLayout(zones.flat(), { aspect: 16 / 9 }));
      for (let i = 1; i < rects.length; i += 1) {
        const prev = rects[i - 1];
        const cur = rects[i];
        if (cur.y === prev.y) expect(cur.x).toBeGreaterThan(prev.x);
        else {
          expect(cur.y).toBeGreaterThan(prev.y);
          expect(cur.x).toBe(rects[0].x);
        }
      }
    });

    it("窄而高的目标比例会排成更多行", () => {
      const zones = zoneThreads(8);
      const wide = zoneRects(zones, tidyLayout(zones.flat(), { aspect: 16 / 9 }));
      const tall = zoneRects(zones, tidyLayout(zones.flat(), { aspect: 0.5 }));
      expect(new Set(tall.map((rect) => rect.y)).size).toBeGreaterThan(new Set(wide.map((rect) => rect.y)).size);
    });

    it("只有一个区域时与原先的排法一致；不给比例按默认值", () => {
      const zones = zoneThreads(1);
      const positions = tidyLayout(zones.flat());
      expect(positions["z0-0"]).toEqual({ x: ZONE_PAD, y: ZONE_HEADER + ZONE_PAD });
      expect(positions["z0-1"].y).toBe(positions["z0-0"].y);
      expect(tidyLayout(zones.flat(), { aspect: 0.3 })).toEqual(positions);
      expect(tidyLayout(zones.flat(), { aspect: Number.NaN })).toEqual(positions);
    });

    it("没有任务时返回空", () => {
      expect(tidyLayout([], { aspect: 2 })).toEqual({});
    });

    // 卡数参差的真实分布：每个区域不同高度。
    const mixedZones = () =>
      [1, 1, 3, 4, 3, 1, 2, 4, 1, 2, 5, 1, 3].map((count, zone) =>
        Array.from({ length: count }, (_, card) =>
          makeThread({
            id: `m${zone}-${card}`,
            project: { workspace: `mx-${String(zone).padStart(2, "0")}`, path: `/repo/m${zone}` },
          }),
        ),
      );

    it("卡数参差时区域互不相交，彼此至少隔 ZONE_GAP", () => {
      const zones = mixedZones();
      const rects = zoneRects(zones, tidyLayout(zones.flat(), { aspect: 16 / 9 }));
      const grow = (r: { x: number; y: number; width: number; height: number }) => ({
        x: r.x,
        y: r.y,
        w: r.width + ZONE_GAP - 1,
        h: r.height + ZONE_GAP - 1,
      });
      for (let i = 0; i < rects.length; i += 1) {
        for (let j = i + 1; j < rects.length; j += 1) {
          expect(overlaps(grow(rects[i]), grow(rects[j]))).toBe(false);
        }
      }
    });

    it("矮区域下面不留空当：每个区域要么顶格，要么正上方隔 ZONE_GAP 就有别的区域", () => {
      const zones = mixedZones();
      const rects = zoneRects(zones, tidyLayout(zones.flat(), { aspect: 16 / 9 }));
      const top = Math.min(...rects.map((rect) => rect.y));
      for (const rect of rects) {
        if (rect.y === top) continue;
        const above = rects.some(
          (other) =>
            other !== rect
            && other.x < rect.x + rect.width
            && rect.x < other.x + other.width
            && rect.y - (other.y + other.height) === ZONE_GAP,
        );
        expect(above).toBe(true);
      }
    });
  });

  it("整理成多行后再来新卡：不压到下一行的区域（先试下方，挡住就放右侧）", () => {
    const a1 = makeThread({ id: "A1", project: { workspace: "ws-a", path: "/repo/a" } });
    const a2 = makeThread({ id: "A2", project: { workspace: "ws-a", path: "/repo/a" } });
    const a3 = makeThread({ id: "A3", project: { workspace: "ws-a", path: "/repo/a" } });
    const b1 = makeThread({ id: "B1", project: { workspace: "ws-b", path: "/repo/b" } });
    // 窄高比例：两个区域上下摆
    let positions = tidyLayout([a1, b1], { aspect: 0.5 });
    expect(positions.B1.y).toBeGreaterThan(positions.A1.y);
    positions = placeMissing([a1, a2, b1], positions);
    positions = placeMissing([a1, a2, a3, b1], positions);
    const all = [a1, a2, a3, b1];
    const boxes = all.map((thread) => ({ ...positions[thread.id], w: footprint(thread).width, h: footprint(thread).height }));
    for (let i = 0; i < boxes.length; i += 1) {
      for (let j = i + 1; j < boxes.length; j += 1) expect(overlaps(boxes[i], boxes[j])).toBe(false);
    }
    const zoneA = zoneRect([a1, a2, a3], positions)!;
    const zoneB = zoneRect([b1], positions)!;
    expect(overlaps({ ...zoneA, w: zoneA.width, h: zoneA.height }, { ...zoneB, w: zoneB.width, h: zoneB.height })).toBe(false);
    // 已有的卡不动
    expect(positions.A1).toEqual(tidyLayout([a1, b1], { aspect: 0.5 }).A1);
    expect(positions.B1).toEqual(tidyLayout([a1, b1], { aspect: 0.5 }).B1);
  });

  it("同一批里既有放到已有区域右侧的卡、又有全新区域：新区域让开刚放的卡（A/B 竖排后一起加 A2 与 C）", () => {
    const a1 = makeThread({ id: "A1", project: { workspace: "ws-a", path: "/repo/a" } });
    const a2 = makeThread({ id: "A2", project: { workspace: "ws-a", path: "/repo/a" } });
    const b1 = makeThread({ id: "B1", project: { workspace: "ws-b", path: "/repo/b" } });
    const c1 = makeThread({ id: "C1", project: { workspace: "ws-c", path: "/repo/c" } });
    const tidied = tidyLayout([a1, b1], { aspect: 0.5 });
    expect(tidied.B1.y).toBeGreaterThan(tidied.A1.y);
    const positions = placeMissing([a1, a2, b1, c1], tidied);
    expect(positions.A2.x).toBeGreaterThan(positions.A1.x); // 下方被 B 挡住，放在右侧
    const all = [a1, a2, b1, c1];
    const boxes = all.map((thread) => ({ ...positions[thread.id], w: footprint(thread).width, h: footprint(thread).height }));
    for (let i = 0; i < boxes.length; i += 1) {
      for (let j = i + 1; j < boxes.length; j += 1) expect(overlaps(boxes[i], boxes[j])).toBe(false);
    }
    const rects = [zoneRect([a1, a2], positions)!, zoneRect([b1], positions)!, zoneRect([c1], positions)!];
    for (let i = 0; i < rects.length; i += 1) {
      for (let j = i + 1; j < rects.length; j += 1) {
        expect(overlaps({ ...rects[i], w: rects[i].width, h: rects[i].height }, { ...rects[j], w: rects[j].width, h: rects[j].height })).toBe(false);
      }
    }
  });

  it("下方和右侧都被挡住时放到最下方，卡片不重叠", () => {
    const a1 = makeThread({ id: "A1", project: { workspace: "ws-a", path: "/repo/a" } });
    const a2 = makeThread({ id: "A2", project: { workspace: "ws-a", path: "/repo/a" } });
    const b1 = makeThread({ id: "B1", project: { workspace: "ws-b", path: "/repo/b" } });
    const c1 = makeThread({ id: "C1", project: { workspace: "ws-c", path: "/repo/c" } });
    const existing = { A1: { x: 0, y: 0 }, B1: { x: 0, y: CARD_H + 60 }, C1: { x: CARD_W + 60, y: 0 } };
    const positions = placeMissing([a1, a2, b1, c1], existing);
    const boxes = [a1, a2, b1, c1].map((thread) => ({ ...positions[thread.id], w: footprint(thread).width, h: footprint(thread).height }));
    for (let i = 0; i < boxes.length; i += 1) {
      for (let j = i + 1; j < boxes.length; j += 1) expect(overlaps(boxes[i], boxes[j])).toBe(false);
    }
    expect(positions.A2.y).toBeGreaterThan(existing.B1.y);
  });

  it("新卡找位置时不动已有的卡", () => {
    const existing = { p: { x: 500, y: 300 } };
    const placed = placeMissing([parent, c1, other], existing);
    expect(placed.p).toEqual({ x: 500, y: 300 });
    expect(placed.c1.y).toBeGreaterThan(300);
    expect(placed.o.x).toBeGreaterThan(500 + CARD_W);
  });

  it("只给还活着的 worker 留位置：进程已退、已结束、任务已完成 / 归档的都不占地", () => {
    const worker = (overrides = {}) => makeSession({ role: "worker", ...overrides });
    expect(workerSessions(makeThread({ sessions: [worker()] }))).toHaveLength(1);
    for (const thread of [
      makeThread({ sessions: [worker({ alive: false })] }),
      makeThread({ sessions: [worker({ endedAt: "2026-01-01T00:00:00Z" })] }),
      makeThread({ sessions: [worker({ range: { from: "turn:1", to: "turn:3" } })] }),
      makeThread({ state: "done", sessions: [worker()] }),
      makeThread({ state: "archived", sessions: [worker()] }),
    ]) {
      expect(workerSessions(thread)).toEqual([]);
      expect(footprint(thread).height).toBe(CARD_H);
    }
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
