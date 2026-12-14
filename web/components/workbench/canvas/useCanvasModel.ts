/**
 * 画布模型：卡片位置（本地持久化）、视口与详情面板位置、撤销/重做、新卡闪烁。
 * 任务本身来自后端；这里只管「摆在哪」这一层视图状态，不改布局（layout）数据。
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { TaskThread } from "@/types/workbench";
import {
  loadCanvas,
  placeMissing,
  prunePositions,
  saveCanvas,
  type CanvasPersisted,
  type PanelRect,
  type Viewport,
  type XY,
} from "@/lib/workbench/canvasLayout";

/** 一条可撤销的操作。 */
export interface CanvasCommand {
  undo: () => void | Promise<unknown>;
  redo: () => void | Promise<unknown>;
}

export const HISTORY_LIMIT = 50;
export const FLASH_MS = 1800;
const SAVE_DEBOUNCE_MS = 300;

export interface CanvasHistory {
  push: (command: CanvasCommand) => void;
  undo: () => void;
  redo: () => void;
  canUndo: boolean;
  canRedo: boolean;
}

/** 纯内存的撤销栈（画布历史不跨重启）。 */
export function useCanvasHistory(): CanvasHistory {
  const undoStack = useRef<CanvasCommand[]>([]);
  const redoStack = useRef<CanvasCommand[]>([]);
  const [version, setVersion] = useState(0);
  const bump = useCallback(() => setVersion((value) => value + 1), []);

  const push = useCallback(
    (command: CanvasCommand) => {
      undoStack.current = [...undoStack.current, command].slice(-HISTORY_LIMIT);
      redoStack.current = [];
      bump();
    },
    [bump],
  );
  const undo = useCallback(() => {
    const command = undoStack.current[undoStack.current.length - 1];
    if (!command) return;
    undoStack.current = undoStack.current.slice(0, -1);
    redoStack.current = [...redoStack.current, command];
    bump();
    void command.undo();
  }, [bump]);
  const redo = useCallback(() => {
    const command = redoStack.current[redoStack.current.length - 1];
    if (!command) return;
    redoStack.current = redoStack.current.slice(0, -1);
    undoStack.current = [...undoStack.current, command];
    bump();
    void command.redo();
  }, [bump]);

  const canUndo = undoStack.current.length > 0;
  const canRedo = redoStack.current.length > 0;
  // version 让栈变化后返回新对象（按钮可用态跟着变），栈不变时引用稳定。
  return useMemo(
    () => ({ push, undo, redo, canUndo, canRedo }),
    [push, undo, redo, canUndo, canRedo, version],
  );
}

export interface CanvasModel {
  positions: Record<string, XY>;
  /** 直接替换位置（拖动中的连续更新，不进历史） */
  setPositions: (next: Record<string, XY>) => void;
  /** 替换位置并记一条可撤销的历史（拖动结束、整理） */
  commitPositions: (before: Record<string, XY>, after: Record<string, XY>) => void;
  /** 下一张出现的卡放在这里（右键「在这里新建」） */
  reserveSlot: (taskId: string, at: XY) => void;
  viewport: Viewport | null;
  setViewport: (viewport: Viewport) => void;
  panel: PanelRect | null;
  setPanel: (panel: PanelRect) => void;
  flashing: ReadonlySet<string>;
  flash: (taskId: string) => void;
  history: CanvasHistory;
}

export function useCanvasModel(threads: readonly TaskThread[], loaded: boolean): CanvasModel {
  const [state, setState] = useState<CanvasPersisted>(() => loadCanvas());
  const [flashing, setFlashing] = useState<ReadonlySet<string>>(() => new Set());
  const history = useCanvasHistory();
  const knownIds = useRef<Set<string> | null>(null);
  const flashTimers = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  const flash = useCallback((taskId: string) => {
    setFlashing((current) => new Set(current).add(taskId));
    const timers = flashTimers.current;
    const previous = timers.get(taskId);
    if (previous) clearTimeout(previous);
    timers.set(
      taskId,
      setTimeout(() => {
        timers.delete(taskId);
        setFlashing((current) => {
          const next = new Set(current);
          next.delete(taskId);
          return next;
        });
      }, FLASH_MS),
    );
  }, []);

  useEffect(() => {
    const timers = flashTimers.current;
    return () => {
      for (const timer of timers.values()) clearTimeout(timer);
      timers.clear();
    };
  }, []);

  // 新任务出现：找位置（不动用户拖过的卡），首次加载之后出现的新卡闪一下（docs/118 §7.8）。
  useEffect(() => {
    if (!loaded) return;
    const liveIds = new Set(threads.map((thread) => thread.id));
    if (knownIds.current) {
      for (const id of liveIds) if (!knownIds.current.has(id)) flash(id);
    }
    knownIds.current = liveIds;
    setState((current) => {
      const pruned = prunePositions(current.positions, liveIds);
      const placed = placeMissing(threads, pruned);
      const changed =
        Object.keys(placed).length !== Object.keys(current.positions).length ||
        Object.entries(placed).some(([id, at]) => current.positions[id] !== at);
      return changed ? { ...current, positions: placed } : current;
    });
  }, [threads, loaded, flash]);

  // 视图状态防抖落盘。
  useEffect(() => {
    const timer = setTimeout(() => saveCanvas(state), SAVE_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [state]);

  const setPositions = useCallback((next: Record<string, XY>) => {
    setState((current) => ({ ...current, positions: next }));
  }, []);

  const commitPositions = useCallback(
    (before: Record<string, XY>, after: Record<string, XY>) => {
      setPositions(after);
      history.push({
        undo: () => setState((current) => ({ ...current, positions: { ...current.positions, ...before } })),
        redo: () => setState((current) => ({ ...current, positions: { ...current.positions, ...after } })),
      });
    },
    [history, setPositions],
  );

  const reserveSlot = useCallback((taskId: string, at: XY) => {
    setState((current) => ({ ...current, positions: { ...current.positions, [taskId]: at } }));
  }, []);

  const setViewport = useCallback((viewport: Viewport) => {
    setState((current) => ({ ...current, viewport }));
  }, []);

  const setPanel = useCallback((panel: PanelRect) => {
    setState((current) => ({ ...current, panel }));
  }, []);

  return useMemo(
    () => ({
      positions: state.positions,
      setPositions,
      commitPositions,
      reserveSlot,
      viewport: state.viewport,
      setViewport,
      panel: state.panel,
      setPanel,
      flashing,
      flash,
      history,
    }),
    [state, setPositions, commitPositions, reserveSlot, setViewport, setPanel, flashing, flash, history],
  );
}
