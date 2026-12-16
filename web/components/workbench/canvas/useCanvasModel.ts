/**
 * 画布模型：画布本（多张画布，各自的卡片位置 / 区域框 / 绑定 / 相机，本地持久化）、
 * 详情面板位置、每张画布自己的撤销历史、新卡闪烁。
 * 任务本身来自后端；这里只管「摆在哪」这一层视图状态，不改布局（layout）数据。
 */
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type Dispatch, type SetStateAction } from "react";
import type { TaskThread } from "@/types/workbench";
import { cardSize, placeMissing, prunePositions, type PanelRect, type Viewport, type XY } from "@/lib/workbench/canvasLayout";
import {
  activeSheet,
  addTasksToSheet,
  closeSheet,
  createSheet,
  loadBook,
  newId,
  rebindAfterMove,
  removeTasksFromSheet,
  renameSheet,
  replaceSheet,
  restoreSheet,
  saveBook,
  sheetThreads,
  type CanvasBook,
  type CanvasSheet,
  type SheetView,
  type SizeOf,
} from "@/lib/workbench/canvasBook";
import { createHistoryStore, useCanvasHistory, type CanvasHistory } from "./useCanvasHistory";

export type { CanvasCommand, CanvasHistory, HistoryEntry } from "./useCanvasHistory";
export { HISTORY_LIMIT, useCanvasHistory } from "./useCanvasHistory";

export const FLASH_MS = 1800;
const SAVE_DEBOUNCE_MS = 300;
/**
 * 换挂载点（首页 ↔ 右侧面板，见 workbenchDock.ts）时要跨实例保留的东西，放模块级：
 * - unsavedBook：最近一份还没成功写进 localStorage 的画布本。只有写成功才清掉——存储满 / 隐私模式下
 *   它就一直留在内存里，下一个实例接着用，改动不会因为换挂载点而丢。
 * - historyStore：每张画布的撤销历史。历史里的命令通过 liveSetBook 改「当前挂着的那个实例」，
 *   所以在首页做的操作到右侧面板里照样能撤销 / 重做。
 */
let unsavedBook: CanvasBook | null = null;
let historyStore = createHistoryStore();
let liveSetBook: Dispatch<SetStateAction<CanvasBook>> | null = null;

/** 测试用：清掉跨实例共享的内存状态。 */
export function resetCanvasModelSharedState(): void {
  unsavedBook = null;
  historyStore = createHistoryStore();
  liveSetBook = null;
}

export interface CanvasModel {
  book: CanvasBook;
  sheet: CanvasSheet;
  /** 当前画布上的任务 */
  threads: TaskThread[];
  positions: Record<string, XY>;
  sizeOf: SizeOf;
  /** 直接替换当前画布（拖动中的连续更新，不进历史） */
  setSheet: (next: CanvasSheet) => void;
  /** 当前画布从 before 变成 after，记一步可撤销的历史 */
  commitSheet: (before: CanvasSheet, after: CanvasSheet, label: string) => void;
  /** 在当前画布上做一步可撤销的改动 */
  editSheet: (label: string, mutate: (sheet: CanvasSheet) => CanvasSheet) => void;
  /** 直接替换位置（拖动中的连续更新，不进历史） */
  setPositions: (next: Record<string, XY>) => void;
  /** 替换位置并记一条可撤销的历史（整理） */
  commitPositions: (before: Record<string, XY>, after: Record<string, XY>, label: string) => void;
  /** 下一张出现的卡放在这里（右键「在这里新建」） */
  reserveSlot: (taskId: string, at: XY) => void;
  viewport: Viewport | null;
  setViewport: (viewport: Viewport) => void;
  setView: (view: SheetView) => void;
  panel: PanelRect | null;
  setPanel: (panel: PanelRect) => void;
  autoBind: boolean;
  setAutoBind: (value: boolean) => void;
  switchSheet: (id: string) => void;
  createSheet: (name: string, taskIds?: readonly string[]) => string;
  renameSheet: (id: string, name: string) => void;
  closeSheet: (id: string) => void;
  restoreSheet: (id: string) => void;
  /** 加到另一张画布（不切过去） */
  addToSheet: (sheetId: string, taskIds: readonly string[]) => void;
  /** 从当前画布移出（任务本身还在），可撤销 */
  removeFromSheet: (taskIds: readonly string[], label: string) => void;
  flashing: ReadonlySet<string>;
  flash: (taskId: string) => void;
  history: CanvasHistory;
}

/** 撤销只回滚画布内容（位置 / 区域 / 绑定 / 成员），相机和视图模式保持当前。 */
function restoreContent(current: CanvasSheet, snapshot: CanvasSheet): CanvasSheet {
  return {
    ...current,
    positions: snapshot.positions,
    zones: snapshot.zones,
    bindings: snapshot.bindings,
    taskIds: snapshot.taskIds,
  };
}

function sameKeys(a: Record<string, unknown>, b: Record<string, unknown>): boolean {
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => a[key] === b[key]);
}

export function useCanvasModel(allThreads: readonly TaskThread[], loaded: boolean): CanvasModel {
  const [book, setBook] = useState<CanvasBook>(() => unsavedBook ?? loadBook());
  const [flashing, setFlashing] = useState<ReadonlySet<string>>(() => new Set());
  const sheet = activeSheet(book);
  const history = useCanvasHistory(sheet.id, undefined, historyStore);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    liveSetBook = setBook;
    return () => {
      mounted.current = false;
      if (liveSetBook === setBook) liveSetBook = null;
    };
  }, []);
  const knownIds = useRef<Set<string> | null>(null);
  const flashTimers = useRef(new Map<string, ReturnType<typeof setTimeout>>());

  // 只随成员变化重算（拖动时 sheet 每帧都变）。
  const memberIds = sheet.taskIds;
  const threads = useMemo(() => sheetThreads({ taskIds: memberIds } as CanvasSheet, allThreads), [memberIds, allThreads]);
  const byId = useMemo(() => new Map(allThreads.map((thread) => [thread.id, thread])), [allThreads]);
  const sizeOf = useCallback<SizeOf>((taskId) => {
    const thread = byId.get(taskId);
    return thread ? cardSize(thread) : { width: 0, height: 0 };
  }, [byId]);
  const sizeRef = useRef(sizeOf);
  sizeRef.current = sizeOf;

  // 已卸载的实例（撤销历史里留下的命令）转给当前挂着的实例改。
  const updateSheet = useCallback((id: string, mutate: (current: CanvasSheet) => CanvasSheet) => {
    const target = mounted.current ? setBook : liveSetBook;
    target?.((current) => {
      const target = current.sheets.find((item) => item.id === id);
      if (!target) return current;
      const next = mutate(target);
      return next === target ? current : replaceSheet(current, next);
    });
  }, []);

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

  // 首次加载之后出现的新任务闪一下（docs/118 §7.8），按全部任务算，切画布不闪。
  useEffect(() => {
    if (!loaded) return;
    const liveIds = new Set(allThreads.map((thread) => thread.id));
    if (knownIds.current) {
      for (const id of liveIds) if (!knownIds.current.has(id)) flash(id);
    }
    knownIds.current = liveIds;
  }, [allThreads, loaded, flash]);

  // 当前画布上的新卡找位置（不动用户拖过的卡）；落进区域框且开着默认绑定就绑上。
  const sheetId = sheet.id;
  const autoBind = book.autoBind;
  useEffect(() => {
    if (!loaded) return;
    const liveIds = new Set(threads.map((thread) => thread.id));
    updateSheet(sheetId, (current) => {
      const pruned = prunePositions(current.positions, liveIds);
      const placed = placeMissing(threads, pruned);
      const added = Object.keys(placed).filter((id) => !current.positions[id]);
      const bindings: Record<string, string> = {};
      for (const [taskId, zoneId] of Object.entries(current.bindings)) if (placed[taskId]) bindings[taskId] = zoneId;
      if (sameKeys(placed, current.positions) && sameKeys(bindings, current.bindings)) return current;
      const next = { ...current, positions: placed, bindings };
      return added.length > 0 ? rebindAfterMove(next, added, autoBind, sizeRef.current) : next;
    });
  }, [threads, loaded, sheetId, autoBind, updateSheet]);

  // 视图状态防抖落盘。还没落盘的这份记在模块级，卸载时立刻落盘：工作台在首页与右侧面板之间换挂载点时
  // （见 workbenchDock.ts），新实例在同一次提交里先渲染、旧实例后卸载，读 unsavedBook 才不会丢掉最后 300ms 的改动。
  useEffect(() => {
    unsavedBook = book;
    const timer = setTimeout(() => {
      if (saveBook(book) && unsavedBook === book) unsavedBook = null;
    }, SAVE_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [book]);
  const bookRef = useRef(book);
  bookRef.current = book;
  useEffect(() => () => {
    const latest = bookRef.current;
    if (unsavedBook === latest && saveBook(latest)) unsavedBook = null;
  }, []);

  const setSheet = useCallback((next: CanvasSheet) => updateSheet(next.id, () => next), [updateSheet]);

  const commitSheet = useCallback(
    (before: CanvasSheet, after: CanvasSheet, label: string) => {
      updateSheet(after.id, (current) => restoreContent(current, after));
      history.push({
        label,
        undo: () => updateSheet(before.id, (current) => restoreContent(current, before)),
        redo: () => updateSheet(after.id, (current) => restoreContent(current, after)),
      });
    },
    [history, updateSheet],
  );

  const editSheet = useCallback(
    (label: string, mutate: (current: CanvasSheet) => CanvasSheet) => {
      const after = mutate(sheet);
      if (after !== sheet) commitSheet(sheet, after, label);
    },
    [sheet, commitSheet],
  );

  const setPositions = useCallback(
    (next: Record<string, XY>) => updateSheet(sheetId, (current) => ({ ...current, positions: next })),
    [sheetId, updateSheet],
  );

  const commitPositions = useCallback(
    (before: Record<string, XY>, after: Record<string, XY>, label: string) => {
      commitSheet({ ...sheet, positions: before }, { ...sheet, positions: after }, label);
    },
    [sheet, commitSheet],
  );

  const reserveSlot = useCallback(
    (taskId: string, at: XY) =>
      updateSheet(sheetId, (current) => rebindAfterMove({ ...current, positions: { ...current.positions, [taskId]: at } }, [taskId], autoBind, sizeRef.current)),
    [sheetId, autoBind, updateSheet],
  );

  const setViewport = useCallback(
    (viewport: Viewport) => updateSheet(sheetId, (current) => ({ ...current, viewport })),
    [sheetId, updateSheet],
  );

  const setView = useCallback(
    (view: SheetView) => updateSheet(sheetId, (current) => (current.view === view ? current : { ...current, view })),
    [sheetId, updateSheet],
  );

  const setPanel = useCallback((panel: PanelRect) => setBook((current) => ({ ...current, panel })), []);
  const setAutoBind = useCallback((value: boolean) => setBook((current) => ({ ...current, autoBind: value })), []);
  const switchSheet = useCallback(
    (id: string) => setBook((current) => (current.sheets.some((item) => item.id === id) ? { ...current, activeId: id } : current)),
    [],
  );

  const createSheetFn = useCallback((name: string, taskIds: readonly string[] = []) => {
    const id = newId("cv");
    setBook((current) => createSheet(current, name, taskIds, id));
    return id;
  }, []);

  const renameSheetFn = useCallback((id: string, name: string) => setBook((current) => renameSheet(current, id, name)), []);
  const closeSheetFn = useCallback((id: string) => setBook((current) => closeSheet(current, id)), []);
  const restoreSheetFn = useCallback((id: string) => setBook((current) => restoreSheet(current, id)), []);
  const addToSheet = useCallback(
    (targetId: string, taskIds: readonly string[]) => setBook((current) => addTasksToSheet(current, targetId, taskIds)),
    [],
  );
  const removeFromSheet = useCallback(
    (taskIds: readonly string[], label: string) => editSheet(label, (current) => removeTasksFromSheet(current, taskIds)),
    [editSheet],
  );

  return useMemo(
    () => ({
      book,
      sheet,
      threads,
      positions: sheet.positions,
      sizeOf,
      setSheet,
      commitSheet,
      editSheet,
      setPositions,
      commitPositions,
      reserveSlot,
      viewport: sheet.viewport,
      setViewport,
      setView,
      panel: book.panel,
      setPanel,
      autoBind: book.autoBind,
      setAutoBind,
      switchSheet,
      createSheet: createSheetFn,
      renameSheet: renameSheetFn,
      closeSheet: closeSheetFn,
      restoreSheet: restoreSheetFn,
      addToSheet,
      removeFromSheet,
      flashing,
      flash,
      history,
    }),
    [
      book, sheet, threads, sizeOf, setSheet, commitSheet, editSheet, setPositions, commitPositions, reserveSlot,
      setViewport, setView, setPanel, setAutoBind, switchSheet, createSheetFn, renameSheetFn, closeSheetFn,
      restoreSheetFn, addToSheet, removeFromSheet, flashing, flash, history,
    ],
  );
}
