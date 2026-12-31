// 标签定时任务的全局接线，只在主窗口挂一次：同步列表 + 接到点事件并投递。
import { useEffect } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { runTabScheduleFire } from "@/components/tabSchedules/tabScheduleRunner";
import { isTauriRuntime } from "@/services/runtime";
import { tabScheduleService } from "@/services/tabScheduleService";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { handleErrorSilent } from "@/utils/errorHandler";

export function useTabSchedules(): void {
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    const unlisteners: UnlistenFn[] = [];
    const register = (pending: Promise<UnlistenFn>) => pending
      .then((unlisten) => {
        if (disposed) unlisten();
        else unlisteners.push(unlisten);
      })
      .catch((error) => handleErrorSilent(error, "listen for tab schedules"));
    const { refresh } = useTabSchedulesStore.getState();
    // 先听后拉：反过来会漏掉拉取期间的改动
    void register(tabScheduleService.onChanged(() => void refresh())).then(refresh);
    void register(tabScheduleService.onFire((fire) => void runTabScheduleFire(fire)));
    return () => {
      disposed = true;
      for (const unlisten of unlisteners.splice(0)) unlisten();
    };
  }, []);
}
