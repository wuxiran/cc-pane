import { useEffect, useState } from "react";
import { workbenchScheduleService } from "@/services/workbenchScheduleService";
import type { ScheduleOptions, ScheduleRule } from "@/types/workbenchSchedule";

export interface SchedulePreviewState {
  next: string[];
  error: string | null;
  loading: boolean;
}

const DEBOUNCE_MS = 250;

/** 后端实时校验 + 接下来 3 次（cron 解析只在后端）。规则变了 250ms 后再问。 */
export function useSchedulePreview(rule: ScheduleRule, options: ScheduleOptions, enabled = true): SchedulePreviewState {
  const key = JSON.stringify([rule, options]);
  const [state, setState] = useState<SchedulePreviewState>({ next: [], error: null, loading: enabled });
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    setState((current) => ({ ...current, loading: true }));
    const timer = setTimeout(() => {
      const [currentRule, currentOptions] = JSON.parse(key) as [ScheduleRule, ScheduleOptions];
      workbenchScheduleService
        .preview(currentRule, currentOptions, 3)
        .then((preview) => !cancelled && setState({ next: preview.next, error: null, loading: false }))
        .catch((error) => {
          if (cancelled) return;
          const message = error instanceof Error ? error.message : typeof error === "string" ? error : (error as { message?: string })?.message ?? String(error);
          setState({ next: [], error: message, loading: false });
        });
    }, DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [key, enabled]);
  return state;
}
