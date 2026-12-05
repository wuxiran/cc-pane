import { useEffect } from "react";
import { listenIfTauri } from "@/services/runtime";
import { adaptPipeEventPayload } from "@/lib/pipeEventAdapter";
import { useCanvasStore } from "@/stores/useCanvasStore";
import type { RuntimeEvent } from "@/services/runtime";
import type { PipeEvent } from "@/types/canvas";

export const ORCHESTRATION_PIPE_EVENT = "orchestration-pipe-event";

type PipeEventSubscriber = (event: PipeEvent) => void;
const subscribers = new Set<PipeEventSubscriber>();

/** 额外订阅已校验的管道事件（界面插件的 host.layout.onPipeEvent 用），返回取消函数。 */
export function subscribePipeEvents(fn: PipeEventSubscriber): () => void {
  subscribers.add(fn);
  return () => {
    subscribers.delete(fn);
  };
}

export function handlePipeEventPayload(payload: unknown): boolean {
  const event = adaptPipeEventPayload(payload);
  if (!event) return false;
  useCanvasStore.getState().dispatchPipeEvent({ type: "event", event });
  for (const fn of [...subscribers]) {
    try {
      fn(event);
    } catch (cause) {
      console.error("[pipe-event] subscriber failed", cause);
    }
  }
  return true;
}

/** Subscribes only in Tauri; Web builds keep the no-op listenIfTauri fallback. */
export function usePipeEventListener(enabled = true): void {
  useEffect(() => {
    if (!enabled) return;
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void listenIfTauri(ORCHESTRATION_PIPE_EVENT, (runtimeEvent: RuntimeEvent<unknown>) => {
      handlePipeEventPayload(runtimeEvent.payload);
    }).then((cleanup) => {
      if (cancelled) cleanup();
      else unlisten = cleanup;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [enabled]);
}
