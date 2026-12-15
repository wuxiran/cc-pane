import { useEffect, useRef } from "react";
import { mcpService } from "@/services/mcpService";
import { taskQueueService } from "@/services/taskQueueService";
import { useTaskQueueStore } from "@/stores/useTaskQueueStore";
import { startVisibleInterval } from "@/utils/visibleInterval";

// A desktop handover can change ownership without a local status event.
// Only open or non-empty queues need periodic repair of a missed last item.
export const QUEUE_REFRESH_MS = 10_000;

const watchers = new Set<() => void>();
let unsubscribe: (() => void) | undefined;

function onHostReady(refresh: () => void) {
  watchers.add(refresh);
  if (watchers.size === 1) {
    let disposed = false;
    let stop: (() => void) | undefined;
    unsubscribe = () => {
      disposed = true;
      stop?.();
    };
    void mcpService.onOrchestratorStatusChanged((status) => {
      if (!disposed && status.lifecycle === "ready") watchers.forEach((reload) => reload());
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch(() => undefined);
  }
  return () => {
    watchers.delete(refresh);
    if (!watchers.size) {
      unsubscribe?.();
      unsubscribe = undefined;
    }
  };
}

export function useTaskQueueRefresh(sessionId: string, open: boolean, hasItems: boolean) {
  const refreshRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    let disposed = false;
    let reading = false;
    let again = false;
    const read = async (initial: boolean) => {
      if (reading) {
        again = true;
        return;
      }
      reading = true;
      try {
        if (initial) {
          await useTaskQueueStore.getState().load(sessionId);
        } else {
          // A background read must not clear a pending mutation or show a
          // connection error in place of the last known queue during handover.
          await useTaskQueueStore.getState().initialize();
          if (disposed) return;
          const fresh = await taskQueueService.get(sessionId);
          const store = useTaskQueueStore.getState();
          if (disposed || fresh.sessionId !== sessionId || store.mutatingSessions.has(sessionId)) return;
          const current = store.snapshots.get(sessionId);
          if (current && current.revision === fresh.revision
            && current.state === fresh.state && current.reason === fresh.reason
            && current.unattendedSupported === fresh.unattendedSupported
            && current.items.length === fresh.items.length) return;
          store.applySnapshot(fresh);
        }
      } catch {
        // The initial load records its own error. A later signal retries reads.
      } finally {
        reading = false;
        if (!disposed && again) {
          again = false;
          void read(false);
        }
      }
    };
    const refresh = () => { if (!document.hidden) void read(false); };
    const claimLost = (event: Event) => {
      if ((event as CustomEvent<{ sessionId: string }>).detail?.sessionId === sessionId) refresh();
    };
    refreshRef.current = refresh;
    const stopWatching = onHostReady(refresh);
    window.addEventListener("online", refresh);
    window.addEventListener("focus", refresh);
    window.addEventListener("cc-panes:terminal-claim-lost", claimLost);
    document.addEventListener("visibilitychange", refresh);
    void read(true);
    return () => {
      disposed = true;
      refreshRef.current = null;
      stopWatching();
      window.removeEventListener("online", refresh);
      window.removeEventListener("focus", refresh);
      window.removeEventListener("cc-panes:terminal-claim-lost", claimLost);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [sessionId]);

  useEffect(() => {
    if (open) refreshRef.current?.();
  }, [open, sessionId]);

  const watch = open || hasItems;
  useEffect(() => {
    if (watch) return startVisibleInterval(() => refreshRef.current?.(), QUEUE_REFRESH_MS);
  }, [watch, sessionId]);
}
