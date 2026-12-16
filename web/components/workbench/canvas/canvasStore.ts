/**
 * 工作台画布的共享状态：画布本（CanvasBook）+ 撤销历史，各只有一份，放模块级。
 *
 * 工作台可以挂在首页，也可以挂在右侧面板（workbenchDock.ts 保证同一时刻只挂一份），
 * 但状态不跟着组件走：组件只订阅。撤销 / 重做直接改这里的画布本，进行中的异步操作、
 * 晚到的历史条目在换挂载点、甚至谁都没挂着的时候都照常生效。
 *
 * 落盘：变化后防抖写 localStorage；写失败（存储满 / 隐私模式）就保持「脏」，内存里的
 * 这份照常用，下次变化或页面隐藏时再试——改动绝不因为写不进去而丢。
 */
import { loadBook, replaceSheet, saveBook, type CanvasBook, type CanvasSheet, type ManualZone } from "@/lib/workbench/canvasBook";
import type { XY } from "@/lib/workbench/canvasLayout";
import { createHistoryStore, type HistoryStore } from "./useCanvasHistory";

const SAVE_DEBOUNCE_MS = 300;

let book: CanvasBook | null = null;
let dirty = false;
let saveTimer: ReturnType<typeof setTimeout> | null = null;
const listeners = new Set<() => void>();
let history: HistoryStore = createHistoryStore();

export function getCanvasBook(): CanvasBook {
  if (!book) book = loadBook();
  return book;
}

export function subscribeCanvasBook(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** 写盘；成功才清脏标记。 */
export function flushCanvasBook(): void {
  if (saveTimer) {
    clearTimeout(saveTimer);
    saveTimer = null;
  }
  if (!dirty || !book) return;
  if (saveBook(book)) dirty = false;
}

export function setCanvasBook(update: (current: CanvasBook) => CanvasBook): void {
  const current = getCanvasBook();
  const next = update(current);
  if (next === current) return;
  book = next;
  dirty = true;
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(flushCanvasBook, SAVE_DEBOUNCE_MS);
  for (const listener of listeners) listener();
}

export function updateCanvasSheet(id: string, mutate: (current: CanvasSheet) => CanvasSheet): void {
  setCanvasBook((current) => {
    const target = current.sheets.find((item) => item.id === id);
    if (!target) return current;
    const next = mutate(target);
    return next === target ? current : replaceSheet(current, next);
  });
}

export function canvasHistory(): HistoryStore {
  return history;
}

/** 测试用：丢掉内存里的画布本和历史（下次读重新从 localStorage 载入）。 */
export function resetCanvasStore(): void {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = null;
  book = null;
  dirty = false;
  history = createHistoryStore();
}

if (typeof window !== "undefined") {
  window.addEventListener("pagehide", flushCanvasBook);
}

// ---------------- 局部补丁：历史条目只记自己动过的部分 ----------------

function same(a: unknown, b: unknown): boolean {
  return a === b || JSON.stringify(a) === JSON.stringify(b);
}

function patchRecord<T>(current: Record<string, T>, from: Record<string, T>, to: Record<string, T>): Record<string, T> {
  let out: Record<string, T> | null = null;
  for (const key of new Set([...Object.keys(from), ...Object.keys(to)])) {
    if (same(from[key], to[key])) continue;
    out ??= { ...current };
    if (key in to) out[key] = to[key];
    else delete out[key];
  }
  return out ?? current;
}

function patchZones(current: ManualZone[], from: ManualZone[], to: ManualZone[]): ManualZone[] {
  const fromById = new Map(from.map((zone) => [zone.id, zone]));
  const toById = new Map(to.map((zone) => [zone.id, zone]));
  let changed = false;
  const out: ManualZone[] = [];
  for (const zone of current) {
    const inFrom = fromById.get(zone.id);
    const inTo = toById.get(zone.id);
    if (same(inFrom, inTo)) {
      out.push(zone);
    } else if (inTo) {
      out.push(inTo);
      changed = true;
    } else {
      changed = true; // 这一步删掉了它
    }
  }
  const present = new Set(current.map((zone) => zone.id));
  for (const zone of to) {
    if (!present.has(zone.id) && !same(fromById.get(zone.id), zone)) {
      out.push(zone);
      changed = true;
    }
  }
  return changed ? out : current;
}

function patchMembers(current: string[] | null, from: string[] | null, to: string[] | null): string[] | null {
  if (current === null || from === null || to === null) return current;
  const fromSet = new Set(from);
  const toSet = new Set(to);
  const removed = new Set(from.filter((id) => !toSet.has(id)));
  const added = to.filter((id) => !fromSet.has(id));
  if (removed.size === 0 && added.length === 0) return current;
  const kept = current.filter((id) => !removed.has(id));
  const keptSet = new Set(kept);
  return [...kept, ...added.filter((id) => !keptSet.has(id))];
}

/**
 * 把「from → to」这一步的变化（只限它动过的卡位置、绑定、区域框、成员）套到 current 上。
 * 撤销 = applySheetDelta(current, after, before)，重做 = applySheetDelta(current, before, after)。
 * 之后别处做的改动（新加进来的卡、挪过的别的卡）不受影响。
 */
export function applySheetDelta(current: CanvasSheet, from: CanvasSheet, to: CanvasSheet): CanvasSheet {
  const positions = patchRecord<XY>(current.positions, from.positions, to.positions);
  const zones = patchZones(current.zones, from.zones, to.zones);
  // 区域框被这一步去掉了（撤销「新建区域」/ 重做「删除区域」）：之后才绑到它上面的卡也一起解绑，不留悬空绑定。
  let bindings = patchRecord<string>(current.bindings, from.bindings, to.bindings);
  const zoneIds = new Set(zones.map((zone) => zone.id));
  const removedZones = new Set(current.zones.filter((zone) => !zoneIds.has(zone.id)).map((zone) => zone.id));
  if (removedZones.size > 0 && Object.values(bindings).some((zoneId) => removedZones.has(zoneId))) {
    bindings = Object.fromEntries(Object.entries(bindings).filter(([, zoneId]) => !removedZones.has(zoneId)));
  }
  const taskIds = patchMembers(current.taskIds, from.taskIds, to.taskIds);
  if (positions === current.positions && bindings === current.bindings && zones === current.zones && taskIds === current.taskIds) {
    return current;
  }
  return { ...current, positions, bindings, zones, taskIds };
}
