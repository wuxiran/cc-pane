/**
 * 标签定时任务（docs/127）：到点把一句话 / 一条命令发进某一个终端标签或 Agent 对话标签。
 * 字段与后端 `TabSchedule` 一一对应，契约以 docs/127-tab-schedules.md 为准。
 */
import type { ScheduleOptions, ScheduleRule } from "./workbenchSchedule";

/** 任何来源（界面 / MCP / 手机）改了定时；无负载，收到就重新拉列表 */
export const TAB_SCHEDULES_CHANGED_EVENT = "tab-schedules-changed";
/** 到点，由主窗口投递并回报（payload: TabScheduleFire） */
export const TAB_SCHEDULE_FIRE_EVENT = "tab-schedule-fire";
/** 一个标签最多挂几条 */
export const MAX_TAB_SCHEDULES = 20;

export type TabScheduleKind = "terminal" | "agentChat";
export type TabScheduleRunStatus = "pending" | "sent" | "queued" | "skipped_busy" | "missed" | "failed";
export type TabScheduleReportStatus = "sent" | "busy" | "failed";

export interface TabScheduleRun {
  id: string;
  scheduleId: string;
  tabId: string;
  scheduledFor: string;
  firedAt: string;
  status: TabScheduleRunStatus;
  sessionId?: string | null;
  detail?: string | null;
  /** schedule | catch_up | manual */
  trigger: string;
}

export interface TabSchedule {
  id: string;
  /** 稳定标签 id；对话标签 = chat id */
  tabId: string;
  tabTitle: string | null;
  tabKind: TabScheduleKind;
  /** 分屏标签里指定的那一格；空 = 标签的活动格 */
  paneId: string | null;
  sessionId: string | null;
  projectPath: string | null;
  cliTool: string | null;
  name: string | null;
  prompt: string;
  rule: ScheduleRule;
  /** 后端会把没设的项写成 null，读取处一律按「假值 = 没设」处理 */
  options: ScheduleOptions;
  enabled: boolean;
  nextRunAt: string | null;
  queuedFor: string | null;
  runRequestedAt: string | null;
  lastRunAt: string | null;
  runCount: number;
  /** 非空 = 标签已关闭，定时停着 */
  closedAt: string | null;
  createdBy: string;
  createdAt: string;
  updatedAt: string;
  /** 还会再触发：enabled && !closedAt && (nextRunAt || queuedFor || runRequestedAt) */
  active: boolean;
  /** 中文摘要（MCP 用）；界面用 formatScheduleSummary 本地化 */
  summary: string;
  recentRuns: TabScheduleRun[];
}

export interface SetTabScheduleRequest {
  tabId?: string;
  sessionId?: string | null;
  tabTitle?: string | null;
  tabKind?: TabScheduleKind;
  paneId?: string | null;
  projectPath?: string | null;
  cliTool?: string | null;
  name?: string | null;
  prompt: string;
  rule: ScheduleRule;
  options?: ScheduleOptions;
  enabled?: boolean;
}

export interface TabScheduleFire {
  runId: string;
  scheduleId: string;
  tabId: string;
  paneId: string | null;
  tabKind: TabScheduleKind;
  prompt: string;
}
