import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { TaskThread } from "@/types/workbench";
import {
  WORKBENCH_SCHEDULE_FIRE_EVENT,
  type ScheduleFire,
  type ScheduleOptions,
  type SchedulePreview,
  type ScheduleReportStatus,
  type ScheduleRule,
  type SetWorkbenchScheduleRequest,
} from "@/types/workbenchSchedule";

/** 工作台卡片定时的 invoke 封装。改动类命令都返回更新后的 `ccpanes.task-thread/1`。 */
export const workbenchScheduleService = {
  setSchedule(taskId: string, request: SetWorkbenchScheduleRequest): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_set_schedule", { taskId, request });
  },

  deleteSchedule(taskId: string, scheduleId: string): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_delete_schedule", { taskId, scheduleId });
  },

  /** 暂停（false）/ 恢复（true） */
  setEnabled(taskId: string, scheduleId: string, enabled: boolean): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_set_schedule_enabled", { taskId, scheduleId, enabled });
  },

  runNow(taskId: string, scheduleId: string): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_run_schedule_now", { taskId, scheduleId });
  },

  /** 前端执行完一次触发后回报（launched 之后找到会话可再报一次补 sessionId） */
  reportRun(runId: string, status: ScheduleReportStatus, sessionId?: string | null, detail?: string | null): Promise<void> {
    return invoke<void>("workbench_report_schedule_run", {
      runId,
      status,
      sessionId: sessionId ?? null,
      detail: detail ?? null,
    });
  },

  /** 编辑器实时校验：后端摘要 + 接下来几次（cron 解析只在后端一处） */
  preview(rule: ScheduleRule, options: ScheduleOptions, count = 3): Promise<SchedulePreview> {
    return invoke<SchedulePreview>("workbench_preview_schedule", { rule, options, count });
  },

  onFire(handler: (fire: ScheduleFire) => void): Promise<UnlistenFn> {
    return listen<ScheduleFire>(WORKBENCH_SCHEDULE_FIRE_EVENT, (event) => handler(event.payload));
  },
};
