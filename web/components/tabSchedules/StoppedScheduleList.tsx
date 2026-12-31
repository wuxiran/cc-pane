// 关标签 / 删布局的确认框里逐条列出会停下的定时。
import { useTranslation } from "react-i18next";
import { formatScheduleSummary, shortTime } from "@/lib/workbench/scheduleRules";
import type { TabSchedule } from "@/types/tabSchedule";

export interface StoppedSchedule {
  tabTitle: string;
  schedule: TabSchedule;
}

export default function StoppedScheduleList({ entries, hint }: { entries: readonly StoppedSchedule[]; hint: string }) {
  const { t, i18n } = useTranslation(["workbench", "tabSchedules"]);
  if (entries.length === 0) return null;
  const now = Date.now();
  return (
    <div className="min-w-0" data-testid="stopped-schedules">
      <p className="mb-1">{t("tabSchedules:closeTitle", { count: entries.length })}</p>
      <ul className="max-h-60 min-w-0 space-y-1.5 overflow-y-auto rounded-md border p-3" style={{ borderColor: "var(--app-border)" }}>
        {entries.map(({ tabTitle, schedule }) => {
          const text = schedule.name || schedule.prompt;
          const next = shortTime(schedule.nextRunAt, now);
          return (
            <li key={schedule.id} className="min-w-0">
              <div className="truncate" title={schedule.prompt}>{text}</div>
              <div className="truncate text-xs" style={{ color: "var(--app-text-tertiary)" }} title={tabTitle}>
                {[formatScheduleSummary(schedule.rule, schedule.options, t, i18n.language), next && t("schedule.nextRun", { time: next }), tabTitle]
                  .filter(Boolean).join(" · ")}
              </div>
            </li>
          );
        })}
      </ul>
      <p className="mt-1 text-xs">{hint}</p>
    </div>
  );
}
