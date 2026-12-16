// 「需要你」清单：工作台任务里等你的，加上没挂到任务上、但正停在提问上的会话。
// 通知面板的置顶区与状态栏铃铛共用，所以两处的数量一定一致。
import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import { needsYouQueue } from "@/lib/workbench/threads";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskThread } from "@/types/workbench";

export type PendingItem =
  | { key: string; thread: TaskThread; sessionId: string | null }
  | { key: string; thread: null; sessionId: string };

export function collectPendingItems(
  threads: readonly TaskThread[],
  waitingSessionIds: readonly string[],
): PendingItem[] {
  const queue = needsYouQueue(threads);
  const covered = new Set(
    queue.flatMap((thread) => [
      ...thread.sessions.map((session) => session.sessionId),
      ...(thread.needsYou?.sessionId ? [thread.needsYou.sessionId] : []),
    ]),
  );
  return [
    ...waitingSessionIds
      .filter((id) => !covered.has(id))
      .map((id): PendingItem => ({ key: `session:${id}`, thread: null, sessionId: id })),
    ...queue.map(
      (thread): PendingItem => ({ key: `task:${thread.id}`, thread, sessionId: thread.needsYou?.sessionId ?? null }),
    ),
  ];
}

export function usePendingItems(): PendingItem[] {
  const threads = useWorkbenchStore((s) => s.threads);
  const waiting = useTerminalStatusStore(
    useShallow((s) => [...s.statusMap.values()].filter((i) => i.status === "waitingInput").map((i) => i.sessionId)),
  );
  return useMemo(() => collectPendingItems(threads, waiting), [threads, waiting]);
}
