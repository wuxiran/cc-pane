import { describe, expect, it } from "vitest";
import {
  ALL_CANVAS_ID,
  CLOSED_CANVAS_LIMIT,
  addTasksToSheet,
  addZone,
  arrange,
  bindTasks,
  closeSheet,
  commonZone,
  createSheet,
  emptyBook,
  emptySheet,
  groupTasks,
  moveZone,
  parseBook,
  rebindAfterMove,
  removeTasksFromSheet,
  removeZone,
  renameSheet,
  resizeZone,
  restoreSheet,
  sheetThreads,
  tasksInsideZone,
  zoneAt,
  MIN_ZONE_W,
  type CanvasSheet,
} from "./canvasBook";
import { CARD_H, CARD_W } from "./canvasLayout";

function sheetWith(positions: CanvasSheet["positions"]): CanvasSheet {
  return { ...emptySheet("s", "s", null), positions };
}

describe("canvasBook · 画布标签", () => {
  it("新建 / 改名 / 关闭进回收站 / 恢复；「全部任务」关不掉也改不了名", () => {
    let book = createSheet(emptyBook(), " iOS 发版 ", ["t1", "t1", "t2"], "cv-1");
    expect(book.activeId).toBe("cv-1");
    expect(book.sheets[1]).toMatchObject({ name: "iOS 发版", taskIds: ["t1", "t2"] });

    book = renameSheet(book, "cv-1", "本周重点");
    expect(book.sheets[1].name).toBe("本周重点");
    expect(renameSheet(book, ALL_CANVAS_ID, "x")).toBe(book);
    expect(closeSheet(book, ALL_CANVAS_ID)).toBe(book);

    book = closeSheet(book, "cv-1");
    expect(book.sheets.map((sheet) => sheet.id)).toEqual([ALL_CANVAS_ID]);
    expect(book.activeId).toBe(ALL_CANVAS_ID);
    expect(book.closed.map((sheet) => sheet.id)).toEqual(["cv-1"]);

    book = restoreSheet(book, "cv-1");
    expect(book.activeId).toBe("cv-1");
    expect(book.closed).toEqual([]);
  });

  it("回收站有上限", () => {
    let book = emptyBook();
    for (let i = 0; i < CLOSED_CANVAS_LIMIT + 3; i += 1) book = closeSheet(createSheet(book, `c${i}`, [], `c${i}`), `c${i}`);
    expect(book.closed).toHaveLength(CLOSED_CANVAS_LIMIT);
    expect(book.closed[0].id).toBe(`c${CLOSED_CANVAS_LIMIT + 2}`);
  });

  it("加到画布 / 移出画布（位置与绑定一起清掉）；「全部任务」包含一切", () => {
    let book = createSheet(emptyBook(), "x", ["a"], "cv");
    book = addTasksToSheet(book, "cv", ["b", "a"]);
    const sheet = book.sheets[1];
    expect(sheet.taskIds).toEqual(["a", "b"]);
    const threads = [{ id: "a" }, { id: "b" }, { id: "c" }];
    expect(sheetThreads(sheet, threads).map((thread) => thread.id)).toEqual(["a", "b"]);
    expect(sheetThreads(book.sheets[0], threads)).toHaveLength(3);

    const withZone = bindTasks(addZone({ ...sheet, positions: { a: { x: 0, y: 0 } } }, { x: 0, y: 0, width: 300, height: 300 }, "z").sheet, ["a"], "");
    const removed = removeTasksFromSheet({ ...withZone, bindings: { a: "z1" } }, ["a"]);
    expect(removed.taskIds).toEqual(["b"]);
    expect(removed.positions.a).toBeUndefined();
    expect(removed.bindings.a).toBeUndefined();
    expect(removeTasksFromSheet(book.sheets[0], ["a"])).toBe(book.sheets[0]);
  });

  it("解析存档：坏数据只丢那一项；旧版单画布迁进「全部任务」", () => {
    const raw = JSON.stringify({
      version: 2,
      activeId: "gone",
      sheets: [
        { id: "cv", name: "x", taskIds: ["a", 3], positions: { a: { x: 1, y: 2 }, b: { x: "bad" } }, zones: [{ id: "z", x: 0, y: 0, width: 10, height: 10 }, { id: 1 }], bindings: { a: "z", b: "missing" } },
        null,
      ],
      autoBind: false,
    });
    const book = parseBook(raw);
    expect(book.sheets.map((sheet) => sheet.id)).toEqual([ALL_CANVAS_ID, "cv"]);
    expect(book.activeId).toBe(ALL_CANVAS_ID);
    expect(book.autoBind).toBe(false);
    const sheet = book.sheets[1];
    expect(sheet.taskIds).toEqual(["a"]);
    expect(Object.keys(sheet.positions)).toEqual(["a"]);
    expect(sheet.zones).toHaveLength(1);
    expect(sheet.zones[0].width).toBe(MIN_ZONE_W);
    expect(sheet.bindings).toEqual({ a: "z" });

    const legacy = parseBook(null, JSON.stringify({ version: 1, positions: { a: { x: 5, y: 6 } }, viewport: { x: 1, y: 1, zoom: 2 } }));
    expect(legacy.sheets[0].positions.a).toEqual({ x: 5, y: 6 });
    expect(legacy.sheets[0].viewport).toEqual({ x: 1, y: 1, zoom: 2 });
    expect(parseBook("{not json").sheets).toHaveLength(1);
  });
});

describe("canvasBook · 区域框与绑定", () => {
  it("嵌套区域取最内层", () => {
    const outer = { id: "o", name: "", x: 0, y: 0, width: 1000, height: 1000 };
    const inner = { id: "i", name: "", x: 100, y: 100, width: 300, height: 300 };
    expect(zoneAt([outer, inner], { x: 150, y: 150 })?.id).toBe("i");
    expect(zoneAt([outer, inner], { x: 800, y: 800 })?.id).toBe("o");
    expect(zoneAt([outer, inner], { x: 2000, y: 0 })).toBeNull();
  });

  it("放下后逐张判断：进区域且开着默认绑定就绑；拖出原区域解绑；关着默认绑定不自动绑", () => {
    const { sheet: withZone, zoneId } = addZone(sheetWith({ a: { x: 10, y: 40 }, b: { x: 900, y: 900 } }), { x: 0, y: 0, width: 400, height: 300 }, "z");
    const bound = rebindAfterMove(withZone, ["a", "b"], true);
    expect(bound.bindings).toEqual({ a: zoneId });
    expect(rebindAfterMove(withZone, ["a"], false).bindings).toEqual({});

    const outside = rebindAfterMove({ ...bound, positions: { ...bound.positions, a: { x: 2000, y: 2000 } } }, ["a"], false);
    expect(outside.bindings).toEqual({});
  });

  it("拖区域框：绑定的卡和嵌套的框一起走；没绑定的卡留在原地", () => {
    let sheet = sheetWith({ a: { x: 20, y: 40 }, b: { x: 60, y: 60 }, free: { x: 30, y: 50 } });
    const outer = addZone(sheet, { x: 0, y: 0, width: 800, height: 600 }, "outer");
    sheet = outer.sheet;
    const inner = addZone(sheet, { x: 40, y: 40, width: 300, height: 200 }, "inner");
    sheet = bindTasks(bindTasks(inner.sheet, ["a"], outer.zoneId), ["b"], inner.zoneId);

    const moved = moveZone(sheet, outer.zoneId, { x: 100, y: 50 });
    expect(moved.positions.a).toEqual({ x: 120, y: 90 });
    expect(moved.positions.b).toEqual({ x: 160, y: 110 });
    expect(moved.positions.free).toEqual({ x: 30, y: 50 });
    expect(moved.zones.find((zone) => zone.id === inner.zoneId)).toMatchObject({ x: 140, y: 90 });
  });

  it("绑定成组 / 解散 / 共同所在的组 / 删框只解绑不动卡", () => {
    const sheet = sheetWith({ a: { x: 0, y: 0 }, b: { x: 300, y: 0 } });
    const grouped = groupTasks(sheet, ["a", "b"], "组")!;
    const zone = grouped.sheet.zones[0];
    expect(zone.x).toBeLessThan(0);
    expect(zone.x + zone.width).toBeGreaterThanOrEqual(300 + CARD_W);
    expect(commonZone(grouped.sheet, ["a", "b"])).toBe(grouped.zoneId);
    expect(commonZone(grouped.sheet, ["a"])).toBe(grouped.zoneId);
    expect(commonZone(sheet, ["a", "b"])).toBeNull();

    const removed = removeZone(grouped.sheet, grouped.zoneId);
    expect(removed.zones).toEqual([]);
    expect(removed.bindings).toEqual({});
    expect(removed.positions).toEqual(sheet.positions);
  });

  it("区域里的卡按中心判断；拉伸不小于最小尺寸", () => {
    const { sheet, zoneId } = addZone(sheetWith({ a: { x: 10, y: 10 }, b: { x: 500, y: 10 } }), { x: 0, y: 0, width: 400, height: 300 }, "z");
    expect(tasksInsideZone(sheet, zoneId)).toEqual(["a"]);
    const resized = resizeZone(sheet, zoneId, { x: 5, y: 6, width: 10, height: 10 });
    expect(resized.zones[0]).toMatchObject({ x: 5, y: 6, width: MIN_ZONE_W });
  });
});

describe("canvasBook · 排列", () => {
  const positions = { c: { x: 600, y: 300 }, a: { x: 0, y: 100 }, b: { x: 300, y: 0 } };
  it("排成行：按 x 顺序从选区左上角起排", () => {
    const out = arrange(positions, ["a", "b", "c"], "row");
    expect(out.a).toEqual({ x: 0, y: 0 });
    expect(out.b.y).toBe(0);
    expect(out.b.x).toBeGreaterThan(CARD_W);
    expect(out.c.x).toBeGreaterThan(out.b.x);
  });
  it("排成列：按 y 顺序", () => {
    const out = arrange(positions, ["a", "b", "c"], "column");
    expect(out.b).toEqual({ x: 0, y: 0 });
    expect(out.a.x).toBe(0);
    expect(out.a.y).toBeGreaterThan(CARD_H);
    expect(out.c.y).toBeGreaterThan(out.a.y);
  });
  it("网格：√n 列", () => {
    const out = arrange({ ...positions, d: { x: 900, y: 0 } }, ["a", "b", "c", "d"], "grid");
    expect(new Set(Object.values(out).map((at) => at.x)).size).toBe(2);
    expect(new Set(Object.values(out).map((at) => at.y)).size).toBe(2);
  });
});
