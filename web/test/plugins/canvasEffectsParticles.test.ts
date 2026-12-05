// 官方插件 canvas-effects：粒子效果的生命周期、帧循环（没东西动就停）、事件缓存的合并与过期。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DELIVERED_FLASH_MS,
  ParticleTimeline,
  planFrame,
  QUEUED_PULSE_MS,
  REDUCED_FRAME_INTERVAL,
  runAnimation,
  type FrameScheduler,
} from "../../../plugins/canvas-effects/src/particles";
import { createPipeEventStore, MAX_EVENTS, TERMINAL_TTL_MS, type FlowEvent } from "../../../plugins/canvas-effects/src/pipeEvents";
import type { PluginPipeEvent } from "../../../plugins/types/host";

const positions = {
  a: { x: 0, y: 0, width: 400, height: 300 },
  b: { x: 404, y: 0, width: 400, height: 300 },
};
const edges = [{ id: "a->b", fromPaneId: "a", toPaneId: "b" }];

function pipeEvent(patch: Partial<PluginPipeEvent> = {}): PluginPipeEvent {
  return {
    schemaVersion: 1,
    eventId: "e1",
    correlationId: "c1",
    sequence: 1,
    workspaceId: "w",
    kind: "dispatch",
    phase: "queued",
    fromBinding: "master",
    toBinding: "worker",
    summary: "fix the bug",
    createdAt: new Date().toISOString(),
    fromPaneId: "a",
    toPaneId: "b",
    ...patch,
  };
}

function flow(patch: Partial<PluginPipeEvent> = {}): FlowEvent {
  return { ...pipeEvent(patch), receivedAt: Date.now() };
}

/** 用定时器模拟 rAF（16ms 一帧），配合 fake timers。 */
const timerScheduler: FrameScheduler = {
  requestFrame: (fn) => setTimeout(fn, 16) as unknown as number,
  cancelFrame: (handle) => clearTimeout(handle as unknown as ReturnType<typeof setTimeout>),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (handle) => clearTimeout(handle),
};

describe("canvas-effects particles", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("plays each event phase once and forgets it when the event goes away", () => {
    const timeline = new ParticleTimeline();
    const queued = [flow({ phase: "queued" })];
    const plan = (events: FlowEvent[]) =>
      planFrame({ timeline, edges, events, positions, intensity: "full", ambientFlow: false, now: Date.now() });

    expect(plan(queued).effects).toHaveLength(1);
    vi.advanceTimersByTime(QUEUED_PULSE_MS - 1);
    expect(plan(queued).animating).toBe(true);
    vi.advanceTimersByTime(1);
    const done = plan(queued);
    expect(done.effects).toHaveLength(0);
    expect(done.animating).toBe(false);
    // 同一阶段不重播
    vi.advanceTimersByTime(1000);
    expect(plan(queued).effects).toHaveLength(0);

    // 进到 delivered：新阶段重新开始，650ms 后结束
    const delivered = [flow({ phase: "delivered", sequence: 2 })];
    expect(plan(delivered).effects[0].event.phase).toBe("delivered");
    vi.advanceTimersByTime(DELIVERED_FLASH_MS);
    expect(plan(delivered).animating).toBe(false);

    // 事件消失后记录被清掉
    plan([]);
    expect(timeline.pendingCount).toBe(0);
  });

  it("keeps flowing events alive and animates ambient flow only when there are edges", () => {
    const timeline = new ParticleTimeline();
    const flowing = [flow({ phase: "flowing" })];
    vi.advanceTimersByTime(60_000);
    expect(planFrame({ timeline, edges, events: flowing, positions, intensity: "full", ambientFlow: false, now: Date.now() }).animating).toBe(true);
    expect(planFrame({ timeline, edges: [], events: [], positions, intensity: "full", ambientFlow: true, now: Date.now() }).animating).toBe(false);
    expect(planFrame({ timeline, edges, events: [], positions, intensity: "full", ambientFlow: true, now: Date.now() }).ambientEdges).toHaveLength(1);
    expect(planFrame({ timeline, edges, events: flowing, positions, intensity: "off", ambientFlow: true, now: Date.now() }).animating).toBe(false);
    // 端点量不到的事件不画
    const orphan = [flow({ eventId: "e2", correlationId: "c2", toPaneId: "gone" })];
    expect(planFrame({ timeline, edges: [], events: orphan, positions, intensity: "full", ambientFlow: false, now: Date.now() }).animating).toBe(false);
  });

  it("stops scheduling frames once nothing is left to animate (full: rAF)", () => {
    const timeline = new ParticleTimeline();
    const events = [flow({ phase: "queued" })];
    const draw = vi.fn(() =>
      planFrame({ timeline, edges, events, positions, intensity: "full", ambientFlow: false, now: Date.now() }).animating,
    );
    const requestFrame = vi.spyOn(timerScheduler, "requestFrame");
    runAnimation(draw, "full", timerScheduler);
    expect(draw).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(QUEUED_PULSE_MS + 100);
    const calls = draw.mock.calls.length;
    expect(calls).toBeGreaterThan(5);
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(1000);
    expect(draw).toHaveBeenCalledTimes(calls);
    expect(requestFrame).toHaveBeenCalledTimes(calls - 1);
    requestFrame.mockRestore();
  });

  it("draws every 120ms in reduced mode and cancels cleanly", () => {
    const draw = vi.fn(() => true);
    const stop = runAnimation(draw, "reduced", timerScheduler);
    vi.advanceTimersByTime(REDUCED_FRAME_INTERVAL * 3);
    expect(draw).toHaveBeenCalledTimes(4);
    stop();
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(1000);
    expect(draw).toHaveBeenCalledTimes(4);
  });

  it("does not schedule anything when the first frame has nothing to draw", () => {
    const draw = vi.fn(() => false);
    runAnimation(draw, "full", timerScheduler);
    expect(draw).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("canvas-effects pipe event store", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("merges one transfer's phases, ignores stale sequences and expires terminal events after 5s", () => {
    const store = createPipeEventStore();
    const listener = vi.fn();
    store.subscribe(listener);

    store.push(pipeEvent({ phase: "queued", sequence: 1 }));
    store.push(pipeEvent({ eventId: "e1b", phase: "flowing", sequence: 2, toSession: "s-late" }));
    expect(store.get()).toHaveLength(1);
    expect(store.get()[0].phase).toBe("flowing");

    store.push(pipeEvent({ phase: "queued", sequence: 1 })); // 迟到
    expect(store.get()[0].phase).toBe("flowing");

    store.push(pipeEvent({ phase: "delivered", sequence: 3 }));
    const snapshot = store.get();
    expect(snapshot[0].phase).toBe("delivered");
    expect(store.get()).toBe(snapshot);

    vi.advanceTimersByTime(TERMINAL_TTL_MS - 1);
    expect(store.get()).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(store.get()).toHaveLength(0);
    expect(listener).toHaveBeenCalledTimes(5);
    expect(vi.getTimerCount()).toBe(0);
    store.dispose();
  });

  it("caps the cache and clears timers on dispose", () => {
    const store = createPipeEventStore();
    for (let index = 0; index < MAX_EVENTS + 5; index += 1) {
      store.push(pipeEvent({ eventId: `e${index}`, correlationId: `c${index}`, phase: "flowing", sequence: index }));
    }
    expect(store.get()).toHaveLength(MAX_EVENTS);
    expect(store.get()[0].eventId).toBe("e5");
    store.dispose();
    expect(store.get()).toHaveLength(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});
