// 粒子动画的时间线与帧循环（不碰 canvas，便于测试）。时长常量与内置 ParticleCanvasLayer 相同。
import { eventCurve, type CubicCurve, type PaneEdge, type Positions } from "./geometry";
import type { FlowEvent, PipePhase } from "./pipeEvents";
import type { AnimationIntensity } from "./settings";

export const QUEUED_PULSE_MS = 280;
export const DELIVERED_FLASH_MS = 650;
export const FAILED_FLASH_MS = 720;
export const AMBIENT_FLOW_DURATION_MS = 3_400;
/** reduced 档不跑 requestAnimationFrame，改成每 120ms 画一帧。 */
export const REDUCED_FRAME_INTERVAL = 120;

export function effectDuration(phase: PipePhase): number {
  switch (phase) {
    case "queued": return QUEUED_PULSE_MS;
    case "delivered": return DELIVERED_FLASH_MS;
    case "failed": return FAILED_FLASH_MS;
    case "flowing": return Number.POSITIVE_INFINITY;
  }
}

function effectKey(event: FlowEvent): string {
  return `${event.eventId}:${event.phase}`;
}

export interface ActiveEffect {
  event: FlowEvent;
  curve: CubicCurve;
  /** 从这个阶段开始算起的毫秒数。 */
  elapsed: number;
}

/**
 * 每个「事件 × 阶段」只播一次：第一次看见时记下开始时间，播完记进 finished，
 * 事件从列表里消失时两边都清掉。
 */
export class ParticleTimeline {
  private readonly starts = new Map<string, number>();
  private readonly finished = new Set<string>();

  /** 记录新出现的效果、忘掉已经不在列表里的。 */
  sync(events: readonly FlowEvent[], now: number): void {
    const keys = new Set(events.map(effectKey));
    for (const key of [...this.starts.keys()]) if (!keys.has(key)) this.starts.delete(key);
    for (const key of [...this.finished]) if (!keys.has(key)) this.finished.delete(key);
    for (const event of events) {
      const key = effectKey(event);
      if (!this.starts.has(key) && !this.finished.has(key)) this.starts.set(key, now);
    }
  }

  /** 这一帧还要画的效果；播完的会被标记为 finished 并从结果里去掉。 */
  active(events: readonly FlowEvent[], positions: Positions, now: number): ActiveEffect[] {
    const effects: ActiveEffect[] = [];
    for (const event of events) {
      const key = effectKey(event);
      if (this.finished.has(key)) continue;
      const curve = eventCurve(event, positions);
      if (!curve) continue;
      const elapsed = Math.max(0, now - (this.starts.get(key) ?? now));
      const duration = effectDuration(event.phase);
      if (Number.isFinite(duration) && elapsed >= duration) {
        this.finished.add(key);
        this.starts.delete(key);
        continue;
      }
      effects.push({ event, curve, elapsed });
    }
    return effects;
  }

  /** 测试 / 调试用。 */
  get pendingCount(): number {
    return this.starts.size;
  }
}

export interface FramePlan {
  ambientEdges: PaneEdge[];
  effects: ActiveEffect[];
  /** 还有东西在动：需要下一帧。 */
  animating: boolean;
}

export function planFrame(input: {
  timeline: ParticleTimeline;
  edges: readonly PaneEdge[];
  events: readonly FlowEvent[];
  positions: Positions;
  intensity: AnimationIntensity;
  ambientFlow: boolean;
  now: number;
}): FramePlan {
  if (input.intensity === "off") return { ambientEdges: [], effects: [], animating: false };
  input.timeline.sync(input.events, input.now);
  const ambientEdges = input.ambientFlow
    ? input.edges.filter((edge) => input.positions[edge.fromPaneId] && input.positions[edge.toPaneId])
    : [];
  const effects = input.timeline.active(input.events, input.positions, input.now);
  return { ambientEdges, effects, animating: ambientEdges.length > 0 || effects.length > 0 };
}

export interface FrameScheduler {
  requestFrame(fn: () => void): number;
  cancelFrame(handle: number): void;
  setTimeout(fn: () => void, ms: number): ReturnType<typeof setTimeout>;
  clearTimeout(handle: ReturnType<typeof setTimeout>): void;
}

export const browserScheduler: FrameScheduler = {
  requestFrame: (fn) => requestAnimationFrame(fn),
  cancelFrame: (handle) => cancelAnimationFrame(handle),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (handle) => clearTimeout(handle),
};

/**
 * 先画一帧；`draw` 返回 true（还在动）才排下一帧，返回 false 就停——没有东西可动时不占 rAF。
 * full 用 requestAnimationFrame，reduced 用 120ms 定时器。返回取消函数。
 */
export function runAnimation(
  draw: () => boolean,
  mode: Exclude<AnimationIntensity, "off">,
  scheduler: FrameScheduler = browserScheduler,
): () => void {
  let frame: number | null = null;
  let timeout: ReturnType<typeof setTimeout> | null = null;
  let stopped = false;

  const tick = () => {
    frame = null;
    timeout = null;
    if (stopped || !draw()) return;
    if (mode === "full") frame = scheduler.requestFrame(tick);
    else timeout = scheduler.setTimeout(tick, REDUCED_FRAME_INTERVAL);
  };
  tick();

  return () => {
    stopped = true;
    if (frame !== null) scheduler.cancelFrame(frame);
    if (timeout !== null) scheduler.clearTimeout(timeout);
    frame = null;
    timeout = null;
  };
}
