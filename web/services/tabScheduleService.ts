import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { listenIfTauri } from "@/services/runtime";
import {
  TAB_SCHEDULE_FIRE_EVENT,
  TAB_SCHEDULES_CHANGED_EVENT,
  type SetTabScheduleRequest,
  type TabSchedule,
  type TabScheduleFire,
  type TabScheduleReportStatus,
  type TabScheduleRun,
} from "@/types/tabSchedule";

/** 标签定时任务的 invoke 封装（docs/127 §4）。只有桌面端有这些命令，调用方先判 isTauriRuntime。 */
export const tabScheduleService = {
  list(tabId?: string): Promise<TabSchedule[]> {
    return invoke<TabSchedule[]>("tab_schedule_list", tabId === undefined ? {} : { tabId });
  },

  create(request: SetTabScheduleRequest): Promise<TabSchedule> {
    return invoke<TabSchedule>("tab_schedule_create", { request });
  },

  /** 整条替换 name / prompt / rule / options；目标标签不变 */
  update(id: string, request: SetTabScheduleRequest): Promise<TabSchedule> {
    return invoke<TabSchedule>("tab_schedule_update", { id, request });
  },

  setEnabled(id: string, enabled: boolean): Promise<TabSchedule> {
    return invoke<TabSchedule>("tab_schedule_set_enabled", { id, enabled });
  },

  /** 只是登记，后端下一跳（10 秒内）执行 */
  runNow(id: string): Promise<TabSchedule> {
    return invoke<TabSchedule>("tab_schedule_run_now", { id });
  },

  delete(id: string): Promise<void> {
    return invoke<void>("tab_schedule_delete", { id });
  },

  runs(id: string): Promise<TabScheduleRun[]> {
    return invoke<TabScheduleRun[]>("tab_schedule_runs", { id });
  },

  tabsClosed(tabIds: string[]): Promise<void> {
    return invoke<void>("tab_schedule_tabs_closed", { tabIds });
  },

  /** 恢复旧标签的定时并改绑到新标签；两个 id 可以相同 */
  tabReopened(oldTabId: string, newTabId: string): Promise<void> {
    return invoke<void>("tab_schedule_tab_reopened", { oldTabId, newTabId });
  },

  report(runId: string, status: TabScheduleReportStatus, sessionId?: string | null, detail?: string | null): Promise<void> {
    return invoke<void>("tab_schedule_report", {
      runId,
      status,
      sessionId: sessionId ?? null,
      detail: detail ?? null,
    });
  },

  onChanged(handler: () => void): Promise<UnlistenFn> {
    return listenIfTauri<null>(TAB_SCHEDULES_CHANGED_EVENT, () => handler());
  },

  onFire(handler: (fire: TabScheduleFire) => void): Promise<UnlistenFn> {
    return listenIfTauri<TabScheduleFire>(TAB_SCHEDULE_FIRE_EVENT, (event) => handler(event.payload));
  },
};
