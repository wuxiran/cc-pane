import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { CANVAS_STORAGE_KEY } from "@/lib/workbench/canvasLayout";
import { ALL_CANVAS_ID, CANVAS_BOOK_STORAGE_KEY } from "@/lib/workbench/canvasBook";
import { FLASH_MS, resetCanvasModelSharedState, useCanvasModel } from "./useCanvasModel";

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
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 750, y: 10 } }));
    act(() => vi.advanceTimersByTime(400));
    expect(JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!).sheets[0].positions.a).toEqual({ x: 750, y: 10 });

    const setItem = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("full", "QuotaExceededError");
    });
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 999, y: 10 } }));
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
    act(() => home.result.current.commitPositions(home.result.current.positions, { a: { x: 777, y: 333 } }));

    // 防抖还没到点：新实例先渲染（同一次提交里旧实例后卸载）
    const dock = renderHook(() => useCanvasModel(threads, true));
    expect(dock.result.current.positions.a).toEqual({ x: 777, y: 333 });

    home.unmount();
    dock.unmount();
    act(() => vi.advanceTimersByTime(400));
    const saved = JSON.parse(localStorage.getItem(CANVAS_BOOK_STORAGE_KEY)!);
    expect(saved.sheets[0].positions.a).toEqual({ x: 777, y: 333 });
  });

  it("提交只套用这一步动过的部分：期间别处加进来的卡不会被抹掉", () => {
    const threads = [makeThread({ id: "a" }), makeThread({ id: "b" })];
    const home = renderHook(() => useCanvasModel(threads, true));
    let sheetId = "";
    act(() => {
      sheetId = home.result.current.createSheet("自定义", ["a"]);
    });
    act(() => home.result.current.switchSheet(sheetId));
    const base = home.result.current.sheet;
    // 拖动开始后，别处把 b 加到了这张画布
    act(() => home.result.current.addToSheet(sheetId, ["b"]));
    const bAt = home.result.current.positions.b;
    expect(bAt).toBeDefined();
    act(() => home.result.current.commitSheet(base, { ...base, positions: { ...base.positions, a: { x: 900, y: 900 } } }));
    expect(home.result.current.positions.a).toEqual({ x: 900, y: 900 });
    expect(home.result.current.sheet.taskIds).toEqual(["a", "b"]);
    expect(home.result.current.positions.b).toEqual(bAt);
    home.unmount();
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
    act(() => result.current.removeFromSheet(["b"]));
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
