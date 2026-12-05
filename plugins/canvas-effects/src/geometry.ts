// 连线几何：从窗格矩形算管道曲线。纯函数，便于测试。
// 移植自内置 canvas 的 web/lib/canvasGeometry.ts（edgeCurve / edgePath / pointOnCubicCurve / visibleEdges）。
// 差别：内置 canvas 的节点是彼此隔开的卡片，这里是真实分屏里相邻的窗格（中间只隔一条分隔条），
// 所以端点从两窗格相对的那条边往里收一点（PORT_INSET），并按两窗格的相对位置选横向或纵向走线，
// 让相邻窗格之间也有一段看得见的曲线。
import type { PluginLayoutPane, PluginPipeEvent, PluginRect } from "../../types/host";

export interface CubicCurve {
  startX: number;
  startY: number;
  control1X: number;
  control1Y: number;
  control2X: number;
  control2Y: number;
  endX: number;
  endY: number;
}

export interface PaneEdge {
  /** `${fromPaneId}->${toPaneId}` */
  id: string;
  fromPaneId: string;
  toPaneId: string;
}

export type Positions = Record<string, PluginRect>;

/** 端点从窗格边往里收的距离（像素），窗格很窄时按宽 / 高的 1/4 封顶。 */
export const PORT_INSET = 28;
/** 控制点最小偏移，保证短连线也有弧度。 */
const MIN_BEND = 32;

function overlapMid(a0: number, a1: number, b0: number, b1: number): number | null {
  const low = Math.max(a0, b0);
  const high = Math.min(a1, b1);
  return high > low ? (low + high) / 2 : null;
}

/** 两矩形在 x / y 方向上的间隙（负数表示投影重叠）。 */
function gaps(source: PluginRect, target: PluginRect): { x: number; y: number } {
  const x = Math.max(target.x - (source.x + source.width), source.x - (target.x + target.width));
  const y = Math.max(target.y - (source.y + source.height), source.y - (target.y + target.height));
  return { x, y };
}

export function edgeCurve(source: PluginRect, target: PluginRect, inset = PORT_INSET): CubicCurve {
  const gap = gaps(source, target);
  const horizontal = gap.x >= gap.y;
  if (horizontal) {
    const direction = target.x + target.width / 2 >= source.x + source.width / 2 ? 1 : -1;
    const sourceInset = Math.min(inset, source.width / 4);
    const targetInset = Math.min(inset, target.width / 4);
    const startX = direction === 1 ? source.x + source.width - sourceInset : source.x + sourceInset;
    const endX = direction === 1 ? target.x + targetInset : target.x + target.width - targetInset;
    const shared = overlapMid(source.y, source.y + source.height, target.y, target.y + target.height);
    const startY = shared ?? source.y + source.height / 2;
    const endY = shared ?? target.y + target.height / 2;
    const bend = Math.max(MIN_BEND, Math.abs(endX - startX) * 0.45);
    return {
      startX,
      startY,
      control1X: startX + direction * bend,
      control1Y: startY,
      control2X: endX - direction * bend,
      control2Y: endY,
      endX,
      endY,
    };
  }
  const direction = target.y + target.height / 2 >= source.y + source.height / 2 ? 1 : -1;
  const sourceInset = Math.min(inset, source.height / 4);
  const targetInset = Math.min(inset, target.height / 4);
  const startY = direction === 1 ? source.y + source.height - sourceInset : source.y + sourceInset;
  const endY = direction === 1 ? target.y + targetInset : target.y + target.height - targetInset;
  const shared = overlapMid(source.x, source.x + source.width, target.x, target.x + target.width);
  const startX = shared ?? source.x + source.width / 2;
  const endX = shared ?? target.x + target.width / 2;
  const bend = Math.max(MIN_BEND, Math.abs(endY - startY) * 0.45);
  return {
    startX,
    startY,
    control1X: startX,
    control1Y: startY + direction * bend,
    control2X: endX,
    control2Y: endY - direction * bend,
    endX,
    endY,
  };
}

export function curvePath(curve: CubicCurve): string {
  return `M ${curve.startX} ${curve.startY} C ${curve.control1X} ${curve.control1Y}, ${curve.control2X} ${curve.control2Y}, ${curve.endX} ${curve.endY}`;
}

export function edgePath(source: PluginRect, target: PluginRect): string {
  return curvePath(edgeCurve(source, target));
}

export function pointOnCubicCurve(curve: CubicCurve, progress: number): { x: number; y: number } {
  const t = Math.min(1, Math.max(0, progress));
  const inverse = 1 - t;
  return {
    x: inverse ** 3 * curve.startX + 3 * inverse ** 2 * t * curve.control1X + 3 * inverse * t ** 2 * curve.control2X + t ** 3 * curve.endX,
    y: inverse ** 3 * curve.startY + 3 * inverse ** 2 * t * curve.control1Y + 3 * inverse * t ** 2 * curve.control2Y + t ** 3 * curve.endY,
  };
}

/** 有面积的窗格才参与连线（还没量到 / 被折叠的窗格宽高为 0）。 */
export function panePositions(panes: readonly PluginLayoutPane[]): Positions {
  const positions: Positions = {};
  for (const pane of panes) {
    if (pane.rect.width > 0 && pane.rect.height > 0) positions[pane.paneId] = pane.rect;
  }
  return positions;
}

function undirectedKey(a: string, b: string): string {
  return a < b ? `${a}|${b}` : `${b}|${a}`;
}

/**
 * 要画的连线：宿主给的编排父子连线，加上管道事件里出现、但还没有父子关系的窗格对
 * （与内置 canvas 的 derivePipeEdges 同口径：同一对窗格只画一条，自己连自己不画）。
 * 两端窗格都得在 positions 里。
 */
export function collectEdges(
  layoutEdges: ReadonlyArray<{ fromPaneId: string; toPaneId: string }>,
  events: ReadonlyArray<Pick<PluginPipeEvent, "fromPaneId" | "toPaneId">>,
  positions: Positions,
): PaneEdge[] {
  const edges: PaneEdge[] = [];
  const pairs = new Set<string>();
  const add = (fromPaneId: string | null, toPaneId: string | null) => {
    if (!fromPaneId || !toPaneId || fromPaneId === toPaneId) return;
    if (!positions[fromPaneId] || !positions[toPaneId]) return;
    const pair = undirectedKey(fromPaneId, toPaneId);
    if (pairs.has(pair)) return;
    pairs.add(pair);
    edges.push({ id: `${fromPaneId}->${toPaneId}`, fromPaneId, toPaneId });
  };
  layoutEdges.forEach((edge) => add(edge.fromPaneId, edge.toPaneId));
  events.forEach((event) => add(event.fromPaneId, event.toPaneId));
  return edges;
}

/** 事件是否落在这条连线上（两个方向都算）。 */
export function eventOnEdge(edge: PaneEdge, event: Pick<PluginPipeEvent, "fromPaneId" | "toPaneId">): boolean {
  return (event.fromPaneId === edge.fromPaneId && event.toPaneId === edge.toPaneId)
    || (event.fromPaneId === edge.toPaneId && event.toPaneId === edge.fromPaneId);
}

/** 连线上最新（sequence 最大）的事件。 */
export function latestEdgeEvent<T extends Pick<PluginPipeEvent, "fromPaneId" | "toPaneId" | "sequence">>(
  edge: PaneEdge,
  events: readonly T[],
): T | undefined {
  let latest: T | undefined;
  for (const event of events) {
    if (!eventOnEdge(edge, event)) continue;
    if (!latest || event.sequence > latest.sequence) latest = event;
  }
  return latest;
}

/** 事件按自己的方向画：从 fromPaneId 到 toPaneId（可能与连线方向相反，如 worker → master 的 report）。 */
export function eventCurve(
  event: Pick<PluginPipeEvent, "fromPaneId" | "toPaneId">,
  positions: Positions,
): CubicCurve | null {
  const source = event.fromPaneId ? positions[event.fromPaneId] : undefined;
  const target = event.toPaneId ? positions[event.toPaneId] : undefined;
  if (!source || !target || event.fromPaneId === event.toPaneId) return null;
  return edgeCurve(source, target);
}
