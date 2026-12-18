// 卡片右上角的定时徽标：「⏰ 下次 10:30」；全部暂停 / 不会再触发时变灰。
import { useTranslation } from "react-i18next";
import { Clock } from "lucide-react";
import { cn } from "@/lib/utils";
import { allSchedulesIdle, formatScheduleSummary, nextScheduledRun, shortTime } from "@/lib/workbench/scheduleRules";
import type { ThreadSchedule } from "@/types/workbenchSchedule";

export function ScheduleBadge({ schedules, now }: { schedules: readonly ThreadSchedule[]; now: number }) {
  const { t, i18n } = useTranslation("workbench");
  if (schedules.length === 0) return null;
  const idle = allSchedulesIdle(schedules);
  const next = shortTime(nextScheduledRun(schedules), now);
  const allPaused = schedules.every((schedule) => !schedule.enabled);
  const summary = schedules.map((schedule) => formatScheduleSummary(schedule.rule, schedule.options, t, i18n.language)).join("\n");
  return (
    <span
      className={cn(
        "flex items-center gap-0.5 text-[length:var(--text-micro)] tabular-nums",
        idle ? "text-[var(--app-text-tertiary)] opacity-60" : "text-[var(--app-accent)]",
      )}
      data-testid="workbench-card-schedule"
      data-paused={idle || undefined}
      title={t("schedule.badgeLabel", { summary })}
    >
      <Clock className="size-3" aria-hidden="true" />
      {idle ? (allPaused ? t("schedule.paused") : t("schedule.noNext")) : next ? t("schedule.nextRun", { time: next }) : null}
    </span>
  );
}
