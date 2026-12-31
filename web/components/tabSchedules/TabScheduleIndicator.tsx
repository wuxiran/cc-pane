import { Clock } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { shortTime } from "@/lib/workbench/scheduleRules";
import { activeTabSchedules, nextTabRun, useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { useTabScheduleDialogStore } from "./tabScheduleDialogStore";

/** 标签上的小时钟：有还会触发的定时才画，悬浮看下次时间，点开弹窗。 */
export default function TabScheduleIndicator({ tabId }: { tabId: string }) {
  const { t } = useTranslation("tabSchedules");
  const active = useTabSchedulesStore(useShallow((s) => activeTabSchedules(tabId, s.schedules)));
  if (active.length === 0) return null;
  const time = shortTime(nextTabRun(active), Date.now());
  const label = time ? t("indicator", { count: active.length, time }) : t("indicatorNoTime", { count: active.length });
  return (
    <button
      type="button"
      data-testid="tab-schedule-indicator"
      aria-label={label}
      title={label}
      className="flex size-4 shrink-0 items-center justify-center rounded text-[var(--app-accent)] hover:bg-[var(--app-hover)]"
      onPointerDown={(event) => event.stopPropagation()}
      onDoubleClick={(event) => event.stopPropagation()}
      onClick={(event) => {
        event.stopPropagation();
        useTabScheduleDialogStore.getState().open(tabId);
      }}
    >
      <Clock className="size-3" aria-hidden="true" />
    </button>
  );
}
