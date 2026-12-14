/**
 * 「看过」判定（docs/118 §5 待验收）：一轮结束后用户还没看过它的窗格 = 待验收；
 * 用户把这个会话的窗格放在前台，就算看过了。
 */
import type { PaneNode, Tab } from "@/types";
import type { TaskThread, ThreadSession } from "@/types/workbench";
import { activeTerminalLeaf } from "@/lib/paneSessions";
import { findPane } from "@/lib/paneTree";
import { parseTime } from "./threads";

/** 这一轮结束后还没看过。 */
export function isUnseen(session: Pick<ThreadSession, "lastTurnEndAt" | "lastSeenAt">): boolean {
  const ended = parseTime(session.lastTurnEndAt);
  if (ended === null) return false;
  const seen = parseTime(session.lastSeenAt);
  return seen === null || ended > seen;
}

/** 当前布局里聚焦窗格的活跃终端会话。 */
export function focusedSessionId(rootPane: PaneNode, activePaneId: string): string | null {
  const pane = findPane(rootPane, activePaneId);
  if (!pane || pane.type !== "panel") return null;
  const tab: Tab | undefined = pane.tabs.find((item) => item.id === pane.activeTabId);
  if (!tab) return null;
  return activeTerminalLeaf(tab)?.sessionId ?? tab.sessionId ?? null;
}

/**
 * 需要上报「看过」的那一轮：返回去重键（会话 + 轮次结束时间），不需要上报返回 null。
 * 同一轮只上报一次，避免每次重拉都打一遍后端。
 */
export function seenReportKey(threads: readonly TaskThread[], sessionId: string | null): string | null {
  if (!sessionId) return null;
  for (const thread of threads) {
    const session = thread.sessions.find((item) => item.sessionId === sessionId && item.range.to === null);
    if (session && isUnseen(session)) return `${sessionId}@${session.lastTurnEndAt}`;
  }
  return null;
}
