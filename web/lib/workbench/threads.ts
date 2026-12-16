/**
 * 工作台任务的纯函数（排序、计数、等待时长、老化）。docs/118 §5。
 * 只依赖 `ccpanes.task-thread/1`，不读 store，方便单测。
 */
import type { NeedsYouKind, TaskThread, ThreadSession, WorkbenchState } from "@/types/workbench";

export const MINUTE_MS = 60_000;
export const HOUR_MS = 60 * MINUTE_MS;
export const DAY_MS = 24 * HOUR_MS;

/** 已等超过它变强调色（docs/118 §5） */
export const WAIT_WARN_MINUTES = 10;
/** 已等超过它卡片左边加粗色条 */
export const WAIT_STRONG_MINUTES = 60;
/** 搁置超过它显示「N 天没动」 */
export const STALE_AFTER_MS = DAY_MS;

export type WaitUrgency = "normal" | "warn" | "strong";

export function parseTime(value: string | null | undefined): number | null {
  if (!value) return null;
  const ms = Date.parse(value);
  return Number.isFinite(ms) ? ms : null;
}

/** 从 `since` 到 `now` 过了几分钟（向下取整，不为负）。 */
export function minutesSince(since: string | null | undefined, now: number): number | null {
  const start = parseTime(since);
  if (start === null) return null;
  return Math.max(0, Math.floor((now - start) / MINUTE_MS));
}

export function waitUrgency(minutes: number | null): WaitUrgency {
  if (minutes === null) return "normal";
  if (minutes >= WAIT_STRONG_MINUTES) return "strong";
  if (minutes >= WAIT_WARN_MINUTES) return "warn";
  return "normal";
}

/** 搁置的卡多少天没动（不足 1 天返回 null）。 */
export function staleDays(thread: TaskThread, now: number): number | null {
  if (thread.state !== "parked") return null;
  const touched = parseTime(thread.lastTouchedAt);
  if (touched === null || now - touched < STALE_AFTER_MS) return null;
  return Math.floor((now - touched) / DAY_MS);
}

export interface StateCounts {
  needsYou: number;
  running: number;
  parked: number;
  done: number;
}

export function countByState(threads: readonly TaskThread[]): StateCounts {
  const counts: StateCounts = { needsYou: 0, running: 0, parked: 0, done: 0 };
  for (const thread of threads) {
    if (thread.state === "needs_you") counts.needsYou += 1;
    else if (thread.state === "running") counts.running += 1;
    else if (thread.state === "parked") counts.parked += 1;
    else if (thread.state === "done") counts.done += 1;
  }
  return counts;
}

const KIND_RANK: Record<NeedsYouKind, number> = { permission: 0, reply: 0, error: 1, review: 2 };

/**
 * 「需要你」列表：按种类（等回复/授权 → 报错 → 待验收），同类按等待时长倒序（等得最久的在上）。
 * 父任务因子任务亮起时不重复列出（子任务本身已在列表里）。
 */
export function needsYouQueue(threads: readonly TaskThread[]): TaskThread[] {
  return threads
    .filter((thread) => thread.state === "needs_you" && thread.needsYou && !thread.needsYou.fromChild)
    .slice()
    .sort((a, b) => {
      const kind = KIND_RANK[a.needsYou!.kind] - KIND_RANK[b.needsYou!.kind];
      if (kind !== 0) return kind;
      return (parseTime(a.needsYou!.since) ?? 0) - (parseTime(b.needsYou!.since) ?? 0);
    });
}

/** 显示排序（docs/119 §5）：需要你 → 在跑 → 搁置（最久没碰的在上）→ 完成 → 归档。 */
const STATE_RANK: Record<WorkbenchState, number> = {
  needs_you: 0,
  running: 1,
  parked: 2,
  done: 3,
  archived: 4,
};

export function sortForDisplay(threads: readonly TaskThread[]): TaskThread[] {
  return threads.slice().sort((a, b) => {
    const rank = STATE_RANK[a.state] - STATE_RANK[b.state];
    if (rank !== 0) return rank;
    if (a.state === "needs_you") {
      return (parseTime(a.needsYou?.since) ?? 0) - (parseTime(b.needsYou?.since) ?? 0);
    }
    if (a.state === "parked") {
      return (parseTime(a.lastTouchedAt) ?? 0) - (parseTime(b.lastTouchedAt) ?? 0);
    }
    return (parseTime(b.lastTouchedAt) ?? 0) - (parseTime(a.lastTouchedAt) ?? 0);
  });
}

/** 「带我去」该跳哪个会话：在等你的那个 → 活着的 main → 活着的任意一个。 */
export function targetSession(thread: TaskThread): ThreadSession | null {
  const alive = thread.sessions.filter((session) => session.alive);
  const waiting = thread.needsYou?.sessionId
    ? alive.find((session) => session.sessionId === thread.needsYou!.sessionId)
    : undefined;
  return waiting ?? alive.find((session) => session.role === "main") ?? alive[0] ?? null;
}

/**
 * 卡片上「你：…」那行：你最后对这个任务说的话。标题取自第一句话，聊久了就看不出现在在忙什么。
 * 只说过一句时它就是标题，返回 null 不重复显示。
 */
export function latestPrompt(thread: TaskThread): string | null {
  const session = targetSession(thread) ?? thread.sessions[thread.sessions.length - 1];
  const prompt = session?.lastPrompt?.replace(/\s+/g, " ").trim();
  if (!prompt) return null;
  const title = thread.title.replace(/\s+/g, " ").replace(/(…|\.{3})$/, "").trim();
  return title && prompt.startsWith(title) ? null : prompt;
}

/** 会话都关了时「继续」用哪一段：最近一个带 resumeId 的 main，否则最近一个带 resumeId 的。 */
export function resumableSession(thread: TaskThread): ThreadSession | null {
  const ordered = thread.sessions.slice().reverse();
  return (
    ordered.find((session) => session.role === "main" && session.resumeId) ??
    ordered.find((session) => session.resumeId) ??
    null
  );
}

/** 项目名（路径最后一段）。 */
export function projectName(path: string): string {
  const parts = path.split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** 区域分组键：工作空间名，无工作空间的任务按项目名归组。 */
export function zoneKeyOf(thread: TaskThread): string {
  return thread.project.workspace ? `ws:${thread.project.workspace}` : `project:${projectName(thread.project.path)}`;
}

export function zoneLabelOf(thread: TaskThread): string {
  return thread.project.workspace ?? projectName(thread.project.path);
}

/** 本地搜索：标题、目标、项目名、最后 prompt。 */
export function matchesSearch(thread: TaskThread, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  const haystack = [
    thread.title,
    thread.goal ?? "",
    projectName(thread.project.path),
    thread.project.workspace ?? "",
    ...thread.sessions.map((session) => session.lastPrompt ?? ""),
  ]
    .join("\n")
    .toLowerCase();
  return haystack.includes(needle);
}

/** 可以做 `child` 父任务的候选：顶层、不是自己、自己没有子任务时才能降级。 */
export function parentCandidates(threads: readonly TaskThread[], child: TaskThread): TaskThread[] {
  if (child.relations.children.length > 0) return [];
  return threads.filter(
    (thread) =>
      thread.id !== child.id &&
      !thread.relations.parent &&
      thread.state !== "archived" &&
      thread.id !== child.relations.parent,
  );
}
