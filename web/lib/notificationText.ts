// 通知正文的显示口径。后端内置通知拿不到真实内容时会塞一句英文占位（系统通知必须有正文），
// 应用内标题已经把意思说完了，这些占位不再显示。
import type { NotificationRecord } from "@/stores/useNotificationStore";

const PLACEHOLDER_BODIES: ReadonlySet<string> = new Set([
  "Terminal is waiting for input confirmation",
  "Claude finished this turn",
  "Session exited normally",
  "Session exited with an error",
]);

/** 有信息量的正文；占位文案与空串返回 null。 */
export function notificationBody(record: Pick<NotificationRecord, "body">): string | null {
  const body = record.body?.trim();
  return body && !PLACEHOLDER_BODIES.has(body) ? body : null;
}

/** 某会话最近一次「等你输入」时屏幕上的原话（通知新的在前）。 */
export function waitingDetail(notifications: readonly NotificationRecord[], sessionId: string): string | null {
  const latest = notifications.find((item) => item.sessionId === sessionId && item.kind === "waiting_input");
  return latest ? notificationBody(latest) : null;
}
