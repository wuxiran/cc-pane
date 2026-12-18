/**
 * 工作台卡片定时（`TaskThread.schedules[]`）。
 * 与 `cc-panes-core/src/models/workbench_schedule.rs` 一一对应——改一边必须改另一边。
 */

/** 定时触发后后端发给前端执行的事件（payload: ScheduleFire） */
export const WORKBENCH_SCHEDULE_FIRE_EVENT = "workbench-schedule-fire";

export type IntervalUnit = "minutes" | "hours";

/** 星期一律 0 = 周日 … 6 = 周六；时间 HH:MM（本地） */
export type ScheduleRule =
  | { kind: "interval"; every: number; unit: IntervalUnit; days?: number[] }
  | { kind: "daily"; times: string[] }
  | { kind: "weekly"; days: number[]; times: string[] }
  | { kind: "monthly"; day: number; times: string[] }
  /** 本地时间 YYYY-MM-DDTHH:MM 或 RFC 3339 */
  | { kind: "once"; at: string }
  /** 5 字段 cron，周 0/7 = 周日 */
  | { kind: "cron"; expr: string };

export type ScheduleRuleKind = ScheduleRule["kind"];
export type MissedPolicy = "catch_up" | "skip";
export type OverlapPolicy = "skip" | "queue" | "new_session";

export interface ScheduleOptions {
  window?: { start: string; end: string };
  startDate?: string;
  endDate?: string;
  maxRuns?: number;
  missed?: MissedPolicy;
  overlap?: OverlapPolicy;
}

export type ScheduleRunStatus = "pending" | "sent" | "launched" | "queued" | "skipped_busy" | "missed" | "failed";

export interface WorkbenchScheduleRun {
  id: string;
  scheduleId: string;
  taskId: string;
  scheduledFor: string;
  firedAt: string;
  status: ScheduleRunStatus;
  action: "send" | "launch" | null;
  sessionId: string | null;
  detail: string | null;
  /** manual | schedule | catch_up */
  trigger: string;
}

export interface ThreadSchedule {
  id: string;
  taskId: string;
  rule: ScheduleRule;
  options: ScheduleOptions;
  prompt: string | null;
  enabled: boolean;
  nextRunAt: string | null;
  runCount: number;
  queuedFor: string | null;
  anchorAt: string;
  lastRunAt: string | null;
  createdAt: string;
  updatedAt: string;
  /** 后端的人话摘要（中文，MCP 用；界面用 formatScheduleSummary 本地化） */
  summary: string;
  recentRuns: WorkbenchScheduleRun[];
}

export interface SetWorkbenchScheduleRequest {
  /** 为空 = 新建 */
  id?: string;
  rule: ScheduleRule;
  options: ScheduleOptions;
  prompt?: string | null;
  enabled?: boolean;
}

export interface SchedulePreview {
  summary: string;
  /** RFC 3339 */
  next: string[];
}

export interface ScheduleFire {
  runId: string;
  scheduleId: string;
  taskId: string;
  action: "send" | "launch";
  sessionId: string | null;
  prompt: string;
  cli: string | null;
  projectPath: string;
  workspaceName: string | null;
}

export type ScheduleReportStatus = "sent" | "launched" | "failed" | "missed";
