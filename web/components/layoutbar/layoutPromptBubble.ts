// 布局气泡挑哪个会话：一个布局有多个会话时，只显示最需要你的那个，
// 优先级 等你输入 > 出错 > 做完没看 > 运行中；其余算进 +N。纯函数，便于单测。
import { collectTerminalSessionIdsWithSaved, collectTerminalTabs } from "@/lib/paneSessions";
import type { PaneNode, TerminalStatusInfo, TerminalStatusType } from "@/types";
import type { UnseenKind } from "@/stores/useSessionPromptStore";

export type BubbleTone = "waiting" | "failed" | "done" | "running";

export interface LayoutBubble {
  sessionId: string;
  tone: BubbleTone;
  prompt: string | null;
  /** 同布局里另外几个也值得提醒的会话数。 */
  others: number;
  /** 会话、状态、输入任一变化都会变；点掉气泡时记下它。 */
  signature: string;
}

const TONE_RANK: Record<BubbleTone, number> = { waiting: 0, failed: 1, done: 2, running: 3 };

export const RUNNING_BUBBLE_STATUSES: ReadonlySet<TerminalStatusType> = new Set([
  "thinking",
  "toolRunning",
  "compacting",
  "active",
]);

/** 只有 agent 才会进的忙碌态；普通 shell 有输出只会是 active。 */
export const AGENT_BUSY_STATUSES: ReadonlySet<TerminalStatusType> = new Set([
  "thinking",
  "toolRunning",
  "compacting",
]);

export function sessionTone(
  status: TerminalStatusType | undefined,
  unseen: UnseenKind | undefined,
): BubbleTone | null {
  if (status === "waitingInput") return "waiting";
  if (status === "error" || unseen === "failed") return "failed";
  if (status && RUNNING_BUBBLE_STATUSES.has(status)) return "running";
  if (unseen === "done") return "done";
  return null;
}

export function layoutSessionIds(rootPane: PaneNode): string[] {
  return [...new Set(collectTerminalTabs(rootPane).flatMap(collectTerminalSessionIdsWithSaved))];
}

export function pickLayoutBubble(
  rootPane: PaneNode,
  statusMap: Map<string, TerminalStatusInfo>,
  prompts: Record<string, string>,
  unseen: Record<string, UnseenKind>,
  /** 只考虑这些状态（缺省全部）。 */
  tones?: ReadonlySet<BubbleTone>,
): LayoutBubble | null {
  const candidates: { sessionId: string; tone: BubbleTone; updatedAt: number }[] = [];
  for (const sessionId of layoutSessionIds(rootPane)) {
    const info = statusMap.get(sessionId);
    const tone = sessionTone(info?.status, unseen[sessionId]);
    // 普通 shell 刷输出（active）不算「在干活」：没有输入记录又不是 agent 忙碌态就不提醒
    const quietShell =
      tone === "running" && !prompts[sessionId] && !(info && AGENT_BUSY_STATUSES.has(info.status));
    if (tone && !quietShell && (!tones || tones.has(tone))) candidates.push({ sessionId, tone, updatedAt: info?.updatedAt ?? 0 });
  }
  if (candidates.length === 0) return null;
  // 同级里取最近有变化的那个
  candidates.sort((a, b) => TONE_RANK[a.tone] - TONE_RANK[b.tone] || b.updatedAt - a.updatedAt);
  const top = candidates[0];
  const prompt = prompts[top.sessionId] ?? null;
  return {
    sessionId: top.sessionId,
    tone: top.tone,
    prompt,
    others: candidates.length - 1,
    signature: `${top.sessionId}|${top.tone}|${prompt ?? ""}`,
  };
}
