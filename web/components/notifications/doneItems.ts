// 「任务完成」清单：在别处做完 / 出错、你还没看过的会话（来自布局条原先的绿 / 红气泡）。纯函数，便于单测。
import type { TerminalStatusInfo } from "@/types";
import type { UnseenKind } from "@/stores/useSessionPromptStore";

export interface DoneItem {
  sessionId: string;
  kind: UnseenKind;
  prompt: string | null;
  at: number;
}

export function collectDoneItems(
  unseen: Record<string, UnseenKind>,
  statusMap: ReadonlyMap<string, TerminalStatusInfo>,
  prompts: Record<string, string>,
  exclude: ReadonlySet<string>,
): DoneItem[] {
  return Object.entries(unseen)
    .filter(([sessionId]) => !exclude.has(sessionId) && statusMap.get(sessionId)?.status !== "waitingInput")
    .map(([sessionId, kind]) => ({
      sessionId,
      kind,
      prompt: prompts[sessionId] ?? null,
      at: statusMap.get(sessionId)?.updatedAt ?? 0,
    }))
    .sort((a, b) => b.at - a.at);
}
