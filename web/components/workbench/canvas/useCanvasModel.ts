/**
 * 画布模型：画布本（多张画布，各自的卡片位置 / 区域框 / 绑定 / 相机，本地持久化）、
 * 详情面板位置、每张画布自己的撤销历史、新卡闪烁。
 * 任务本身来自后端；这里只管「摆在哪」这一层视图状态，不改布局（layout）数据。
 * 画布本和历史放在模块级的 canvasStore 里（只有一份），这个 hook 只订阅、只发命令。
 */
import type { ZoneBy } from "@/lib/workbench/zoning";
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { TaskThread } from "@/types/workbench";
import { cardSize, placeMissing, prunePositions, type PanelRect, type Viewport, type XY } from "@/lib/workbench/canvasLayout";
import {
  activeSheet,
  addTasksToSheet,
  closeSheet,
  createSheet,
  newId,
  rebindAfterMove,
  removeTasksFromSheet,
  renameSheet,
  restoreSheet,
  sheetThreads,
  type CanvasBook,
  type CanvasSheet,
  type SheetView,
  type SizeOf,
} from "@/lib/workbench/canvasBook";
import {
  applySheetDelta,
  getCanvasBook,
  resetCanvasStore,
  setCanvasBook,
  subscribeCanvasBook,
  updateCanvasSheet,
} from "./canvasStore";

export const FLASH_MS = 1800;
/** 测试用：清掉模块级共享的画布本与历史。 */
export function resetCanvasModelSharedState(): void {
  resetCanvasStore();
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
  commitSheet: (before: CanvasSheet, after: CanvasSheet) => void;
  /** 在当前画布上做一步可撤销的改动 */
  editSheet: (mutate: (sheet: CanvasSheet) => CanvasSheet) => void;
  /** 直接替换位置（拖动中的连续更新，不进历史） */
  setPositions: (next: Record<string, XY>) => void;
  /** 替换位置并记一条可撤销的历史（整理） */
  commitPositions: (before: Record<string, XY>, after: Record<string, XY>) => void;
  /** 下一张出现的卡放在这里（右键「在这里新建」） */
  reserveSlot: (taskId: string, at: XY) => void;
  viewport: Viewport | null;
  setViewport: (viewport: Viewport) => void;
  setView: (view: SheetView) => void;
  panel: PanelRect | null;
  setPanel: (panel: PanelRect) => void;
  autoBind: boolean;
  setAutoBind: (value: boolean) => void;
  autoTidy: boolean;
  setAutoTidy: (value: boolean) => void;
  autoFit: boolean;
  setAutoFit: (value: boolean) => void;
  /** 自动分区按工作空间还是按布局 */
  zoneBy: ZoneBy;
  setZoneBy: (value: ZoneBy) => void;
  /** 改当前画布但不进历史（自动整理用：它是跟着任务变化走的，不该占撤销步） */
  adjustSheet: (mutate: (sheet: CanvasSheet) => CanvasSheet) => void;
  switchSheet: (id: string) => void;
  createSheet: (name: string, taskIds?: readonly string[]) => string;
  renameSheet: (id: string, name: string) => void;
  closeSheet: (id: string) => void;
  restoreSheet: (id: string) => void;
  /** 加到另一张画布（不切过去） */
  addToSheet: (sheetId: string, taskIds: readonly string[]) => void;
  /** 从当前画布移出（任务本身还在），可撤销 */
  removeFromSheet: (taskIds: readonly string[]) => void;
  flashing: ReadonlySet<string>;
  flash: (taskId: string) => void;
}

function sameKeys(a: Record<string, unknown>, b: Record<string, unknown>): boolean {
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => a[key] === b[key]);
}

export function useCanvasModel(allThreads: readonly TaskThread[], loaded: boolean): CanvasModel {
  const book = useSyncExternalStore(subscribeCanvasBook, getCanvasBook);
  const setBook = setCanvasBook;
  const [flashing, setFlashing] = useState<ReadonlySet<string>>(() => new Set());
  const sheet = activeSheet(book);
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

  const updateSheet = updateCanvasSheet;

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

  const setSheet = useCallback((next: CanvasSheet) => updateSheet(next.id, () => next), [updateSheet]);

  const commitSheet = useCallback(
    (before: CanvasSheet, after: CanvasSheet) => {
      // 只把这一步动过的部分（局部补丁）套到最新一份上，不会把期间别处的改动（新加的卡等）抹掉。
      updateSheet(after.id, (current) => applySheetDelta(current, before, after));
    },
    [updateSheet],
  );

  const editSheet = useCallback(
    (mutate: (current: CanvasSheet) => CanvasSheet) => {
      // 读共享画布本里的最新一份，不用渲染时的闭包（异步回调里也不会拿到旧的）。
      const current = getCanvasBook().sheets.find((item) => item.id === sheetId) ?? sheet;
      const after = mutate(current);
      if (after !== current) commitSheet(current, after);
    },
    [sheet, sheetId, commitSheet],
  );

  const setPositions = useCallback(
    (next: Record<string, XY>) => updateSheet(sheetId, (current) => ({ ...current, positions: next })),
    [sheetId, updateSheet],
  );

  const commitPositions = useCallback(
    (before: Record<string, XY>, after: Record<string, XY>) => {
      commitSheet({ ...sheet, positions: before }, { ...sheet, positions: after });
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
  const setAutoTidy = useCallback((value: boolean) => setBook((current) => ({ ...current, autoTidy: value })), []);
  const setAutoFit = useCallback(
    (value: boolean) => setBook((current) => (current.autoFit === value ? current : { ...current, autoFit: value })),
    [],
  );
  const setZoneBy = useCallback((value: ZoneBy) => setBook((current) => ({ ...current, zoneBy: value })), []);
  const adjustSheet = useCallback(
    (mutate: (current: CanvasSheet) => CanvasSheet) => updateSheet(sheetId, mutate),
    [sheetId, updateSheet],
  );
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
    (taskIds: readonly string[]) => editSheet((current) => removeTasksFromSheet(current, taskIds)),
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
      autoTidy: book.autoTidy,
      setAutoTidy,
      autoFit: book.autoFit,
      setAutoFit,
      zoneBy: book.zoneBy,
      setZoneBy,
      adjustSheet,
      switchSheet,
      createSheet: createSheetFn,
      renameSheet: renameSheetFn,
      closeSheet: closeSheetFn,
      restoreSheet: restoreSheetFn,
      addToSheet,
      removeFromSheet,
      flashing,
      flash,
    }),
    [
      book, sheet, threads, sizeOf, setSheet, commitSheet, editSheet, setPositions, commitPositions, reserveSlot,
      setViewport, setView, setPanel, setAutoBind, setAutoTidy, setAutoFit, setZoneBy, adjustSheet, switchSheet, createSheetFn, renameSheetFn, closeSheetFn,
      restoreSheetFn, addToSheet, removeFromSheet, flashing, flash,
    ],
  );
}
