/**
 * 画布历史（docs/118「画布历史与撤回」）：每张画布一条，每一步带说明和时间，
 * 撤销 / 重做在这条历史上前后走；历史面板里可以一次退回到某步之前、或重做到某步。
 * 纯内存，不跨重启。思路借鉴 wb/try-neon 的 historyLog（带 label 的步骤列表）。
 *
 * 历史放在一个外部 store（HistoryStore）里，组件只订阅：栈、互斥（busy）、版本号都只有一份。
 * 工作台在首页与右侧面板之间换挂载点（workbenchDock.ts）时，进行中的异步撤销 / 重做、
 * 晚到的异步入栈，都对着同一份状态，和哪个组件挂着无关。
 */
import { useCallback, useMemo, useState, useSyncExternalStore } from "react";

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

type StoredCommand = CanvasCommand & { id: number; at: number };

interface Stacks {
  done: readonly StoredCommand[];
  undone: readonly StoredCommand[];
}

const EMPTY: Stacks = { done: [], undone: [] };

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

/** 所有画布的历史：一份栈、一个互斥。栈不可变更新，订阅者按引用判断变化。 */
export class HistoryStore {
  private stacks = new Map<string, Stacks>();
  private busy = false;
  private listeners = new Set<() => void>();

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  get(scope: string): Stacks {
    return this.stacks.get(scope) ?? EMPTY;
  }

  private set(scope: string, next: Stacks): void {
    this.stacks.set(scope, next);
    for (const listener of this.listeners) listener();
  }

  push(scope: string, command: CanvasCommand, at: number): void {
    const current = this.get(scope);
    this.set(scope, {
      done: [...current.done, { ...command, id: nextEntryId++, at }].slice(-HISTORY_LIMIT),
      undone: [],
    });
  }

  /** 先执行再记账：命令执行失败（抛错）时栈不动，不会出现「标了已撤销、其实没撤」。 */
  private async stepBack(scope: string): Promise<boolean> {
    const { done } = this.get(scope);
    const command = done[done.length - 1];
    if (!command) return false;
    await command.undo();
    const current = this.get(scope);
    this.set(scope, {
      done: current.done.filter((entry) => entry.id !== command.id),
      undone: [command, ...current.undone.filter((entry) => entry.id !== command.id)],
    });
    return true;
  }

  private async stepForward(scope: string): Promise<boolean> {
    const command = this.get(scope).undone[0];
    if (!command) return false;
    await command.redo();
    const current = this.get(scope);
    this.set(scope, {
      done: [...current.done.filter((entry) => entry.id !== command.id), command],
      undone: current.undone.filter((entry) => entry.id !== command.id),
    });
    return true;
  }

  // 连续几步要按顺序等完（后端操作是异步的），期间再来的撤销 / 重做直接忽略——全局一把锁，跨挂载点也生效。
  private async exclusive(run: () => Promise<void>): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      await run();
    } finally {
      this.busy = false;
    }
  }

  undo(scope: string): Promise<void> {
    return this.exclusive(async () => void (await this.stepBack(scope)));
  }

  redo(scope: string): Promise<void> {
    return this.exclusive(async () => void (await this.stepForward(scope)));
  }

  undoTo(scope: string, id: number): Promise<void> {
    return this.exclusive(async () => {
      while (this.get(scope).done.some((entry) => entry.id === id)) {
        if (!(await this.stepBack(scope))) break;
      }
    });
  }

  redoTo(scope: string, id: number): Promise<void> {
    return this.exclusive(async () => {
      while (this.get(scope).undone.some((entry) => entry.id === id)) {
        if (!(await this.stepForward(scope))) break;
      }
    });
  }
}

export function createHistoryStore(): HistoryStore {
  return new HistoryStore();
}

/** 订阅某张画布的历史。不给 store 就用组件自己的一份（独立使用 / 测试）。 */
export function useCanvasHistory(scope = "default", now: () => number = Date.now, store?: HistoryStore): CanvasHistory {
  const [ownStore] = useState(createHistoryStore);
  const target = store ?? ownStore;
  const stacks = useSyncExternalStore(target.subscribe, () => target.get(scope));

  const push = useCallback((command: CanvasCommand) => target.push(scope, command, now()), [target, scope, now]);
  const undo = useCallback(() => target.undo(scope), [target, scope]);
  const redo = useCallback(() => target.redo(scope), [target, scope]);
  const undoTo = useCallback((id: number) => target.undoTo(scope, id), [target, scope]);
  const redoTo = useCallback((id: number) => target.redoTo(scope, id), [target, scope]);

  return useMemo(() => {
    const entries: HistoryEntry[] = [
      ...stacks.done.map((entry) => ({ id: entry.id, label: entry.label, at: entry.at, undone: false })),
      ...stacks.undone.map((entry) => ({ id: entry.id, label: entry.label, at: entry.at, undone: true })),
    ];
    return {
      push,
      undo,
      redo,
      undoTo,
      redoTo,
      canUndo: stacks.done.length > 0,
      canRedo: stacks.undone.length > 0,
      entries,
    };
  }, [stacks, push, undo, redo, undoTo, redoTo]);
}
