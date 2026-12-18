// 全局只挂一次：接后端的定时触发，交给 runScheduleFire 发进会话或开新会话。
import { useEffect, useRef } from "react";
import { workbenchScheduleService } from "@/services/workbenchScheduleService";
import { runScheduleFire } from "@/components/workbench/scheduleRunner";
import type { OpenTerminalOptions } from "@/types";

export function useWorkbenchScheduleRunner(openTerminal: (opts: OpenTerminalOptions) => void): void {
  const ref = useRef(openTerminal);
  ref.current = openTerminal;
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    workbenchScheduleService
      .onFire((fire) => void runScheduleFire(fire, (opts) => ref.current(opts)))
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch((error) => console.warn("[workbench] schedule listener unavailable:", error));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
}
