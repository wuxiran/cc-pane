/**
 * 画布本（docs/118 §7.1「画布多标签」「绑定」）：多张画布，每张有自己的任务集合、卡片位置、
 * 手动区域框、绑定和相机。第一张「全部任务」固定、包含全部任务、不能关。
 *
 * 只是视图状态，存本地；任务本身来自后端，不改布局（layout）数据。思路借鉴 wb/try-neon 的
 * canvasState（zones / bindings / taskIds / autoBind），按本仓库的纯函数 + hook 结构重写。
 */
import {
  CANVAS_STORAGE_KEY,
  CARD_H,
  CARD_W,
  GAP_X,
  GAP_Y,
  ZONE_HEADER,
  ZONE_PAD,
  parseCanvas,
  type PanelRect,
  type Rect,
  type Viewport,
  type XY,
} from "./canvasLayout";

export const ALL_CANVAS_ID = "all";
export const CANVAS_BOOK_STORAGE_KEY = "cc-panes:workbench-canvases";
/** 回收站最多留几张关掉的画布。 */
export const CLOSED_CANVAS_LIMIT = 20;
export const MIN_ZONE_W = 200;
export const MIN_ZONE_H = 120;

export type SheetView = "canvas" | "timeline" | "switch";
export type ArrangeMode = "row" | "column" | "grid";

/** 手动区域框。和按工作空间自动画的区域并存。 */
export interface ManualZone extends Rect {
  id: string;
  name: string;
}

export interface CanvasSheet {
  id: string;
  /** 「全部任务」的名字走 i18n，存空串 */
  name: string;
  /** null = 全部任务 */
  taskIds: string[] | null;
  positions: Record<string, XY>;
  viewport: Viewport | null;
  zones: ManualZone[];
  /** 任务 id → 区域框 id */
  bindings: Record<string, string>;
  view: SheetView;
}

export interface CanvasBook {
  version: 2;
  activeId: string;
  sheets: CanvasSheet[];
  /** 关掉的画布（回收站），最近关的在前 */
  closed: CanvasSheet[];
  /** 默认绑定：卡片新建在区域里、或拖进区域，自动绑定 */
  autoBind: boolean;
  /** 自动整理：任务增删、卡片尺寸变了就重新整理（手动拖卡会关掉它） */
  autoTidy: boolean;
  /** 自动适应：卡片或窗口变化时自动铺满画布（手动缩放 / 拖动画布会关掉） */
  autoFit: boolean;
  zoneBy: "workspace" | "layout";
  panel: PanelRect | null;
}

export function newId(prefix: string): string {
  const random = globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`;
  return `${prefix}-${random.replace(/-/g, "").slice(0, 12)}`;
}

export function emptySheet(id: string, name: string, taskIds: string[] | null): CanvasSheet {
  return { id, name, taskIds, positions: {}, viewport: null, zones: [], bindings: {}, view: "canvas" };
}

export function emptyBook(): CanvasBook {
  return {
    version: 2,
    activeId: ALL_CANVAS_ID,
    sheets: [emptySheet(ALL_CANVAS_ID, "", null)],
    closed: [],
    autoBind: true,
    autoTidy: true,
    autoFit: false,
    zoneBy: "workspace",
    panel: null,
  };
}

// ---------------- 持久化 ----------------

function isNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isXY(value: unknown): value is XY {
  return Boolean(value) && isNumber((value as XY).x) && isNumber((value as XY).y);
}

function parseZone(value: unknown): ManualZone | null {
  const zone = value as Partial<ManualZone> | null;
  if (!zone || typeof zone.id !== "string") return null;
  if (!isNumber(zone.x) || !isNumber(zone.y) || !isNumber(zone.width) || !isNumber(zone.height)) return null;
  return {
    id: zone.id,
    name: typeof zone.name === "string" ? zone.name : "",
    x: zone.x,
    y: zone.y,
    width: Math.max(MIN_ZONE_W, zone.width),
    height: Math.max(MIN_ZONE_H, zone.height),
  };
}

function parseSheet(value: unknown): CanvasSheet | null {
  const sheet = value as Partial<CanvasSheet> | null;
  if (!sheet || typeof sheet.id !== "string" || !sheet.id) return null;
  const all = sheet.id === ALL_CANVAS_ID;
  const positions: Record<string, XY> = {};
  for (const [id, at] of Object.entries(sheet.positions ?? {})) if (isXY(at)) positions[id] = { x: at.x, y: at.y };
  const zones = (Array.isArray(sheet.zones) ? sheet.zones : []).map(parseZone).filter((zone): zone is ManualZone => zone !== null);
  const zoneIds = new Set(zones.map((zone) => zone.id));
  const bindings: Record<string, string> = {};
  for (const [taskId, zoneId] of Object.entries(sheet.bindings ?? {})) {
    if (typeof zoneId === "string" && zoneIds.has(zoneId)) bindings[taskId] = zoneId;
  }
  const viewport =
    sheet.viewport && isXY(sheet.viewport) && isNumber(sheet.viewport.zoom) && sheet.viewport.zoom > 0
      ? { x: sheet.viewport.x, y: sheet.viewport.y, zoom: sheet.viewport.zoom }
      : null;
  const view: SheetView = sheet.view === "timeline" || sheet.view === "switch" ? sheet.view : "canvas";
  return {
    id: sheet.id,
    name: all ? "" : typeof sheet.name === "string" ? sheet.name : "",
    taskIds: all ? null : Array.isArray(sheet.taskIds) ? sheet.taskIds.filter((id): id is string => typeof id === "string") : [],
    positions,
    viewport,
    zones,
    bindings,
    view,
  };
}

/** 解析存档；坏数据丢掉那一项，不整本作废。v1（单画布）存档迁进「全部任务」。 */
export function parseBook(raw: string | null, legacy: string | null = null): CanvasBook {
  const book = emptyBook();
  if (!raw) {
    if (legacy) {
      const old = parseCanvas(legacy);
      book.sheets[0] = { ...book.sheets[0], positions: old.positions, viewport: old.viewport };
      book.panel = old.panel;
    }
    return book;
  }
  try {
    const value = JSON.parse(raw) as Partial<CanvasBook>;
    const sheets = (Array.isArray(value.sheets) ? value.sheets : []).map(parseSheet).filter((sheet): sheet is CanvasSheet => sheet !== null);
    const all = sheets.find((sheet) => sheet.id === ALL_CANVAS_ID) ?? emptySheet(ALL_CANVAS_ID, "", null);
    const others = sheets.filter((sheet) => sheet.id !== ALL_CANVAS_ID);
    const closed = (Array.isArray(value.closed) ? value.closed : [])
      .map(parseSheet)
      .filter((sheet): sheet is CanvasSheet => sheet !== null && sheet.id !== ALL_CANVAS_ID)
      .slice(0, CLOSED_CANVAS_LIMIT);
    const ordered = [all, ...others];
    return {
      version: 2,
      activeId: ordered.some((sheet) => sheet.id === value.activeId) ? (value.activeId as string) : ALL_CANVAS_ID,
      sheets: ordered,
      closed,
      autoBind: value.autoBind !== false,
      autoTidy: value.autoTidy !== false,
      autoFit: value.autoFit === true,
      zoneBy: value.zoneBy === "layout" ? "layout" : "workspace",
      panel: parseCanvas(JSON.stringify({ panel: value.panel })).panel,
    };
  } catch {
    return book;
  }
}

export function loadBook(storage: Pick<Storage, "getItem"> = localStorage): CanvasBook {
  try {
    return parseBook(storage.getItem(CANVAS_BOOK_STORAGE_KEY), storage.getItem(CANVAS_STORAGE_KEY));
  } catch {
    return emptyBook();
  }
}

/** 落盘；返回是否写成功（存储满 / 隐私模式时为 false，调用方要把这份留在内存里）。 */
export function saveBook(book: CanvasBook, storage: Pick<Storage, "setItem"> = localStorage): boolean {
  try {
    storage.setItem(CANVAS_BOOK_STORAGE_KEY, JSON.stringify(book));
    return true;
  } catch {
    // 存储满 / 隐私模式：视图不持久化不影响功能
    return false;
  }
}

// ---------------- 画布（标签） ----------------

export function activeSheet(book: CanvasBook): CanvasSheet {
  return book.sheets.find((sheet) => sheet.id === book.activeId) ?? book.sheets[0];
}

export function sheetIncludes(sheet: CanvasSheet, taskId: string): boolean {
  return sheet.taskIds === null || sheet.taskIds.includes(taskId);
}

export function sheetThreads<T extends { id: string }>(sheet: CanvasSheet, threads: readonly T[]): T[] {
  if (sheet.taskIds === null) return threads.slice();
  const wanted = new Set(sheet.taskIds);
  return threads.filter((thread) => wanted.has(thread.id));
}

export function replaceSheet(book: CanvasBook, sheet: CanvasSheet): CanvasBook {
  return { ...book, sheets: book.sheets.map((item) => (item.id === sheet.id ? sheet : item)) };
}

export function createSheet(
  book: CanvasBook,
  name: string,
  taskIds: readonly string[] = [],
  id: string = newId("cv"),
): CanvasBook {
  const sheet = emptySheet(id, name.trim(), [...new Set(taskIds)]);
  return { ...book, sheets: [...book.sheets, sheet], activeId: sheet.id };
}

export function renameSheet(book: CanvasBook, id: string, name: string): CanvasBook {
  const trimmed = name.trim();
  if (id === ALL_CANVAS_ID || !trimmed) return book;
  return { ...book, sheets: book.sheets.map((sheet) => (sheet.id === id ? { ...sheet, name: trimmed } : sheet)) };
}

/** 关掉的画布进回收站；「全部任务」关不掉。 */
export function closeSheet(book: CanvasBook, id: string): CanvasBook {
  const sheet = book.sheets.find((item) => item.id === id);
  if (!sheet || id === ALL_CANVAS_ID) return book;
  const index = book.sheets.indexOf(sheet);
  const sheets = book.sheets.filter((item) => item.id !== id);
  const activeId = book.activeId === id ? (sheets[Math.max(0, index - 1)] ?? sheets[0]).id : book.activeId;
  return { ...book, sheets, activeId, closed: [sheet, ...book.closed].slice(0, CLOSED_CANVAS_LIMIT) };
}

export function restoreSheet(book: CanvasBook, id: string): CanvasBook {
  const sheet = book.closed.find((item) => item.id === id);
  if (!sheet) return book;
  return {
    ...book,
    sheets: [...book.sheets, sheet],
    closed: book.closed.filter((item) => item.id !== id),
    activeId: sheet.id,
  };
}

export function addTasksToSheet(book: CanvasBook, sheetId: string, taskIds: readonly string[]): CanvasBook {
  return {
    ...book,
    sheets: book.sheets.map((sheet) => {
      if (sheet.id !== sheetId || sheet.taskIds === null) return sheet;
      const merged = [...new Set([...sheet.taskIds, ...taskIds])];
      return merged.length === sheet.taskIds.length ? sheet : { ...sheet, taskIds: merged };
    }),
  };
}

/** 从这张画布移出（任务本身还在）。「全部任务」移不出。 */
export function removeTasksFromSheet(sheet: CanvasSheet, taskIds: readonly string[]): CanvasSheet {
  if (sheet.taskIds === null) return sheet;
  const drop = new Set(taskIds);
  const positions = { ...sheet.positions };
  const bindings = { ...sheet.bindings };
  for (const id of drop) {
    delete positions[id];
    delete bindings[id];
  }
  return { ...sheet, taskIds: sheet.taskIds.filter((id) => !drop.has(id)), positions, bindings };
}

// ---------------- 区域框与绑定 ----------------

function area(rect: Rect): number {
  return rect.width * rect.height;
}

function contains(rect: Rect, point: XY): boolean {
  return point.x >= rect.x && point.x <= rect.x + rect.width && point.y >= rect.y && point.y <= rect.y + rect.height;
}

function containsRect(outer: Rect, inner: Rect): boolean {
  return (
    inner.x >= outer.x &&
    inner.y >= outer.y &&
    inner.x + inner.width <= outer.x + outer.width &&
    inner.y + inner.height <= outer.y + outer.height
  );
}

/** 点落在哪个区域框里：嵌套时取最内层（面积最小的那个）。 */
export function zoneAt(zones: readonly ManualZone[], point: XY): ManualZone | null {
  let best: ManualZone | null = null;
  for (const zone of zones) {
    if (!contains(zone, point)) continue;
    if (!best || area(zone) < area(best)) best = zone;
  }
  return best;
}

export type SizeOf = (taskId: string) => { width: number; height: number };

const DEFAULT_SIZE: SizeOf = () => ({ width: CARD_W, height: CARD_H });

function centerOf(at: XY, size: { width: number; height: number }): XY {
  return { x: at.x + size.width / 2, y: at.y + size.height / 2 };
}

/**
 * 卡片挪过之后重新判断绑定（docs/118「放下后逐张判断」）：进了区域且开着默认绑定 → 绑到最内层；
 * 绑定的卡被拖出原区域 → 解绑。
 */
export function rebindAfterMove(
  sheet: CanvasSheet,
  movedIds: readonly string[],
  autoBind: boolean,
  sizeOf: SizeOf = DEFAULT_SIZE,
): CanvasSheet {
  let bindings = sheet.bindings;
  for (const id of movedIds) {
    const at = sheet.positions[id];
    if (!at) continue;
    const hit = zoneAt(sheet.zones, centerOf(at, sizeOf(id)));
    const bound = bindings[id];
    if (autoBind && hit) {
      if (bound !== hit.id) bindings = { ...bindings, [id]: hit.id };
    } else if (bound) {
      const zone = sheet.zones.find((item) => item.id === bound);
      if (!zone || !contains(zone, centerOf(at, sizeOf(id)))) {
        bindings = { ...bindings };
        delete bindings[id];
      }
    }
  }
  return bindings === sheet.bindings ? sheet : { ...sheet, bindings };
}

export function boundTasks(sheet: CanvasSheet, zoneId: string): string[] {
  return Object.entries(sheet.bindings)
    .filter(([, bound]) => bound === zoneId)
    .map(([taskId]) => taskId);
}

/** 嵌在这个区域框里的其它区域框（拖外框时一起走）。 */
export function nestedZones(sheet: CanvasSheet, zoneId: string): string[] {
  const outer = sheet.zones.find((zone) => zone.id === zoneId);
  if (!outer) return [];
  return sheet.zones.filter((zone) => zone.id !== zoneId && containsRect(outer, zone)).map((zone) => zone.id);
}

/**
 * 拖区域框标题：框、绑定的卡、嵌套的框和它们绑定的卡一起平移。
 * `base` 是拖动开始时的画布，`delta` 是累计位移，避免连续拖动时误差累积。
 */
export function moveZone(base: CanvasSheet, zoneId: string, delta: XY): CanvasSheet {
  const zoneIds = new Set([zoneId, ...nestedZones(base, zoneId)]);
  const taskIds = new Set<string>();
  for (const id of zoneIds) for (const taskId of boundTasks(base, id)) taskIds.add(taskId);
  const positions = { ...base.positions };
  for (const id of taskIds) {
    const at = base.positions[id];
    if (at) positions[id] = { x: at.x + delta.x, y: at.y + delta.y };
  }
  const zones = base.zones.map((zone) => (zoneIds.has(zone.id) ? { ...zone, x: zone.x + delta.x, y: zone.y + delta.y } : zone));
  return { ...base, positions, zones };
}

export function resizeZone(sheet: CanvasSheet, zoneId: string, rect: Rect): CanvasSheet {
  return {
    ...sheet,
    zones: sheet.zones.map((zone) =>
      zone.id === zoneId
        ? { ...zone, x: rect.x, y: rect.y, width: Math.max(MIN_ZONE_W, rect.width), height: Math.max(MIN_ZONE_H, rect.height) }
        : zone,
    ),
  };
}

export function addZone(sheet: CanvasSheet, rect: Rect, name: string): { sheet: CanvasSheet; zoneId: string } {
  const zone: ManualZone = {
    id: newId("zone"),
    name,
    x: Math.round(rect.x),
    y: Math.round(rect.y),
    width: Math.max(MIN_ZONE_W, Math.round(rect.width)),
    height: Math.max(MIN_ZONE_H, Math.round(rect.height)),
  };
  return { sheet: { ...sheet, zones: [...sheet.zones, zone] }, zoneId: zone.id };
}

export function renameZone(sheet: CanvasSheet, zoneId: string, name: string): CanvasSheet {
  const trimmed = name.trim();
  if (!trimmed) return sheet;
  return { ...sheet, zones: sheet.zones.map((zone) => (zone.id === zoneId ? { ...zone, name: trimmed } : zone)) };
}

/** 删掉区域框：卡留在原地，绑定解除。 */
export function removeZone(sheet: CanvasSheet, zoneId: string): CanvasSheet {
  const bindings: Record<string, string> = {};
  for (const [taskId, bound] of Object.entries(sheet.bindings)) if (bound !== zoneId) bindings[taskId] = bound;
  return { ...sheet, zones: sheet.zones.filter((zone) => zone.id !== zoneId), bindings };
}

export function bindTasks(sheet: CanvasSheet, taskIds: readonly string[], zoneId: string): CanvasSheet {
  if (!sheet.zones.some((zone) => zone.id === zoneId)) return sheet;
  const bindings = { ...sheet.bindings };
  for (const id of taskIds) bindings[id] = zoneId;
  return { ...sheet, bindings };
}

export function unbindTasks(sheet: CanvasSheet, taskIds: readonly string[]): CanvasSheet {
  const bindings = { ...sheet.bindings };
  for (const id of taskIds) delete bindings[id];
  return { ...sheet, bindings };
}

/** 区域框里（按卡片中心判断）的所有卡。 */
export function tasksInsideZone(sheet: CanvasSheet, zoneId: string, sizeOf: SizeOf = DEFAULT_SIZE): string[] {
  const zone = sheet.zones.find((item) => item.id === zoneId);
  if (!zone) return [];
  return Object.entries(sheet.positions)
    .filter(([id, at]) => zoneAt(sheet.zones, centerOf(at, sizeOf(id)))?.id === zoneId)
    .map(([id]) => id);
}

/** 选中的卡的外包矩形（含区域框的标题栏与边距）。 */
export function boundsOf(sheet: CanvasSheet, taskIds: readonly string[], sizeOf: SizeOf = DEFAULT_SIZE): Rect | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const id of taskIds) {
    const at = sheet.positions[id];
    if (!at) continue;
    const size = sizeOf(id);
    minX = Math.min(minX, at.x);
    minY = Math.min(minY, at.y);
    maxX = Math.max(maxX, at.x + size.width);
    maxY = Math.max(maxY, at.y + size.height);
  }
  if (!Number.isFinite(minX)) return null;
  return {
    x: minX - ZONE_PAD,
    y: minY - ZONE_PAD - ZONE_HEADER,
    width: maxX - minX + ZONE_PAD * 2,
    height: maxY - minY + ZONE_PAD * 2 + ZONE_HEADER,
  };
}

/** 绑定成组（⌘G）：新建一个刚好包住选中卡片的区域框，并把它们绑进去。 */
export function groupTasks(
  sheet: CanvasSheet,
  taskIds: readonly string[],
  name: string,
  sizeOf: SizeOf = DEFAULT_SIZE,
): { sheet: CanvasSheet; zoneId: string } | null {
  const rect = boundsOf(sheet, taskIds, sizeOf);
  if (!rect) return null;
  const added = addZone(sheet, rect, name);
  return { sheet: bindTasks(added.sheet, taskIds, added.zoneId), zoneId: added.zoneId };
}

/** 选中的卡是否全在同一个组里；是就返回那个区域框 id（「解散组」用）。 */
export function commonZone(sheet: CanvasSheet, taskIds: readonly string[]): string | null {
  if (taskIds.length === 0) return null;
  const first = sheet.bindings[taskIds[0]];
  if (!first) return null;
  return taskIds.every((id) => sheet.bindings[id] === first) ? first : null;
}

/** 排成行 / 列 / 网格：从选区左上角开始，按原来的先后顺序排。 */
export function arrange(
  positions: Readonly<Record<string, XY>>,
  taskIds: readonly string[],
  mode: ArrangeMode,
  sizeOf: SizeOf = DEFAULT_SIZE,
): Record<string, XY> {
  const items = taskIds
    .filter((id) => positions[id])
    .map((id) => ({ id, at: positions[id], size: sizeOf(id) }))
    .sort((a, b) => (mode === "column" ? a.at.y - b.at.y || a.at.x - b.at.x : a.at.x - b.at.x || a.at.y - b.at.y));
  if (items.length === 0) return { ...positions };
  const originX = Math.min(...items.map((item) => item.at.x));
  const originY = Math.min(...items.map((item) => item.at.y));
  const columns = mode === "row" ? items.length : mode === "column" ? 1 : Math.ceil(Math.sqrt(items.length));
  const cellW = Math.max(...items.map((item) => item.size.width)) + GAP_X;
  const cellH = Math.max(...items.map((item) => item.size.height)) + GAP_Y;
  const out = { ...positions };
  items.forEach((item, index) => {
    out[item.id] = { x: originX + (index % columns) * cellW, y: originY + Math.floor(index / columns) * cellH };
  });
  return out;
}

