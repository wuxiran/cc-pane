/**
 * 卡片定时：编辑草稿 ↔ 请求互转、本地化人话摘要、「下次 10:30」标签。纯函数，单测覆盖。
 * 下一次到期与 cron 校验只在后端算（`workbench_preview_schedule`），这里不重复实现。
 */
import type { TFunction } from "i18next";
import { weekdayLabels } from "@/components/settings/automationsCron";
import type {
  IntervalUnit,
  MissedPolicy,
  OverlapPolicy,
  ScheduleOptions,
  ScheduleRule,
  SetWorkbenchScheduleRequest,
  ThreadSchedule,
} from "@/types/workbenchSchedule";

/** 编辑器里的规则种类：「工作日」是「每周」选周一到周五的快捷方式。 */
export type ScheduleDraftKind = "interval" | "daily" | "workdays" | "weekly" | "monthly" | "once" | "cron";

export const SCHEDULE_DRAFT_KINDS: ScheduleDraftKind[] = ["interval", "daily", "workdays", "weekly", "monthly", "once", "cron"];
export const WORKDAYS = [1, 2, 3, 4, 5];

export interface ScheduleDraft {
  id?: string;
  kind: ScheduleDraftKind;
  every: number;
  unit: IntervalUnit;
  /** interval 只在这几天（空 = 每天） */
  intervalDays: number[];
  times: string[];
  /** weekly 选的星期（0 = 周日） */
  days: number[];
  monthDay: number;
  /** YYYY-MM-DDTHH:MM（本地） */
  onceAt: string;
  cron: string;
  windowOn: boolean;
  windowStart: string;
  windowEnd: string;
  startDate: string;
  endDate: string;
  /** 空串 = 不限 */
  maxRuns: string;
  missed: MissedPolicy;
  overlap: OverlapPolicy;
  /** 空串 = 用卡的目标 / 第一句话 */
  prompt: string;
  enabled: boolean;
}

function pad(value: number): string {
  return String(value).padStart(2, "0");
}

/** 本地时间 → `YYYY-MM-DDTHH:MM`（datetime-local 输入框的格式）。 */
export function toLocalInput(date: Date): string {
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function emptyScheduleDraft(now: Date = new Date()): ScheduleDraft {
  const tomorrow = new Date(now.getTime() + 24 * 3600_000);
  tomorrow.setHours(9, 0, 0, 0);
  return {
    kind: "interval",
    every: 30,
    unit: "minutes",
    intervalDays: [],
    times: ["09:00"],
    days: [1],
    monthDay: 1,
    onceAt: toLocalInput(tomorrow),
    cron: "*/30 9-18 * * 1-5",
    windowOn: false,
    windowStart: "09:00",
    windowEnd: "18:00",
    startDate: "",
    endDate: "",
    maxRuns: "",
    missed: "catch_up",
    overlap: "skip",
    prompt: "",
    enabled: true,
  };
}

function sameDays(a: readonly number[], b: readonly number[]): boolean {
  const left = [...new Set(a)].sort();
  const right = [...new Set(b)].sort();
  return left.length === right.length && left.every((day, index) => day === right[index]);
}

/** 已存的定时 → 编辑草稿。 */
export function draftFromSchedule(schedule: Pick<ThreadSchedule, "id" | "rule" | "options" | "prompt" | "enabled">): ScheduleDraft {
  const draft = emptyScheduleDraft();
  const { rule, options } = schedule;
  draft.id = schedule.id;
  draft.prompt = schedule.prompt ?? "";
  draft.enabled = schedule.enabled;
  switch (rule.kind) {
    case "interval":
      Object.assign(draft, { kind: "interval", every: rule.every, unit: rule.unit, intervalDays: rule.days ?? [] });
      break;
    case "daily":
      Object.assign(draft, { kind: "daily", times: rule.times });
      break;
    case "weekly":
      Object.assign(draft, { kind: sameDays(rule.days, WORKDAYS) ? "workdays" : "weekly", days: rule.days, times: rule.times });
      break;
    case "monthly":
      Object.assign(draft, { kind: "monthly", monthDay: rule.day, times: rule.times });
      break;
    case "once": {
      const at = new Date(rule.at);
      Object.assign(draft, { kind: "once", onceAt: Number.isNaN(at.getTime()) ? rule.at : toLocalInput(at) });
      break;
    }
    case "cron":
      Object.assign(draft, { kind: "cron", cron: rule.expr });
      break;
  }
  if (options.window) Object.assign(draft, { windowOn: true, windowStart: options.window.start, windowEnd: options.window.end });
  draft.startDate = options.startDate ?? "";
  draft.endDate = options.endDate ?? "";
  draft.maxRuns = options.maxRuns ? String(options.maxRuns) : "";
  draft.missed = options.missed ?? "catch_up";
  draft.overlap = options.overlap ?? "skip";
  return draft;
}

function cleanTimes(times: readonly string[]): string[] {
  return [...new Set(times.map((time) => time.trim()).filter(Boolean))].sort();
}

export function ruleFromDraft(draft: ScheduleDraft): ScheduleRule {
  switch (draft.kind) {
    case "interval":
      return { kind: "interval", every: Math.max(1, Math.round(draft.every)), unit: draft.unit, days: [...draft.intervalDays].sort() };
    case "daily":
      return { kind: "daily", times: cleanTimes(draft.times) };
    case "workdays":
      return { kind: "weekly", days: WORKDAYS, times: cleanTimes(draft.times) };
    case "weekly":
      return { kind: "weekly", days: [...new Set(draft.days)].sort(), times: cleanTimes(draft.times) };
    case "monthly":
      return { kind: "monthly", day: draft.monthDay, times: cleanTimes(draft.times) };
    case "once":
      return { kind: "once", at: draft.onceAt };
    case "cron":
      return { kind: "cron", expr: draft.cron.trim() };
  }
}

export function optionsFromDraft(draft: ScheduleDraft): ScheduleOptions {
  const options: ScheduleOptions = { missed: draft.missed, overlap: draft.overlap };
  // 一次性没有「生效时间段 / 起止日期 / 次数」可言
  if (draft.kind === "once") return options;
  if (draft.windowOn) options.window = { start: draft.windowStart, end: draft.windowEnd };
  if (draft.startDate) options.startDate = draft.startDate;
  if (draft.endDate) options.endDate = draft.endDate;
  const max = Number.parseInt(draft.maxRuns, 10);
  if (Number.isFinite(max) && max > 0) options.maxRuns = max;
  return options;
}

export function requestFromDraft(draft: ScheduleDraft): SetWorkbenchScheduleRequest {
  return {
    id: draft.id,
    rule: ruleFromDraft(draft),
    options: optionsFromDraft(draft),
    prompt: draft.prompt.trim() || null,
    enabled: draft.enabled,
  };
}

// ============ 人话摘要 ============

type T = TFunction<"workbench">;

function daysLabel(days: readonly number[] | undefined, t: T, locale: string): string | null {
  const unique = [...new Set(days ?? [])].sort();
  if (unique.length === 0 || unique.length === 7) return null;
  if (sameDays(unique, WORKDAYS)) return t("schedule.summary.workdays");
  if (sameDays(unique, [0, 6])) return t("schedule.summary.weekend");
  const names = weekdayLabels(locale);
  return unique.map((day) => names[day]).join(t("schedule.summary.listSep"));
}

function timesLabel(times: readonly string[], t: T): string {
  return cleanTimes(times).join(t("schedule.summary.listSep"));
}

function ruleLabel(rule: ScheduleRule, t: T, locale: string): string {
  switch (rule.kind) {
    case "interval": {
      const every = t(rule.unit === "hours" ? "schedule.summary.everyHours" : "schedule.summary.everyMinutes", { n: rule.every });
      const days = daysLabel(rule.days, t, locale);
      return days ? `${days} ${every}` : every;
    }
    case "daily":
      return t("schedule.summary.daily", { times: timesLabel(rule.times, t) });
    case "weekly":
      return `${daysLabel(rule.days, t, locale) ?? t("schedule.summary.everyDay")} ${timesLabel(rule.times, t)}`;
    case "monthly":
      return t("schedule.summary.monthly", { day: rule.day, times: timesLabel(rule.times, t) });
    case "once":
      return t("schedule.summary.once", { at: rule.at.replace("T", " ").slice(0, 16) });
    case "cron":
      return t("schedule.summary.cron", { expr: rule.expr.trim() });
  }
}

/** 「工作日 每 30 分钟 · 09:00–18:00」这类本地化摘要。 */
export function formatScheduleSummary(rule: ScheduleRule, options: ScheduleOptions, t: T, locale: string): string {
  const parts = [ruleLabel(rule, t, locale)];
  if (options.window) parts.push(`${options.window.start}–${options.window.end}`);
  if (options.startDate && options.endDate) parts.push(t("schedule.summary.range", { start: options.startDate, end: options.endDate }));
  else if (options.startDate) parts.push(t("schedule.summary.from", { date: options.startDate }));
  else if (options.endDate) parts.push(t("schedule.summary.until", { date: options.endDate }));
  if (options.maxRuns) parts.push(t("schedule.summary.maxRuns", { n: options.maxRuns }));
  return parts.join(" · ");
}

/** 下次时间：今天只写时分，别的日子带上月/日。 */
export function shortTime(value: string | null | undefined, now: number): string | null {
  if (!value) return null;
  const at = new Date(value);
  if (Number.isNaN(at.getTime())) return null;
  const hm = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  return at.toDateString() === new Date(now).toDateString() ? hm : `${at.getMonth() + 1}/${at.getDate()} ${hm}`;
}

/** 卡上最近的一次下次到期（只看启用的）。 */
export function nextScheduledRun(schedules: readonly ThreadSchedule[]): string | null {
  const times = schedules
    .filter((schedule) => schedule.enabled && schedule.nextRunAt)
    .map((schedule) => schedule.nextRunAt as string)
    .sort((a, b) => new Date(a).getTime() - new Date(b).getTime());
  return times[0] ?? null;
}

/** 卡上的定时都停了（暂停或不会再触发）。 */
export function allSchedulesIdle(schedules: readonly ThreadSchedule[]): boolean {
  return schedules.length > 0 && nextScheduledRun(schedules) === null;
}
