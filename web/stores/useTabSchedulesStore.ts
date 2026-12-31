// 全部标签定时任务的镜像（docs/127）。后端是唯一真源：启动拉一次，收到 changed 事件再拉。
import { create } from "zustand";
import { isTauriRuntime } from "@/services/runtime";
import { tabScheduleService } from "@/services/tabScheduleService";
import type { TabSchedule } from "@/types/tabSchedule";
import { handleErrorSilent } from "@/utils/errorHandler";

interface TabSchedulesState {
  schedules: TabSchedule[];
  /** 重新拉列表。拉取途中又有改动时，结束后再拉一次，绝不停在旧结果上。 */
  refresh: () => Promise<void>;
}

let inFlight: Promise<void> | null = null;
let dirty = false;

export const useTabSchedulesStore = create<TabSchedulesState>((set) => ({
  schedules: [],
  refresh: () => {
    if (!isTauriRuntime()) return Promise.resolve();
    dirty = true;
    inFlight ??= (async () => {
      try {
        while (dirty) {
          dirty = false;
          const schedules = await tabScheduleService.list();
          if (Array.isArray(schedules)) set({ schedules });
        }
      } catch (error) {
        handleErrorSilent(error, "load tab schedules");
      } finally {
        inFlight = null;
      }
    })();
    return inFlight;
  },
}));

/** 这个标签上还会触发的定时。 */
export function activeTabSchedules(
  tabId: string,
  schedules: readonly TabSchedule[] = useTabSchedulesStore.getState().schedules,
): TabSchedule[] {
  return schedules.filter((schedule) => schedule.tabId === tabId && schedule.active);
}

/** 最近的一次下次到期（只看还会触发的）。 */
export function nextTabRun(schedules: readonly TabSchedule[]): string | null {
  let next: string | null = null;
  for (const { active, nextRunAt } of schedules) {
    if (active && nextRunAt && (!next || Date.parse(nextRunAt) < Date.parse(next))) next = nextRunAt;
  }
  return next;
}
