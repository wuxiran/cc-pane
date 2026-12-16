/**
 * 画布历史（docs/118「画布历史与撤回」）：每张画布一条，每一步带说明和时间，
 * 撤销 / 重做在这条历史上前后走；历史面板里可以一次退回到某步之前、或重做到某步。
 * 纯内存，不跨重启。思路借鉴 wb/try-neon 的 historyLog（带 label 的步骤列表）。
 */
import { useCallback, useMemo, useRef, useState } from "react";

/** 一条可撤销的操作。`label` 显示在历史面板里。 */
export interface CanvasCommand {
  label: string;
  undo: () => void | Promise<unknown>;
  redo: () => void | Promise<unknown>;
}

export interface HistoryEntry {
  id: number;
  label: string;
  at: number;
  /** 已被撤销（面板里划线显示，仍可「重做到这」） */
  undone: boolean;
}

export const HISTORY_LIMIT = 50;

interface Stacks {
  done: Array<CanvasCommand & { id: number; at: number }>;
  undone: Array<CanvasCommand & { id: number; at: number }>;
}

export interface CanvasHistory {
  push: (command: CanvasCommand) => void;
  undo: () => Promise<void>;
  redo: () => Promise<void>;
  canUndo: boolean;
  canRedo: boolean;
  /** 时间顺序：先是已生效的（旧 → 新），再是被撤销的（下一个能重做的在前） */
  entries: HistoryEntry[];
  /** 撤回到这步之前（这步及之后都撤销） */
  undoTo: (id: number) => Promise<void>;
  /** 重做到这步（含） */
  redoTo: (id: number) => Promise<void>;
}

let nextEntryId = 1;

/** 每张画布（scope）一条历史的存放处。传给 useCanvasHistory 就能让历史活得比组件久（换挂载点不丢）。 */
export type HistoryStore = Map<string, Stacks>;

export function createHistoryStore(): HistoryStore {
  return new Map();
}

export function useCanvasHistory(scope = "default", now: () => number = Date.now, store?: HistoryStore): CanvasHistory {
  const ownStore = useRef<HistoryStore>(createHistoryStore());
  const stacks = useRef(store ?? ownStore.current);
  stacks.current = store ?? ownStore.current;
  const busy = useRef(false);
  const [version, setVersion] = useState(0);
  const bump = useCallback(() => setVersion((value) => value + 1), []);

  const stacksOf = useCallback((key: string): Stacks => {
    let found = stacks.current.get(key);
    if (!found) {
      found = { done: [], undone: [] };
      stacks.current.set(key, found);
    }
    return found;
  }, []);

  const push = useCallback(
    (command: CanvasCommand) => {
      const current = stacksOf(scope);
      current.done = [...current.done, { ...command, id: nextEntryId++, at: now() }].slice(-HISTORY_LIMIT);
      current.undone = [];
      bump();
    },
    [scope, stacksOf, bump, now],
  );

  const stepBack = useCallback(async (): Promise<boolean> => {
    const current = stacksOf(scope);
    const command = current.done[current.done.length - 1];
    if (!command) return false;
    current.done = current.done.slice(0, -1);
    current.undone = [command, ...current.undone];
    bump();
    await command.undo();
    return true;
  }, [scope, stacksOf, bump]);

  const stepForward = useCallback(async (): Promise<boolean> => {
    const current = stacksOf(scope);
    const command = current.undone[0];
    if (!command) return false;
    current.undone = current.undone.slice(1);
    current.done = [...current.done, command];
    bump();
    await command.redo();
    return true;
  }, [scope, stacksOf, bump]);

  // 连续几步要按顺序等完（后端操作是异步的），期间再来的撤销 / 重做直接忽略。
  const exclusive = useCallback(async (run: () => Promise<void>) => {
    if (busy.current) return;
    busy.current = true;
    try {
      await run();
    } finally {
      busy.current = false;
    }
  }, []);

  const undo = useCallback(() => exclusive(async () => void (await stepBack())), [exclusive, stepBack]);
  const redo = useCallback(() => exclusive(async () => void (await stepForward())), [exclusive, stepForward]);

  const undoTo = useCallback(
    (id: number) =>
      exclusive(async () => {
        const current = stacksOf(scope);
        if (!current.done.some((entry) => entry.id === id)) return;
        while (current.done.some((entry) => entry.id === id)) {
          if (!(await stepBack())) break;
        }
      }),
    [exclusive, scope, stacksOf, stepBack],
  );

  const redoTo = useCallback(
    (id: number) =>
      exclusive(async () => {
        const current = stacksOf(scope);
        if (!current.undone.some((entry) => entry.id === id)) return;
        while (current.undone.some((entry) => entry.id === id)) {
          if (!(await stepForward())) break;
        }
      }),
    [exclusive, scope, stacksOf, stepForward],
  );

  const current = stacksOf(scope);
  const canUndo = current.done.length > 0;
  const canRedo = current.undone.length > 0;
  // version 让栈变化后返回新对象（按钮可用态跟着变），栈不变时引用稳定。
  return useMemo(() => {
    const entries: HistoryEntry[] = [
      ...current.done.map((entry) => ({ id: entry.id, label: entry.label, at: entry.at, undone: false })),
      ...current.undone.map((entry) => ({ id: entry.id, label: entry.label, at: entry.at, undone: true })),
    ];
    return { push, undo, redo, canUndo, canRedo, entries, undoTo, redoTo };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [push, undo, redo, canUndo, canRedo, undoTo, redoTo, version, scope]);
}
