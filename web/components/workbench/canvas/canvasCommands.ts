/**
 * MCP `canvas_get` / `canvas_edit` 的前端执行器（后端经 `orchestrator-canvas-command` 往返过来）。
 *
 * 画布状态只在前端的共享画布本（canvasStore）里，所以命令直接改那一份：工作台没挂着也照常生效，
 * 挂着的画布订阅同一份数据，立即重绘。改法与界面上的操作同一套纯函数（canvasBook / canvasTidy /
 * canvasLayout），不进撤销历史。回包是执行后的画布摘要，或 `{ ok: false, error }`。
 */
// 装上「按布局分区」的解析器：MCP 整理画布时与界面同一种分区
import "./layoutZoning";
import {
  ALL_CANVAS_ID,
  activeSheet,
  addTasksToSheet,
  bindTasks,
  createSheet,
  groupTasks,
  rebindAfterMove,
  removeTasksFromSheet,
  sheetThreads,
  unbindTasks,
  type CanvasBook,
  type CanvasSheet,
  type SizeOf,
} from "@/lib/workbench/canvasBook";
import { cardSize, placeMissing } from "@/lib/workbench/canvasLayout";
import { tidySheet } from "@/lib/workbench/canvasTidy";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskThread } from "@/types/workbench";
import { getCanvasBook, setCanvasBook, updateCanvasSheet } from "./canvasStore";

export interface CanvasCardMove {
  taskId: string;
  x: number;
  y: number;
}

export type CanvasCommand =
  | { op: "get"; sheetId?: string | null }
  | { op: "switch_sheet"; sheetId: string }
  | { op: "create_sheet"; name: string; taskIds?: string[] }
  | { op: "add_tasks" | "remove_tasks"; sheetId?: string | null; taskIds: string[] }
  | { op: "move_cards"; moves: CanvasCardMove[] }
  | { op: "tidy" }
  | { op: "set_auto_tidy"; value: boolean }
  | { op: "create_zone"; name: string; taskIds: string[] }
  | { op: "bind"; zoneId: string; taskIds: string[] }
  | { op: "unbind"; taskIds: string[] }
  | { op: "focus"; taskId: string };

export interface CanvasCommandEnv {
  /** 画布上能出现的任务（未归档）。默认读工作台 store，没加载过就先拉一次。 */
  threads: () => Promise<readonly TaskThread[]>;
  /** 让画布飞到这张卡并打开详情；工作台没挂着时请求会留到挂上再执行。 */
  focus: (taskId: string) => void;
}

export type CanvasReply = { ok: true; [key: string]: unknown } | { ok: false; error: string };

const ALL_SHEET_NAME = "All tasks";

class CommandError extends Error {}

async function defaultThreads(): Promise<readonly TaskThread[]> {
  const store = useWorkbenchStore.getState();
  if (!store.loaded) await store.load();
  return useWorkbenchStore.getState().threads.filter((thread) => thread.state !== "archived");
}

function defaultFocus(taskId: string): void {
  // 懒加载：workbenchActions 依赖面板 / 终端等 store，只在真要聚焦时才拉进来。
  void import("../workbenchActions").then((actions) => actions.openWorkbench(taskId));
}

const DEFAULT_ENV: CanvasCommandEnv = { threads: defaultThreads, focus: defaultFocus };

function findSheet(book: CanvasBook, sheetId: string | null | undefined): CanvasSheet {
  if (!sheetId) return activeSheet(book);
  const sheet = book.sheets.find((item) => item.id === sheetId);
  if (!sheet) {
    const known = book.sheets.map((item) => item.id).join(", ");
    throw new CommandError(`unknown sheet: ${sheetId} (sheets: ${known})`);
  }
  return sheet;
}

function requireKnown(taskIds: readonly string[], known: ReadonlySet<string>, where: string): void {
  const unknown = taskIds.filter((id) => !known.has(id));
  if (unknown.length > 0) throw new CommandError(`${where}: ${unknown.join(", ")}`);
}

function requireEditable(sheet: CanvasSheet): string[] {
  if (sheet.taskIds === null) {
    throw new CommandError("the All tasks sheet always holds every task; it cannot be added to or removed from");
  }
  return sheet.taskIds;
}

function sizeOfThreads(threads: readonly TaskThread[]): SizeOf {
  const byId = new Map(threads.map((thread) => [thread.id, thread]));
  return (taskId) => {
    const thread = byId.get(taskId);
    return thread ? cardSize(thread) : { width: 0, height: 0 };
  };
}

/** 给还没位置的卡找位置（与画布挂载时的落位同一个函数），已有位置的不动。 */
function placeOnSheet(sheet: CanvasSheet, threads: readonly TaskThread[]): CanvasSheet {
  const onSheet = sheetThreads(sheet, threads);
  if (onSheet.every((thread) => sheet.positions[thread.id])) return sheet;
  return { ...sheet, positions: placeMissing(onSheet, sheet.positions) };
}

function placeSheet(sheetId: string, threads: readonly TaskThread[]): void {
  updateCanvasSheet(sheetId, (current) => placeOnSheet(current, threads));
}

function sheetName(sheet: CanvasSheet): string {
  return sheet.id === ALL_CANVAS_ID ? ALL_SHEET_NAME : sheet.name;
}

/** 画布摘要：所有画布标签 + 指定（默认当前）画布上的卡片、区域框。 */
export function summarizeCanvas(book: CanvasBook, threads: readonly TaskThread[], sheetId?: string | null): CanvasReply {
  const sheet = findSheet(book, sheetId);
  const onSheet = sheetThreads(sheet, threads);
  const live = new Set(threads.map((thread) => thread.id));
  return {
    ok: true,
    activeSheetId: book.activeId,
    autoTidy: book.autoTidy,
    autoBind: book.autoBind,
    sheets: book.sheets.map((item) => ({
      id: item.id,
      name: sheetName(item),
      allTasks: item.taskIds === null,
      taskCount: sheetThreads(item, threads).length,
      active: item.id === book.activeId,
    })),
    sheet: {
      id: sheet.id,
      name: sheetName(sheet),
      allTasks: sheet.taskIds === null,
      view: sheet.view,
      cards: onSheet.map((thread) => {
        const at = sheet.positions[thread.id];
        return {
          taskId: thread.id,
          title: thread.title,
          state: thread.state,
          workspace: thread.project.workspace,
          project: thread.project.path,
          x: at ? Math.round(at.x) : null,
          y: at ? Math.round(at.y) : null,
          zoneId: sheet.bindings[thread.id] ?? null,
          schedules: thread.schedules.map((schedule) => ({
            id: schedule.id,
            summary: schedule.summary,
            enabled: schedule.enabled,
            nextRunAt: schedule.nextRunAt,
          })),
        };
      }),
      zones: sheet.zones.map((zone) => ({
        id: zone.id,
        name: zone.name,
        x: Math.round(zone.x),
        y: Math.round(zone.y),
        width: Math.round(zone.width),
        height: Math.round(zone.height),
        taskIds: Object.keys(sheet.bindings).filter((id) => sheet.bindings[id] === zone.id),
      })),
      // 画布记着、但任务表里没有（已归档 / 已删除）的任务
      missingTaskIds: (sheet.taskIds ?? []).filter((id) => !live.has(id)),
    },
  };
}

async function apply(command: CanvasCommand, env: CanvasCommandEnv): Promise<CanvasReply> {
  const threads = await env.threads();
  const known = new Set(threads.map((thread) => thread.id));
  const sizeOf = sizeOfThreads(threads);
  const book = getCanvasBook();

  switch (command.op) {
    case "get":
      return summarizeCanvas(book, threads, command.sheetId);

    case "switch_sheet": {
      const sheet = findSheet(book, command.sheetId);
      setCanvasBook((current) => (current.activeId === sheet.id ? current : { ...current, activeId: sheet.id }));
      placeSheet(sheet.id, threads);
      break;
    }

    case "create_sheet": {
      const taskIds = command.taskIds ?? [];
      requireKnown(taskIds, known, "unknown or archived task");
      setCanvasBook((current) => createSheet(current, command.name, taskIds));
      placeSheet(getCanvasBook().activeId, threads);
      break;
    }

    case "add_tasks": {
      const sheet = findSheet(book, command.sheetId);
      requireEditable(sheet);
      requireKnown(command.taskIds, known, "unknown or archived task");
      setCanvasBook((current) => addTasksToSheet(current, sheet.id, command.taskIds));
      placeSheet(sheet.id, threads);
      return summarizeCanvas(getCanvasBook(), threads, sheet.id);
    }

    case "remove_tasks": {
      const sheet = findSheet(book, command.sheetId);
      requireKnown(command.taskIds, new Set(requireEditable(sheet)), "task not on this sheet");
      updateCanvasSheet(sheet.id, (current) => removeTasksFromSheet(current, command.taskIds));
      return summarizeCanvas(getCanvasBook(), threads, sheet.id);
    }

    case "move_cards": {
      const sheet = activeSheet(book);
      const onSheet = new Set(sheetThreads(sheet, threads).map((thread) => thread.id));
      const ids = command.moves.map((move) => move.taskId);
      requireKnown(ids, onSheet, "task not on the current sheet");
      updateCanvasSheet(sheet.id, (current) => {
        const positions = { ...current.positions };
        for (const move of command.moves) positions[move.taskId] = { x: move.x, y: move.y };
        return rebindAfterMove({ ...current, positions }, ids, book.autoBind, sizeOf);
      });
      // 和手动拖卡一样：想自己摆就关掉自动整理，否则下一次任务变化会把卡拽回去。
      setCanvasBook((current) => (current.autoTidy ? { ...current, autoTidy: false } : current));
      break;
    }

    case "tidy": {
      const sheet = activeSheet(book);
      updateCanvasSheet(sheet.id, (current) => tidySheet(current, sheetThreads(current, threads)));
      break;
    }

    case "set_auto_tidy": {
      setCanvasBook((current) => (current.autoTidy === command.value ? current : { ...current, autoTidy: command.value }));
      // 与工具栏开关一致：打开时立即整理一次。
      if (command.value) {
        const sheet = activeSheet(getCanvasBook());
        updateCanvasSheet(sheet.id, (current) => tidySheet(current, sheetThreads(current, threads)));
      }
      break;
    }

    case "create_zone": {
      const sheet = activeSheet(book);
      const onSheet = new Set(sheetThreads(sheet, threads).map((thread) => thread.id));
      requireKnown(command.taskIds, onSheet, "task not on the current sheet");
      const placed = placeOnSheet(sheet, threads);
      const grouped = groupTasks(placed, command.taskIds, command.name.trim(), sizeOf);
      if (!grouped) throw new CommandError("these cards have no position yet");
      updateCanvasSheet(sheet.id, () => grouped.sheet);
      const reply = summarizeCanvas(getCanvasBook(), threads);
      return { ...reply, zoneId: grouped.zoneId } as CanvasReply;
    }

    case "bind": {
      const sheet = activeSheet(book);
      if (!sheet.zones.some((zone) => zone.id === command.zoneId)) {
        throw new CommandError(`unknown zone on the current sheet: ${command.zoneId}`);
      }
      const onSheet = new Set(sheetThreads(sheet, threads).map((thread) => thread.id));
      requireKnown(command.taskIds, onSheet, "task not on the current sheet");
      updateCanvasSheet(sheet.id, (current) => bindTasks(current, command.taskIds, command.zoneId));
      break;
    }

    case "unbind": {
      const sheet = activeSheet(book);
      requireKnown(command.taskIds, new Set(Object.keys(sheet.bindings)), "task not bound to a zone");
      updateCanvasSheet(sheet.id, (current) => unbindTasks(current, command.taskIds));
      break;
    }

    case "focus": {
      requireKnown([command.taskId], known, "unknown or archived task");
      env.focus(command.taskId);
      const reply = summarizeCanvas(getCanvasBook(), threads);
      return {
        ...reply,
        focused: command.taskId,
        note: "focus requested; the workbench is opened first if it is hidden",
      } as CanvasReply;
    }

    default: {
      const op = (command as { op?: unknown }).op;
      throw new CommandError(`unknown op: ${String(op)}`);
    }
  }
  return summarizeCanvas(getCanvasBook(), threads);
}

export async function runCanvasCommand(command: CanvasCommand, env: CanvasCommandEnv = DEFAULT_ENV): Promise<CanvasReply> {
  try {
    return await apply(command, env);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { ok: false, error: message };
  }
}
