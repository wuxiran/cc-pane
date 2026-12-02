// 给插件的会话状态源：有人订阅时才盯三个 store（终端状态、注意标记、标签布局），算出快照并去重通知。
import { usePanesStore } from "@/stores";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import type { PluginSessionsSnapshot } from "@/types/plugin";
import { buildSessionsSnapshot, emptyCounts, sameSnapshot, type SessionTabRef } from "./sessionsSnapshot";

const listeners = new Set<() => void>();
let snapshot: PluginSessionsSnapshot = { state: "idle", counts: emptyCounts(), sessions: [] };
let stop: (() => void) | null = null;

function tabOf(sessionId: string): SessionTabRef | null {
  const location = usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId);
  if (!location) return null;
  return { tabId: location.tab.id, title: location.tab.title, projectPath: location.tab.projectPath };
}

function recompute(): void {
  const next = buildSessionsSnapshot(
    useTerminalStatusStore.getState().statusMap,
    useTabAttentionStore.getState().entries,
    tabOf,
  );
  if (sameSnapshot(snapshot, next)) return;
  snapshot = next;
  for (const listener of [...listeners]) listener();
}

function start(): void {
  const unsubs = [
    useTerminalStatusStore.subscribe(recompute),
    useTabAttentionStore.subscribe(recompute),
    usePanesStore.subscribe(recompute),
  ];
  stop = () => unsubs.forEach((unsub) => unsub());
  recompute();
}

export function getSessionsSnapshot(): PluginSessionsSnapshot {
  if (!stop) recompute();
  return snapshot;
}

export function subscribeSessions(listener: () => void): () => void {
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
