import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { CANVAS_STORAGE_KEY } from "@/lib/workbench/canvasLayout";
import { ALL_CANVAS_ID, CANVAS_BOOK_STORAGE_KEY } from "@/lib/workbench/canvasBook";
import { FLASH_MS, HISTORY_LIMIT, resetCanvasModelSharedState, useCanvasHistory, useCanvasModel } from "./useCanvasModel";

const noop = { undo: () => undefined, redo: () => undefined };

describe("useCanvasHistory", () => {
  it("撤销 / 重做，新操作清空重做栈，有上限", async () => {
    const { result } = renderHook(() => useCanvasHistory());
    const log: string[] = [];
    act(() => result.current.push({ label: "1", undo: () => void log.push("u1"), redo: () => void log.push("r1") }));
    act(() => result.current.push({ label: "2", undo: () => void log.push("u2"), redo: () => void log.push("r2") }));
    expect(result.current.canUndo).toBe(true);
    await act(() => result.current.undo());
    await act(() => result.current.redo());
    expect(log).toEqual(["u2", "r2"]);
    await act(() => result.current.undo());
    act(() => result.current.push({ label: "3", ...noop }));
    expect(result.current.canRedo).toBe(false);

    for (let i = 0; i < HISTORY_LIMIT + 5; i += 1) act(() => result.current.push({ label: `x${i}`, ...noop }));
    expect(result.current.entries).toHaveLength(HISTORY_LIMIT);
  });

  it("历史面板：退回到某步之前、重做到某步；被撤销的标出来", async () => {
    const { result } = renderHook(() => useCanvasHistory("s", () => 1000));
    const log: string[] = [];
    for (const name of ["a", "b", "c"]) {
      act(() => result.current.push({ label: name, undo: () => void log.push(`u${name}`), redo: () => void log.push(`r${name}`) }));
    }
    const [a, b] = result.current.entries;
    await act(() => result.current.undoTo(a.id));
    expect(log).toEqual(["uc", "ub", "ua"]);
    expect(result.current.entries.map((entry) => [entry.label, entry.undone])).toEqual([
      ["a", true],
      ["b", true],
      ["c", true],
    ]);
    await act(() => result.current.redoTo(b.id));
    expect(log.slice(3)).toEqual(["ra", "rb"]);
    expect(result.current.entries.map((entry) => entry.undone)).toEqual([false, false, true]);
    expect(result.current.entries[0].at).toBe(1000);
  });

  it("每张画布一条历史", () => {
    const { result, rerender } = renderHook(({ scope }) => useCanvasHistory(scope), { initialProps: { scope: "one" } });
    act(() => result.current.push({ label: "on one", ...noop }));
    rerender({ scope: "two" });
    expect(result.current.entries).toEqual([]);
    rerender({ scope: "one" });
    expect(result.current.entries.map((entry) => entry.label)).toEqual(["on one"]);
  });
});

describe("useCanvasModel", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.removeItem(CANVAS_STORAGE_KEY);
    localStorage.removeItem(CANVAS_BOOK_STORAGE_KEY);
    resetCanvasModelSharedState();
  });
  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("落盘失败（存储满）时改动留在内存里，换挂载点后还在", () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 750, y: 10 } }, "移动"));
    act(() => vi.advanceTimersByTime(400));
    expect(JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!).sheets[0].positions.a).toEqual({ x: 750, y: 10 });

    const setItem = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 999, y: 10 } }, "移动"));
    act(() => vi.advanceTimersByTime(400));
    home.unmount();
    expect(setItem).toHaveBeenCalled();

    const dock = renderHook(() => useCanvasModel(threads, true));
    expect(dock.result.current.positions.a).toEqual({ x: 999, y: 10 });

    // 存储恢复后照常落盘
    setItem.mockRestore();
    act(() => dock.result.current.setPositions({ a: { x: 1000, y: 10 } }));
    act(() => vi.advanceTimersByTime(400));
    expect(JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!).sheets[0].positions.a).toEqual({ x: 1000, y: 10 });
    dock.unmount();
  });

  it("撤销历史跨挂载点：首页做的操作到右侧面板里能撤销 / 重做，再回首页也在", async () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    const before = home.result.current.positions;
    act(() => home.result.current.commitPositions(before, { a: { x: 500, y: 500 } }, "移动"));
    expect(home.result.current.history.canUndo).toBe(true);
    home.unmount();

    const dock = renderHook(() => useCanvasModel(threads, true));
    expect(dock.result.current.history.canUndo).toBe(true);
    expect(dock.result.current.history.entries.map((entry) => entry.label)).toEqual(["移动"]);
    await act(() => dock.result.current.history.undo());
    expect(dock.result.current.positions.a).toEqual(before.a);
    dock.unmount();

    const back = renderHook(() => useCanvasModel(threads, true));
    expect(back.result.current.history.canRedo).toBe(true);
    await act(() => back.result.current.history.redo());
    expect(back.result.current.positions.a).toEqual({ x: 500, y: 500 });
    back.unmount();
  });

  it("给新卡找位置、落盘；首次加载之后出现的新卡闪一下", () => {
    const first = [makeThread({ id: "a" })];
    const { result, rerender } = renderHook(({ threads }) => useCanvasModel(threads, true), { initialProps: { threads: first } });
    expect(result.current.positions.a).toBeDefined();
    expect(result.current.flashing.has("a")).toBe(false);

    rerender({ threads: [...first, makeThread({ id: "b" })] });
    expect(result.current.positions.b).toBeDefined();
    expect(result.current.flashing.has("b")).toBe(true);
    act(() => vi.advanceTimersByTime(FLASH_MS + 1));
    expect(result.current.flashing.has("b")).toBe(false);

    act(() => vi.advanceTimersByTime(500));
    const saved = JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!);
    expect(saved.sheets[0].positions.b).toBeDefined();
  });

  it("换挂载点（首页 ↔ 右侧面板）不丢还在防抖的改动：画布本只有一份，卸载后照常落盘", () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 777, y: 333 } }, "移动"));

    // 防抖还没到点：新实例先渲染（同一次提交里旧实例后卸载）
    const dock = renderHook(() => useCanvasModel(threads, true));
    expect(dock.result.current.positions.a).toEqual({ x: 777, y: 333 });

    home.unmount();
    dock.unmount();
    act(() => vi.advanceTimersByTime(400));
    const saved = JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!);
    expect(saved.sheets[0].positions.a).toEqual({ x: 777, y: 333 });
  });

  it("撤销只回滚这一步动过的部分：换挂载点后加进来的卡不会被撤掉", async () => {
    const threads = [makeThread({ id: "a" }), makeThread({ id: "b" }), makeThread({ id: "c" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    let sheetId = "";
    act(() => {
      sheetId = home.result.current.createSheet("自定义", ["a"]);
    });
    act(() => home.result.current.switchSheet(sheetId));
    const before = home.result.current.positions;
    act(() => home.result.current.commitPositions(before, { ...before, a: { x: 900, y: 900 } }, "移动"));
    home.unmount();

    const dock = renderHook(() => useCanvasModel(threads, true));
    // 在「全部任务」里把 b 加到这张画布（不进这张画布的历史）
    act(() => dock.result.current.addToSheet(sheetId, ["b"]));
    expect(dock.result.current.sheet.taskIds).toEqual(["a", "b"]);
    const bAt = dock.result.current.positions.b;
    expect(bAt).toBeDefined();

    await act(() => dock.result.current.history.undo());
    expect(dock.result.current.positions.a).toEqual(before.a);
    expect(dock.result.current.sheet.taskIds).toEqual(["a", "b"]);
    expect(dock.result.current.positions.b).toEqual(bAt);
    await act(() => dock.result.current.history.redo());
    expect(dock.result.current.positions.a).toEqual({ x: 900, y: 900 });
    expect(dock.result.current.sheet.taskIds).toEqual(["a", "b"]);
    dock.unmount();
  });

  it("撤销新建区域 / 重做删除区域：之后绑到这个区域的卡一起解绑，无关绑定和后加的卡不动", async () => {
    const threads = [makeThread({ id: "a" }), makeThread({ id: "b" }), makeThread({ id: "c" })];
    const { result } = renderHook(() => useCanvasModel(threads, true));
    const zone = (id: string) => ({ id, name: "", x: 0, y: 0, width: 400, height: 300 });
    // 先有一个无关区域 z0，a 绑在上面（不进历史）
    act(() => result.current.setSheet({ ...result.current.sheet, zones: [zone("z0")], bindings: { a: "z0" } }));

    // 新建 z1（进历史），之后 b 被自动绑到 z1（不进历史）
    act(() => result.current.editSheet("新建区域", (sheet) => ({ ...sheet, zones: [...sheet.zones, zone("z1")] })));
    act(() => result.current.setSheet({ ...result.current.sheet, bindings: { ...result.current.sheet.bindings, b: "z1" } }));
    const bAt = result.current.positions.b;

    await act(() => result.current.history.undo());
    expect(result.current.sheet.zones.map((item) => item.id)).toEqual(["z0"]);
    expect(result.current.sheet.bindings).toEqual({ a: "z0" });
    expect(result.current.positions.b).toEqual(bAt);

    // 删除 z0（进历史）→ 撤销（z0 回来）→ 之后 c 绑到 z0 → 重做删除：a、c 都解绑
    act(() => result.current.editSheet("删除区域", (sheet) => ({
      ...sheet,
      zones: sheet.zones.filter((item) => item.id !== "z0"),
      bindings: Object.fromEntries(Object.entries(sheet.bindings).filter(([, zoneId]) => zoneId !== "z0")),
    })));
    await act(() => result.current.history.undo());
    expect(result.current.sheet.bindings).toEqual({ a: "z0" });
    act(() => result.current.setSheet({ ...result.current.sheet, bindings: { ...result.current.sheet.bindings, c: "z0" } }));
    await act(() => result.current.history.redo());
    expect(result.current.sheet.zones).toEqual([]);
    expect(result.current.sheet.bindings).toEqual({});
    expect(Object.keys(result.current.positions).sort()).toEqual(["a", "b", "c"]);
  });

  it("异步撤销跨挂载点也互斥：首页开始的撤销没完成，面板里的重做被忽略", async () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    let release!: () => void;
    const log: string[] = [];
    act(() => home.result.current.history.push({
      label: "改名",
      undo: () => new Promise<void>((resolve) => { release = () => { log.push("undo"); resolve(); }; }),
      redo: () => void log.push("redo"),
    }));
    let undoing!: Promise<void>;
    act(() => {
      undoing = home.result.current.history.undo();
    });
    home.unmount();

    const dock = renderHook(() => useCanvasModel(threads, true));
    await act(() => dock.result.current.history.redo());
    expect(log).toEqual([]);
    release();
    await act(() => undoing);
    expect(log).toEqual(["undo"]);
    expect(dock.result.current.history.canRedo).toBe(true);
    dock.unmount();
  });

  it("没有画布挂着时完成的撤销照样改到画布本上（不会只记账不生效）", async () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    const before = home.result.current.positions;
    act(() => home.result.current.commitPositions(before, { a: { x: 600, y: 600 } }, "移动"));
    let release!: () => void;
    act(() => home.result.current.history.push({
      label: "改名",
      undo: () => new Promise<void>((resolve) => { release = resolve; }),
      redo: () => undefined,
    }));
    let undoing!: Promise<void>;
    act(() => {
      undoing = home.result.current.history.undoTo(home.result.current.history.entries[0].id);
    });
    home.unmount(); // 面板关了、首页在概览：没有画布挂着
    release();
    await act(() => undoing);

    const back = renderHook(() => useCanvasModel(threads, true));
    expect(back.result.current.positions.a).toEqual(before.a);
    expect(back.result.current.history.entries.map((entry) => entry.undone)).toEqual([true, true]);
    back.unmount();
  });

  it("换挂载点后才到的异步历史条目，新挂载点立刻看得到", async () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 1, y: 1 } }, "移动"));
    const latePush = home.result.current.history.push;
    home.unmount();

    const dock = renderHook(() => useCanvasModel(threads, true));
    act(() => latePush({ label: "改名", undo: () => undefined, redo: () => undefined }));
    expect(dock.result.current.history.entries.map((entry) => entry.label)).toEqual(["移动", "改名"]);
    dock.unmount();
  });

  it("整理 / 拖动提交可撤销，历史带说明", async () => {
    const { result } = renderHook(() => useCanvasModel([makeThread({ id: "a" })], true));
    const before = result.current.positions;
    act(() => result.current.commitPositions(before, { ...before, a: { x: 999, y: 999 } }, "移动"));
    expect(result.current.positions.a).toEqual({ x: 999, y: 999 });
    expect(result.current.history.entries.map((entry) => entry.label)).toEqual(["移动"]);
    await act(() => result.current.history.undo());
    expect(result.current.positions.a).toEqual(before.a);
    await act(() => result.current.history.redo());
    expect(result.current.positions.a).toEqual({ x: 999, y: 999 });
  });

  it("自定义画布：只放挑出来的任务，位置与相机各自独立；切回「全部任务」不受影响", () => {
    const threads = [makeThread({ id: "a" }), makeThread({ id: "b" })];
    const { result } = renderHook(() => useCanvasModel(threads, true));
    const allPositions = result.current.positions;
    act(() => {
      result.current.createSheet("本周重点", ["b"]);
    });
    expect(result.current.sheet.name).toBe("本周重点");
    expect(result.current.threads.map((thread) => thread.id)).toEqual(["b"]);
    expect(Object.keys(result.current.positions)).toEqual(["b"]);
    act(() => result.current.setViewport({ x: 1, y: 2, zoom: 0.5 }));
    act(() => result.current.removeFromSheet(["b"], "移出"));
    expect(result.current.threads).toEqual([]);

    act(() => result.current.switchSheet(ALL_CANVAS_ID));
    expect(result.current.positions).toEqual(allPositions);
    expect(result.current.viewport).toBeNull();
  });

  it("视图模式按画布记住", () => {
    const { result } = renderHook(() => useCanvasModel([makeThread({ id: "a" })], true));
    act(() => result.current.setView("timeline"));
    act(() => {
      result.current.createSheet("x");
    });
    expect(result.current.sheet.view).toBe("canvas");
    act(() => result.current.switchSheet(ALL_CANVAS_ID));
    expect(result.current.sheet.view).toBe("timeline");
  });

  it("从旧版单画布存档迁移", () => {
    localStorage.setItem(CANVAS_STORAGE_KEY, JSON.stringify({ version: 1, positions: { a: { x: 7, y: 8 } }, viewport: null, panel: null }));
    const { result } = renderHook(() => useCanvasModel([makeThread({ id: "a" })], true));
    expect(result.current.positions.a).toEqual({ x: 7, y: 8 });
  });
});
