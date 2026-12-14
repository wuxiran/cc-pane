import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { CANVAS_STORAGE_KEY } from "@/lib/workbench/canvasLayout";
import { FLASH_MS, HISTORY_LIMIT, useCanvasHistory, useCanvasModel } from "./useCanvasModel";

describe("useCanvasHistory", () => {
  it("撤销 / 重做，新操作清空重做栈，有上限", () => {
    const { result } = renderHook(() => useCanvasHistory());
    const log: string[] = [];
    act(() => result.current.push({ undo: () => void log.push("u1"), redo: () => void log.push("r1") }));
    act(() => result.current.push({ undo: () => void log.push("u2"), redo: () => void log.push("r2") }));
    expect(result.current.canUndo).toBe(true);
    act(() => result.current.undo());
    act(() => result.current.redo());
    expect(log).toEqual(["u2", "r2"]);
    act(() => result.current.undo());
    act(() => result.current.push({ undo: () => undefined, redo: () => undefined }));
    expect(result.current.canRedo).toBe(false);

    for (let i = 0; i < HISTORY_LIMIT + 5; i += 1) act(() => result.current.push({ undo: () => undefined, redo: () => undefined }));
    let undone = 0;
    while (result.current.canUndo) {
      act(() => result.current.undo());
      undone += 1;
    }
    expect(undone).toBe(HISTORY_LIMIT);
  });
});

describe("useCanvasModel", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.removeItem(CANVAS_STORAGE_KEY);
  });
  afterEach(() => vi.useRealTimers());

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
    expect(JSON.parse(localStorage.getItem(CANVAS_STORAGE_KEY)!).positions.b).toBeDefined();
  });

  it("拖动提交可撤销", () => {
    const { result } = renderHook(() => useCanvasModel([makeThread({ id: "a" })], true));
    const before = result.current.positions;
    act(() => result.current.commitPositions(before, { ...before, a: { x: 999, y: 999 } }));
    expect(result.current.positions.a).toEqual({ x: 999, y: 999 });
    act(() => result.current.history.undo());
    expect(result.current.positions.a).toEqual(before.a);
    act(() => result.current.history.redo());
    expect(result.current.positions.a).toEqual({ x: 999, y: 999 });
  });
});
