// 管道事件的本地缓存：host.layout.onPipeEvent 推来的事件按「同一次传输」合并，
// 送达 / 失败的事件留 5 秒后清掉。规则移植自内置 canvas 的 web/lib/pipeEventReducer.ts。
import type { PluginPipeEvent } from "../../types/host";

export type PipePhase = PluginPipeEvent["phase"];

export interface FlowEvent extends PluginPipeEvent {
  /** 本地收到（或预览生成）的时间，毫秒。 */
  receivedAt: number;
  /** 连线握手预览生成的假事件，只用来画动画，不显示标签。 */
  preview?: boolean;
}

/** 送达 / 失败的事件保留多久（与内置 PIPE_EVENT_TERMINAL_TTL_MS 相同）。 */
export const TERMINAL_TTL_MS = 5_000;
/** 排队 / 流动中的事件迟迟没有下文时的兜底清理，免得一条丢了终态的事件让管道一直亮着。 */
export const ACTIVE_TTL_MS = 10 * 60_000;
/** 缓存上限，超出时丢最旧的。 */
export const MAX_EVENTS = 200;

export function isTerminalPhase(phase: PipePhase): boolean {
  return phase === "delivered" || phase === "failed";
}

/**
 * 同一次传输的 key：binding 在派发过程中稳定，session 可能要等 worker 的 PTY 起来才有，
 * 所以优先用 binding，免得 queued → flowing → delivered 被拆成两段动画。
 */
function lifecycleKey(event: PluginPipeEvent): string {
  return JSON.stringify([
    event.correlationId,
    event.attempt ?? 0,
    event.kind,
    event.fromBinding ?? event.fromSession ?? "",
    event.toBinding ?? event.toSession ?? "",
  ]);
}

function sameEvent(left: PluginPipeEvent, right: PluginPipeEvent): boolean {
  return left.eventId === right.eventId || lifecycleKey(left) === lifecycleKey(right);
}

function expiresAt(event: FlowEvent): number {
  return event.receivedAt + (isTerminalPhase(event.phase) ? TERMINAL_TTL_MS : ACTIVE_TTL_MS);
}

export function pruneEvents(events: readonly FlowEvent[], now: number): FlowEvent[] {
  return events.filter((event) => expiresAt(event) > now);
}

/** 收一条事件：同一次传输里旧的被新的替换；sequence 更小的迟到事件丢掉。 */
export function reduceEvent(events: readonly FlowEvent[], incoming: PluginPipeEvent, now: number): FlowEvent[] {
  const current = pruneEvents(events, now);
  const existing = current.find((event) => sameEvent(event, incoming));
  if (existing && existing.sequence > incoming.sequence) return current;
  const next = [...current.filter((event) => !sameEvent(event, incoming)), { ...incoming, receivedAt: now }];
  return next.length > MAX_EVENTS ? next.slice(next.length - MAX_EVENTS) : next;
}

export interface PipeEventStore {
  get(): readonly FlowEvent[];
  subscribe(fn: () => void): () => void;
  push(event: PluginPipeEvent): void;
  dispose(): void;
}

/** 带过期清理的事件仓库；`get()` 在内容不变时返回同一个数组（给 useSyncExternalStore 用）。 */
export function createPipeEventStore(clock: () => number = Date.now): PipeEventStore {
  let events: readonly FlowEvent[] = [];
  let timer: ReturnType<typeof setTimeout> | null = null;
  const listeners = new Set<() => void>();

  const emit = () => listeners.forEach((fn) => fn());
  const schedulePrune = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    if (events.length === 0) return;
    const next = Math.min(...events.map(expiresAt));
    timer = setTimeout(() => {
      timer = null;
      const pruned = pruneEvents(events, clock());
      if (pruned.length !== events.length) {
        events = pruned;
        emit();
      }
      schedulePrune();
    }, Math.max(0, next - clock()));
  };

  return {
    get: () => events,
    subscribe(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    push(event) {
      events = reduceEvent(events, event, clock());
      schedulePrune();
      emit();
    },
    dispose() {
      if (timer !== null) clearTimeout(timer);
      timer = null;
      events = [];
      listeners.clear();
    },
  };
}
