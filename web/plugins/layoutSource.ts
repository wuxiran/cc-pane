// 给插件的窗格几何源（host.layout）：有人订阅时才盯 store 和 DOM 尺寸，
// 每帧最多量一次，快照没变就不通知。
import { subscribePipeEvents } from "@/hooks/usePipeEventListener";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useCanvasDisplayStore } from "@/stores/useCanvasDisplayStore";
import { useOrchestratorStore } from "@/stores/useOrchestratorStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import type { PluginLayoutSnapshot, PluginPipeEvent, PluginRect } from "@/types/plugin";
import { EMPTY_RECT, buildLayoutSnapshot, emptyLayoutSnapshot, sameLayoutSnapshot, toPluginPipeEvent } from "./layoutSnapshot";

const CONTAINER_SELECTOR = "[data-terminal-layout-view]";
const listeners = new Set<() => void>();
let snapshot: PluginLayoutSnapshot = emptyLayoutSnapshot();
let stop: (() => void) | null = null;
let frame: number | null = null;
let observer: ResizeObserver | null = null;

function toRect(rect: DOMRect, origin?: DOMRect): PluginRect {
  return {
    x: Math.round(rect.left - (origin?.left ?? 0)),
    y: Math.round(rect.top - (origin?.top ?? 0)),
    width: Math.round(rect.width),
    height: Math.round(rect.height),
  };
}

function escapeAttr(value: string): string {
  return typeof CSS !== "undefined" && CSS.escape ? CSS.escape(value) : value.replace(/["\\]/g, "\\$&");
}

function measureNow(): PluginLayoutSnapshot {
  const panes = usePanesStore.getState();
  const view = useActivityBarStore.getState().appViewMode;
  const visible = (view === "panes" || view === "orchestration") && useCanvasDisplayStore.getState().mode === "panel";
  const container = typeof document === "undefined" ? null : document.querySelector<HTMLElement>(CONTAINER_SELECTOR);
  const containerRect = container?.getBoundingClientRect();
  const stage = container?.querySelector<HTMLElement>(`[data-layout-stage-id="${escapeAttr(panes.currentLayoutId)}"]`) ?? container;
  const observed: Element[] = container ? [container] : [];
  const next = buildLayoutSnapshot({
    layoutId: panes.currentLayoutId,
    rootPane: panes.rootPane,
    activePaneId: panes.activePaneId ?? null,
    statuses: useTerminalStatusStore.getState().statusMap,
    bindings: useOrchestratorStore.getState().bindings,
    visible,
    container: containerRect ? toRect(containerRect) : EMPTY_RECT,
    measure: (paneId) => {
      const el = stage?.querySelector<HTMLElement>(`[data-pane-id="${escapeAttr(paneId)}"]`);
      if (!el) return null;
      observed.push(el);
      return toRect(el.getBoundingClientRect(), containerRect);
    },
  });
  if (observer) {
    observer.disconnect();
    observed.forEach((el) => observer?.observe(el));
  }
  return next;
}

function recompute(): void {
  frame = null;
  const next = measureNow();
  if (sameLayoutSnapshot(snapshot, next)) return;
  snapshot = next;
  for (const listener of [...listeners]) listener();
}

function schedule(): void {
  if (frame !== null) return;
  if (typeof requestAnimationFrame === "undefined") {
    recompute();
    return;
  }
  frame = requestAnimationFrame(recompute);
}

function start(): void {
  observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(schedule) : null;
  const unsubs = [
    usePanesStore.subscribe(schedule),
    useTerminalStatusStore.subscribe(schedule),
    useOrchestratorStore.subscribe(schedule),
    useActivityBarStore.subscribe(schedule),
    useCanvasDisplayStore.subscribe(schedule),
  ];
  if (typeof window !== "undefined") window.addEventListener("resize", schedule);
  stop = () => {
    unsubs.forEach((unsub) => unsub());
    if (typeof window !== "undefined") window.removeEventListener("resize", schedule);
    observer?.disconnect();
    observer = null;
    if (frame !== null && typeof cancelAnimationFrame !== "undefined") cancelAnimationFrame(frame);
    frame = null;
  };
  recompute();
}

export function getLayoutSnapshot(): PluginLayoutSnapshot {
  if (!stop) {
    // 没人订阅时现量，但快照没变就沿用旧对象（useSyncExternalStore 要求快照稳定）
    const next = measureNow();
    if (!sameLayoutSnapshot(snapshot, next)) snapshot = next;
  }
  return snapshot;
}

export function subscribeLayout(listener: () => void): () => void {
  listeners.add(listener);
  if (!stop) start();
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && stop) {
      stop();
      stop = null;
    }
  };
}

/** 编排管道事件（master → worker 派发 / 消息 / 回报），带上两端所在窗格。 */
export function subscribeLayoutPipeEvents(fn: (event: PluginPipeEvent) => void): () => void {
  return subscribePipeEvents((event) => {
    fn(toPluginPipeEvent(event, getLayoutSnapshot(), useOrchestratorStore.getState().bindings));
  });
}
