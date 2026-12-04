// 任务视图用的最近 TaskBinding（只用来把 worker 标签挂到派发它的 master 下）。
// 只在任务视图激活时拉：进入时一次、task-binding-changed 时（合并抖动）、以及 30s 兜底轮询。
// 不复用 useOrchestratorStore：那份数据跟着编排面板的筛选 / 分页走，这里要不受筛选的全量最近窗口。
import { useEffect, useState } from "react";
import { taskBindingService } from "@/services";
import { listenWebviewIfTauri } from "@/services/runtime";
import { handleErrorSilent } from "@/utils";
import { startVisibleInterval } from "@/utils/visibleInterval";
import type { TaskBinding } from "@/types";

const LIMIT = 200;
const POLL_MS = 30_000;
const DEBOUNCE_MS = 800;
const NONE: TaskBinding[] = [];

export function useRecentTaskBindings(enabled: boolean): TaskBinding[] {
  const [bindings, setBindings] = useState<TaskBinding[]>(NONE);
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const load = () =>
      taskBindingService
        .query({ limit: LIMIT })
        .then((result) => { if (!disposed) setBindings(result.items); })
        .catch((error) => handleErrorSilent(error, "TaskBoardView.bindings"));
    const schedule = () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(load, DEBOUNCE_MS);
    };
    load();
    const stopPolling = startVisibleInterval(load, POLL_MS);
    let unlisten: (() => void) | null = null;
    listenWebviewIfTauri("task-binding-changed", schedule)
      .then((stop) => { if (disposed) stop(); else unlisten = stop; })
      .catch((error) => handleErrorSilent(error, "TaskBoardView.bindings.listen"));
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
      stopPolling();
      unlisten?.();
    };
  }, [enabled]);
  return bindings;
}
