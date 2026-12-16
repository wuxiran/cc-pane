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

  it("换挂载点（首页 ↔ 右侧面板）不丢还在防抖的改动：新实例接过未落盘的画布本，旧实例卸载时落盘", () => {
    const threads = [makeThread({ id: "a" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 777, y: 333 } }, "移动"));

    // 防抖还没到点：新实例先渲染（同一次提交里旧实例后卸载）
    const dock = renderHook(() => useCanvasModel(threads, true));
    expect(dock.result.current.positions.a).toEqual({ x: 777, y: 333 });

    home.unmount();
    const saved = JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!);
    expect(saved.sheets[0].positions.a).toEqual({ x: 777, y: 333 });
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
