/**
 * 任务画布的几何（docs/118 §7.1）：卡片尺寸、按工作空间分区、自动摆放、整理、区域外框、
 * 远景缩放滞回，以及画布视图的本地持久化。纯函数，不碰 React / xyflow。
 */
import type { TaskThread } from "@/types/workbench";
import { sortForDisplay } from "./threads";
import { zoneOf, type ZoneKind } from "./zoning";

export interface XY {
  x: number;
  y: number;
}

export interface Rect extends XY {
  width: number;
  height: number;
}

export const CARD_W = 220;
/** 放得下：状态行 + 两行标题（或一行标题 + 最后一次输入）+ 一行摘要 + 底栏（父任务再加一行进度）。改卡片字号/行数时要同步。 */
export const CARD_H = 122;
export const PARENT_W = 260;
export const PARENT_H = 142;
export const WORKER_W = 220;
export const WORKER_H = 24;
export const WORKER_GAP = 8;
export const WORKER_OFFSET_Y = 14;
// 间距尽量紧：一屏要看到尽可能多的卡（区域之间靠外框和标题区分，不靠留白）。
export const GAP_X = 14;
export const GAP_Y = 16;
export const ZONE_PAD = 12;
export const ZONE_HEADER = 30;
export const ZONE_GAP = 24;
/** 区域内一行最多放几张普通卡宽 */
export const ZONE_COLUMNS = 3;

/** 远景模式滞回：低于 FAR_ENTER 进入远景，高于 FAR_EXIT 退出，中间保持（防抖动）。 */
export const FAR_ENTER = 0.45;
export const FAR_EXIT = 0.55;

export function nextFarMode(current: boolean, zoom: number): boolean {
  if (zoom < FAR_ENTER) return true;
  if (zoom > FAR_EXIT) return false;
  return current;
}

export function isParentCard(thread: TaskThread): boolean {
  return thread.relations.children.length > 0;
}

/**
 * 卡片下方要画的 worker：只画真还活着的（`range.to === null` 只说明这段对话还算在本任务里，
 * 进程早退出了也还是 null，得看 `alive` / `endedAt`）；任务已完成 / 归档就一个都不画。
 * 布局（footprint）和画图共用这一个函数，两边永远一致。
 */
export function workerSessions(thread: TaskThread) {
  if (thread.state === "done" || thread.state === "archived") return [];
  return thread.sessions.filter(
    (session) => session.role === "worker" && session.range.to === null && session.alive && session.endedAt === null,
  );
}

export function cardSize(thread: TaskThread): { width: number; height: number } {
  return isParentCard(thread) ? { width: PARENT_W, height: PARENT_H } : { width: CARD_W, height: CARD_H };
}

/** 卡片连同下方 worker 小条占的高度。 */
export function footprint(thread: TaskThread): { width: number; height: number } {
  const size = cardSize(thread);
  const workers = workerSessions(thread).length;
  if (workers === 0) return size;
  const workersWidth = workers * WORKER_W + (workers - 1) * WORKER_GAP;
  return {
    width: Math.max(size.width, workersWidth),
    height: size.height + WORKER_OFFSET_Y + WORKER_H,
  };
}

/** worker 小条相对卡片左上角的位置。 */
export function workerOffset(index: number, thread: TaskThread): XY {
  return { x: index * (WORKER_W + WORKER_GAP), y: cardSize(thread).height + WORKER_OFFSET_Y };
}

export interface Zone {
  key: string;
  label: string;
  kind: ZoneKind;
  taskIds: string[];
}

/** 按工作空间（或按布局，见 zoning.ts）分区；区域顺序按名字，稳定，「不在布局里」排最后。 */
export function groupZones(threads: readonly TaskThread[]): Zone[] {
  const zones = new Map<string, Zone>();
  for (const thread of threads) {
    const ref = zoneOf(thread);
    const key = ref.key;
    const zone = zones.get(key) ?? { key, label: ref.label, kind: ref.kind, taskIds: [] };
    zone.taskIds.push(thread.id);
    zones.set(key, zone);
  }
  return [...zones.values()].sort((a, b) => Number(a.kind === "none") - Number(b.kind === "none") || a.label.localeCompare(b.label));
}

interface Group {
  root: TaskThread;
  children: TaskThread[];
}

/** 区域内的分组：父任务带着同区域的子任务；跨区域的子任务留在自己的区域。 */
function zoneGroups(members: readonly TaskThread[]): Group[] {
  const ids = new Set(members.map((thread) => thread.id));
  const childrenOf = new Map<string, TaskThread[]>();
  for (const thread of members) {
    const parent = thread.relations.parent;
    if (parent && ids.has(parent)) {
      childrenOf.set(parent, [...(childrenOf.get(parent) ?? []), thread]);
    }
  }
  return sortForDisplay(members)
    .filter((thread) => !(thread.relations.parent && ids.has(thread.relations.parent)))
    .map((root) => ({ root, children: sortForDisplay(childrenOf.get(root.id) ?? []) }));
}

function groupSize(group: Group): { width: number; height: number } {
  const root = footprint(group.root);
  if (group.children.length === 0) return root;
  const childSizes = group.children.map(footprint);
  const childrenWidth = childSizes.reduce((sum, size) => sum + size.width, 0) + GAP_X * (childSizes.length - 1);
  const childrenHeight = Math.max(...childSizes.map((size) => size.height));
  return {
    width: Math.max(root.width, childrenWidth),
    height: root.height + GAP_Y + childrenHeight,
  };
}

function placeGroup(group: Group, origin: XY, out: Record<string, XY>): void {
  out[group.root.id] = { x: origin.x, y: origin.y };
  let x = origin.x;
  const childY = origin.y + footprint(group.root).height + GAP_Y;
  for (const child of group.children) {
    out[child.id] = { x, y: childY };
    x += footprint(child).width + GAP_X;
  }
}

/** 一个区域从 `origin` 起的流式排布，返回成员占用的宽高（不含区域内边距 / 标题栏）。 */
function layoutZoneBox(
  members: readonly TaskThread[],
  origin: XY,
  out: Record<string, XY>,
): { width: number; height: number } {
  const maxRowWidth = ZONE_COLUMNS * (CARD_W + GAP_X) - GAP_X;
  let x = origin.x;
  let y = origin.y;
  let rowHeight = 0;
  let usedWidth = 0;
  for (const group of zoneGroups(members)) {
    const size = groupSize(group);
    if (x > origin.x && x - origin.x + size.width > maxRowWidth) {
      x = origin.x;
      y += rowHeight + GAP_Y;
      rowHeight = 0;
    }
    placeGroup(group, { x, y }, out);
    x += size.width + GAP_X;
    rowHeight = Math.max(rowHeight, size.height);
    usedWidth = Math.max(usedWidth, x - GAP_X - origin.x);
  }
  return { width: usedWidth, height: y + rowHeight - origin.y };
}

/** 一个区域从 `origin` 起的流式排布，返回占用宽度。 */
function layoutZone(members: readonly TaskThread[], origin: XY, out: Record<string, XY>): number {
  return layoutZoneBox(members, origin, out).width;
}

/** 整理时目标画面比例未知（如测试 / 容器还没量出尺寸）用这个。 */
export const DEFAULT_TIDY_ASPECT = 16 / 9;

export interface TidyOptions {
  /** 目标宽高比：画布容器的 宽 / 高。整理结果的整体包围盒尽量接近它，好让 fitView 铺满一屏。 */
  aspect?: number;
}

interface MeasuredZone {
  /** 区域内卡片相对区域外框左上角的位置 */
  local: Record<string, XY>;
  /** 区域外框尺寸（含内边距与标题栏） */
  width: number;
  height: number;
}

interface Packing {
  /** 每个区域外框的左上角，与输入同序 */
  origins: XY[];
  width: number;
  height: number;
}

/**
 * 按顺序把区域往「最高的空位」里填（skyline / bottom-left）：每个区域试所有候选 x
 * （0 和已放区域的右边缘），取能放下的最小 y，同 y 取最左。总宽不超过 `maxWidth`（单个区域比它宽时
 * 独占一行）。比逐行摆放紧：矮区域下面的空当会被后面的区域填上，不会被同一行最高的区域撑出一大块空白。
 */
function skylinePack(zones: readonly MeasuredZone[], maxWidth: number): Packing {
  const placed: Rect[] = [];
  const origins: XY[] = [];
  let width = 0;
  let height = 0;
  for (const zone of zones) {
    const xs = new Set<number>([0]);
    for (const rect of placed) xs.add(rect.x + rect.width + ZONE_GAP);
    let best: XY | null = null;
    for (const x of [...xs].sort((a, b) => a - b)) {
      if (x > 0 && x + zone.width > maxWidth) continue;
      let y = 0;
      for (const rect of placed) {
        const overlapsX = x < rect.x + rect.width + ZONE_GAP && rect.x < x + zone.width + ZONE_GAP;
        if (overlapsX) y = Math.max(y, rect.y + rect.height + ZONE_GAP);
      }
      if (!best || y < best.y) best = { x, y };
    }
    const at = best ?? { x: 0, y: height + (placed.length > 0 ? ZONE_GAP : 0) };
    placed.push({ ...at, width: zone.width, height: zone.height });
    origins.push(at);
    width = Math.max(width, at.x + zone.width);
    height = Math.max(height, at.y + zone.height);
  }
  return { origins, width, height };
}

/**
 * 在候选总宽里挑整体包围盒宽高比最接近 `aspect` 的装法；比例一样近时取面积小的（更紧）。
 * 候选总宽取「任意一段连续区域排成一行」的宽度。比例按对数距离比，宽了窄了一视同仁。
 */
function bestPacking(zones: readonly MeasuredZone[], aspect: number): Packing {
  const candidates = new Set<number>();
  for (let start = 0; start < zones.length; start += 1) {
    let width = -ZONE_GAP;
    for (let end = start; end < zones.length; end += 1) {
      width += zones[end].width + ZONE_GAP;
      candidates.add(width);
    }
  }
  let best: Packing | null = null;
  let bestScore = Infinity;
  for (const maxWidth of [...candidates].sort((a, b) => a - b)) {
    const packing = skylinePack(zones, maxWidth);
    const score = Math.abs(Math.log(packing.width / Math.max(1, packing.height) / aspect));
    const tie = best && Math.abs(score - bestScore) < 1e-9 && packing.width * packing.height < best.width * best.height;
    if (score < bestScore - 1e-9 || tie) {
      best = packing;
      bestScore = Math.min(score, bestScore);
    }
  }
  return best ?? skylinePack(zones, Infinity);
}

/**
 * 整理：全部重排。每个工作空间一个区域（区域内父任务在上、子任务在下），区域按名字顺序往空位里填，
 * 整体包围盒接近 `opts.aspect`（画布容器的宽高比），整理完 fitView 正好铺满一屏，
 * 而不是区域多了拉成一条长横带。
 */
export function tidyLayout(threads: readonly TaskThread[], opts: TidyOptions = {}): Record<string, XY> {
  const aspect = opts.aspect && Number.isFinite(opts.aspect) && opts.aspect > 0 ? opts.aspect : DEFAULT_TIDY_ASPECT;
  const byId = new Map(threads.map((thread) => [thread.id, thread]));
  const zones: MeasuredZone[] = groupZones(threads).map((zone) => {
    const members = zone.taskIds.map((id) => byId.get(id)!).filter(Boolean);
    const local: Record<string, XY> = {};
    const inner = layoutZoneBox(members, { x: ZONE_PAD, y: ZONE_HEADER + ZONE_PAD }, local);
    return {
      local,
      width: inner.width + ZONE_PAD * 2,
      height: inner.height + ZONE_HEADER + ZONE_PAD * 2,
    };
  });
  const packing = bestPacking(zones, aspect);
  const out: Record<string, XY> = {};
  zones.forEach((zone, index) => {
    const origin = packing.origins[index];
    for (const [id, at] of Object.entries(zone.local)) {
      out[id] = { x: origin.x + at.x, y: origin.y + at.y };
    }
  });
  return out;
}

/**
 * 给还没有位置的卡找位置：已有成员的区域，放到区域现有内容下方；全新区域，放到画布最右边。
 * 已有位置的卡原样保留（用户拖过的不动）。
 */
export function placeMissing(
  threads: readonly TaskThread[],
  positions: Readonly<Record<string, XY>>,
): Record<string, XY> {
  const missing = threads.filter((thread) => !positions[thread.id]);
  if (missing.length === 0) return { ...positions };
  const byId = new Map(threads.map((thread) => [thread.id, thread]));
  const out: Record<string, XY> = { ...positions };
  // 全新区域放到「当前所有卡」的最右边。每放一批都重新算——同一批里先放的卡（包括放在已有区域右侧的）
  // 也算占地，后面的新区域不会压上去。
  const nextZoneX = (): number => {
    let rightmost = -Infinity;
    for (const thread of threads) {
      const at = out[thread.id];
      if (at) rightmost = Math.max(rightmost, at.x + footprint(thread).width);
    }
    return Number.isFinite(rightmost) ? rightmost + ZONE_PAD * 2 + ZONE_GAP : ZONE_PAD;
  };
  for (const zone of groupZones(threads)) {
    const members = zone.taskIds.map((id) => byId.get(id)!).filter(Boolean);
    const zoneMissing = members.filter((thread) => !positions[thread.id]);
    if (zoneMissing.length === 0) continue;
    const placed = members.filter((thread) => positions[thread.id]);
    if (placed.length === 0) {
      layoutZone(zoneMissing, { x: nextZoneX(), y: ZONE_HEADER + ZONE_PAD }, out);
      continue;
    }
    placeIntoZone(members, placed, zoneMissing, threads, out);
  }
  return out;
}

function rectsOverlap(a: Rect, b: Rect): boolean {
  return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

/**
 * 已有成员的区域里放新卡。整理后区域是分行摆的，下方可能紧挨着别的区域，所以按顺序试：
 * 区域内容下方 → 区域内容右侧 → 画布全部内容的最下方（兜底，卡片绝不压到别的卡上）。
 * 前两种要求放完之后这个区域的外框不碰别的区域外框、也不压到任何别的卡。
 */
function placeIntoZone(
  members: readonly TaskThread[],
  placed: readonly TaskThread[],
  zoneMissing: readonly TaskThread[],
  threads: readonly TaskThread[],
  out: Record<string, XY>,
): void {
  const at = (thread: TaskThread) => out[thread.id];
  const minX = Math.min(...placed.map((thread) => at(thread).x));
  const minY = Math.min(...placed.map((thread) => at(thread).y));
  const maxX = Math.max(...placed.map((thread) => at(thread).x + footprint(thread).width));
  const bottom = Math.max(...placed.map((thread) => at(thread).y + footprint(thread).height));

  const memberIds = new Set(members.map((thread) => thread.id));
  const others = threads.filter((thread) => !memberIds.has(thread.id) && out[thread.id]);
  const otherZoneRects = groupZones(others)
    .map((zone) => zoneRect(zone.taskIds.map((id) => others.find((thread) => thread.id === id)!), out))
    .filter((rect): rect is Rect => rect !== null);
  const otherCards = others.map((thread) => ({ ...out[thread.id], ...footprint(thread) }));

  const fits = (candidate: Record<string, XY>): boolean => {
    const merged = { ...out, ...candidate };
    const frame = zoneRect([...placed, ...zoneMissing], merged);
    if (!frame) return true;
    if (otherZoneRects.some((rect) => rectsOverlap(frame, rect))) return false;
    return !otherCards.some((card) => rectsOverlap(frame, card));
  };

  for (const origin of [{ x: minX, y: bottom + GAP_Y }, { x: maxX + GAP_X, y: minY }]) {
    const candidate: Record<string, XY> = {};
    layoutZone(zoneMissing, origin, candidate);
    if (fits(candidate)) {
      Object.assign(out, candidate);
      return;
    }
  }

  // 兜底：放到所有卡的最下方，至少不压卡。
  let lowest = bottom;
  for (const thread of threads) {
    const pos = out[thread.id];
    if (pos) lowest = Math.max(lowest, pos.y + footprint(thread).height);
  }
  layoutZone(zoneMissing, { x: minX, y: lowest + ZONE_PAD * 2 + ZONE_HEADER + GAP_Y }, out);
}

/** 区域外框：成员卡（含 worker 小条）的包围盒 + 内边距 + 标题栏。 */
export function zoneRect(members: readonly TaskThread[], positions: Readonly<Record<string, XY>>): Rect | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const thread of members) {
    const at = positions[thread.id];
    if (!at) continue;
    const size = footprint(thread);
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

/** 把一组卡整体平移（拖动区域时成员跟着走）。 */
export function translate(
  positions: Readonly<Record<string, XY>>,
  ids: readonly string[],
  delta: XY,
): Record<string, XY> {
  const out = { ...positions };
  for (const id of ids) {
    const at = out[id];
    if (at) out[id] = { x: at.x + delta.x, y: at.y + delta.y };
  }
  return out;
}

/** 新建的子任务落在父任务下方（不与已有子任务重叠）。 */
export function childSlot(
  parent: TaskThread,
  siblings: readonly TaskThread[],
  positions: Readonly<Record<string, XY>>,
): XY | null {
  const at = positions[parent.id];
  if (!at) return null;
  const y = at.y + footprint(parent).height + GAP_Y;
  const right = siblings
    .map((sibling) => positions[sibling.id])
    .filter((pos): pos is XY => Boolean(pos) && Math.abs(pos.y - y) < CARD_H)
    .reduce((max, pos) => Math.max(max, pos.x + CARD_W + GAP_X), at.x);
  return { x: right, y };
}

// 画布视图持久化（旧版单画布存档）拆在 canvasPersist.ts，这里原样转出，调用方不用改 import。
export * from "./canvasPersist";
