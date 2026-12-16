// 通知卡片窗口的纯函数：叠放上限、卡片 → NotificationRecord 适配、元信息拼装、耗时格式化。
import type { SessionDirectoryEntry } from "@/ccchan/types";
import type { NotifyPopupCard } from "@/services/notifyPopupService";
import type { NotificationRecord } from "@/stores/useNotificationStore";
import { promptForTurn } from "@/lib/notificationPrompt";

/** 窗口里最多叠放的卡片数，多出的折叠成「还有 N 条」。 */
export const MAX_VISIBLE_CARDS = 4;
/** 回复成功后卡片停留多久再自动关闭（展示「已回传」）。 */
export const RESPONDED_DISMISS_MS = 3_000;

export function splitVisibleCards<T>(cards: readonly T[], max = MAX_VISIBLE_CARDS): {
  visible: T[];
  hiddenCount: number;
} {
  const limit = Math.max(1, Math.floor(max));
  return { visible: cards.slice(0, limit), hiddenCount: Math.max(0, cards.length - limit) };
}

/** 45s / 3m12s / 1h05m；非法或负值返回 null（不显示）。 */
export function formatDuration(ms: number | null | undefined): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) return null;
  const totalSeconds = Math.round(ms / 1000);
  if (totalSeconds < 60) return `${totalSeconds}s`;
  const totalMinutes = Math.floor(totalSeconds / 60);
  if (totalMinutes < 60) {
    const seconds = totalSeconds % 60;
    return seconds === 0 ? `${totalMinutes}m` : `${totalMinutes}m${String(seconds).padStart(2, "0")}s`;
  }
  const hours = Math.floor(totalMinutes / 60);
  return `${hours}h${String(totalMinutes % 60).padStart(2, "0")}m`;
}

/**
 * 卡片适配成通知卡骨架认识的 NotificationRecord。kind 保持后端原值（决定图标 / 配色），
 * 等待输入类标 requiresInput。
 */
export function toNotificationRecord(
  card: NotifyPopupCard,
  respondedAt?: number,
  lastPrompt?: string,
): NotificationRecord {
  return {
    id: card.id,
    kind: card.kind,
    title: card.title,
    body: card.body ?? undefined,
    timestamp: card.timestamp,
    sessionId: card.sessionId,
    requiresInput: card.category === "waiting" ? true : undefined,
    inputPlaceholder: card.inputPlaceholder ?? undefined,
    read: false,
    respondedAt,
    lastPrompt,
  };
}

/**
 * 这张卡那一轮的「你的输入」。轮次开始优先用卡片自带耗时反推（后端口径，与目录何时到无关），
 * 没有耗时才用目录里的最近一轮开始（且必须不晚于卡片时刻）。输入时刻须落在这一轮之内。
 */
export function cardTurnPrompt(
  card: NotifyPopupCard,
  entry: SessionDirectoryEntry | undefined,
): string | undefined {
  if (!entry?.lastPrompt) return undefined;
  const fromDuration = typeof card.durationMs === "number" && card.durationMs >= 0
    ? card.timestamp - card.durationMs
    : undefined;
  const fromDirectory = entry.turnStartedAt != null && entry.turnStartedAt <= card.timestamp
    ? entry.turnStartedAt
    : undefined;
  return promptForTurn(entry.lastPrompt, entry.lastPromptAt, fromDuration ?? fromDirectory, card.timestamp);
}

/**
 * 卡片标题：任务标题（与侧栏 / 任务球同一套命名，来自主窗口会话目录）；
 * 目录还没到时退回会话 id 前缀，不编造标题。
 */
export function cardTaskTitle(card: NotifyPopupCard, entry: SessionDirectoryEntry | undefined): string {
  const title = entry?.title?.trim();
  return title || card.sessionId.slice(0, 8);
}

/**
 * 有「你的输入」时标题改成「状态 · 项目 (CLI)」——输入那一行已经说明了在做什么，
 * 任务标题让位；没有项目名时仍用任务标题。返回标题里状态之后的部分。
 */
export function cardHeadingSubject(
  card: NotifyPopupCard,
  entry: SessionDirectoryEntry | undefined,
  hasPrompt: boolean,
): string {
  const project = entry?.projectName?.trim();
  if (!hasPrompt || !project) return cardTaskTitle(card, entry);
  return entry?.cli ? `${project} (${entry.cli})` : project;
}

/** 元信息片段：项目名 · CLI · 耗时（有才显示；项目 / CLI 已进标题时省略）。 */
export function cardMetaParts(
  card: NotifyPopupCard,
  entry: SessionDirectoryEntry | undefined,
  formatDurationLabel: (value: string) => string,
  projectInHeading = false,
): string[] {
  const parts: string[] = [];
  if (!projectInHeading) {
    if (entry?.projectName) parts.push(entry.projectName);
    if (entry?.cli) parts.push(entry.cli);
  }
  const duration = formatDuration(card.durationMs);
  if (duration) parts.push(formatDurationLabel(duration));
  return parts;
}

/**
 * 是否给回复框：会话还活着（在主窗口会话目录里）才给。完成 / 等待输入 / 失败都可以
 * 继续提问——失败多半是 API 报错，CLI 仍在等下一句。
 */
export function canReply(entry: SessionDirectoryEntry | undefined): boolean {
  return Boolean(entry);
}
