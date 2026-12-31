import type { TerminalStatusInfo } from "@/types";
import type { HeavyQueueStatus } from "@/types/settings";
import type { TerminalRowWithWorkspace } from "./workspaceTerminals";
import { resolveSessionTitle } from "./sessionCardModel";

export type TaskResourceKind = "queued" | "memory" | "policy";

export interface TaskResourceSignal {
  sessionId: string;
  title: string;
  queue?: HeavyQueueStatus;
  reason?: string | null;
}

export function collectTaskResourceSignals(
  rows: readonly TerminalRowWithWorkspace[],
  statuses: ReadonlyMap<string, TerminalStatusInfo>,
): Record<TaskResourceKind, TaskResourceSignal[]> {
  const signals: Record<TaskResourceKind, TaskResourceSignal[]> = { queued: [], memory: [], policy: [] };
  const seen = new Set<string>();
  for (const row of rows) {
    if (row.kind !== "terminal") continue;
    for (const sessionId of row.sessionIds ?? (row.primarySessionId ? [row.primarySessionId] : [])) {
      if (seen.has(sessionId)) continue;
      seen.add(sessionId);
      const status = statuses.get(sessionId);
      if (!status || status.status === "exited") continue;
      const signal = { sessionId, title: resolveSessionTitle(row).text };
      const queue = status.heavyQueue;
      if (queue && Number.isSafeInteger(queue.position) && Number.isSafeInteger(queue.total)
        && queue.position > 0 && queue.total >= queue.position) {
        signals.queued.push({ ...signal, queue });
      }
      if (status.jobMemoryWarning) signals.memory.push(signal);
      if (status.resourcePolicy && status.resourcePolicy.outcome !== "applied") {
        signals.policy.push({ ...signal, reason: status.resourcePolicy.reason });
      }
    }
  }
  return signals;
}
