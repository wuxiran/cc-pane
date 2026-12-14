/** 稍后提醒（docs/118 §7.1 卡片右键「稍后提醒」）：到点前任务算搁置，不进「需要你」。 */
import type { TaskThread, ThreadSession } from "@/types/workbench";

export const SNOOZE_MORNING_HOUR = 9;

export type SnoozeChoice = "hour" | "morning";

/** 1 小时后 / 明早 9 点（本地时间）。 */
export function snoozeUntil(choice: SnoozeChoice, now: Date = new Date()): string {
  if (choice === "hour") return new Date(now.getTime() + 60 * 60 * 1000).toISOString();
  const morning = new Date(now);
  morning.setDate(morning.getDate() + 1);
  morning.setHours(SNOOZE_MORNING_HOUR, 0, 0, 0);
  return morning.toISOString();
}

export function snoozedUntil(thread: TaskThread, now: number = Date.now()): Date | null {
  if (!thread.snoozeUntil) return null;
  const at = new Date(thread.snoozeUntil);
  return Number.isFinite(at.getTime()) && at.getTime() > now ? at : null;
}

/** 还在这个任务上的会话段（能拆出 / 移走的）：活着、段没结束。 */
export function currentSessions(thread: TaskThread): ThreadSession[] {
  return thread.sessions.filter((session) => session.alive && session.range.to === null);
}
