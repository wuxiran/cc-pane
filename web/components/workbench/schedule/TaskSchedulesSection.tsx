// 任务详情面板里的「定时」：规则摘要、下次时间、最近运行，以及立即运行 / 暂停 / 编辑 / 删除。
import { useTranslation } from "react-i18next";
import { Pause, Pencil, Play, Plus, Trash2, Zap } from "lucide-react";
import { Button } from "@/components/ui/button";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { toast } from "@/components/ui/toast";
import { cn } from "@/lib/utils";
import { formatScheduleSummary, shortTime } from "@/lib/workbench/scheduleRules";
import { workbenchScheduleService } from "@/services/workbenchScheduleService";
import type { TaskThread } from "@/types/workbench";
import type { ThreadSchedule, WorkbenchScheduleRun } from "@/types/workbenchSchedule";
import { runWorkbenchAction } from "../workbenchActions";
import { openScheduleDialog } from "./scheduleDialogStore";

const RUNS_SHOWN = 3;

const RUN_TONE: Record<string, string> = {
  failed: "text-[var(--app-status-danger)]",
  missed: "text-[var(--app-status-warning)]",
  skipped_busy: "text-[var(--app-text-tertiary)]",
};

function RunRow({ run, now }: { run: WorkbenchScheduleRun; now: number }) {
  const { t } = useTranslation("workbench");
  return (
    <li className="flex gap-2 text-[length:var(--text-caption)]" data-testid="schedule-run">
      <span className="w-16 shrink-0 tabular-nums text-[var(--app-text-tertiary)]">{shortTime(run.firedAt, now)}</span>
      <span className={cn("min-w-0 truncate text-[var(--app-text-secondary)]", RUN_TONE[run.status])} title={run.detail ?? undefined}>
        {t(`schedule.runStatus.${run.status}`, { defaultValue: run.status })}
        {run.trigger !== "schedule" && ` · ${t(`schedule.triggers.${run.trigger}`, { defaultValue: run.trigger })}`}
      </span>
    </li>
  );
}

function ScheduleRow({ thread, schedule, now }: { thread: TaskThread; schedule: ThreadSchedule; now: number }) {
  const { t, i18n } = useTranslation("workbench");
  const next = shortTime(schedule.nextRunAt, now);
  const status = !schedule.enabled ? t("schedule.paused") : next ? t("schedule.nextRun", { time: next }) : t("schedule.noNext");
  const act = (action: () => Promise<unknown>) => void runWorkbenchAction(action);
  return (
    <li
      className={cn("flex flex-col gap-1 rounded-md border border-[var(--app-border)] px-2 py-1.5", !schedule.enabled && "opacity-60")}
      data-testid="task-schedule"
      data-paused={!schedule.enabled || undefined}
    >
      <div className="flex items-center gap-1">
        <div className="min-w-0 flex-1">
          <div className="truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]">
            {formatScheduleSummary(schedule.rule, schedule.options, t, i18n.language)}
          </div>
          <div className="truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
            {status}
            {schedule.prompt ? ` · ${schedule.prompt}` : ""}
          </div>
        </div>
        <IconTooltipButton
          label={t("schedule.runNow")}
          onClick={() =>
            act(async () => {
              await workbenchScheduleService.runNow(thread.id, schedule.id);
              toast.success(t("schedule.toasts.ran"));
            })
          }
        >
          <Zap className="size-3.5" />
        </IconTooltipButton>
        <IconTooltipButton
          label={schedule.enabled ? t("schedule.pause") : t("schedule.resume")}
          onClick={() => act(() => workbenchScheduleService.setEnabled(thread.id, schedule.id, !schedule.enabled))}
        >
          {schedule.enabled ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
        </IconTooltipButton>
        <IconTooltipButton label={t("schedule.edit")} onClick={() => openScheduleDialog(thread.id, schedule.id)}>
          <Pencil className="size-3.5" />
        </IconTooltipButton>
        <IconTooltipButton label={t("schedule.delete")} onClick={() => act(() => workbenchScheduleService.deleteSchedule(thread.id, schedule.id))}>
          <Trash2 className="size-3.5" />
        </IconTooltipButton>
      </div>
      {schedule.recentRuns.length > 0 && (
        <ul className="flex flex-col gap-0.5" aria-label={t("schedule.recentRuns")}>
          {schedule.recentRuns.slice(0, RUNS_SHOWN).map((run) => (
            <RunRow key={run.id} run={run} now={now} />
          ))}
        </ul>
      )}
    </li>
  );
}

export function TaskSchedulesSection({ thread, now }: { thread: TaskThread; now: number }) {
  const { t } = useTranslation("workbench");
  return (
    <section className="flex flex-col gap-1.5" data-testid="task-schedules">
      <div className="flex items-center justify-between">
        <h4 className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-tertiary)]">
          {t("schedule.section")}
          {thread.schedules.length > 0 && ` · ${thread.schedules.length}`}
        </h4>
        <Button size="sm" variant="ghost" className="h-6 gap-1 px-2 text-[length:var(--text-caption)]" onClick={() => openScheduleDialog(thread.id)}>
          <Plus className="size-3" aria-hidden="true" />
          {t("schedule.add")}
        </Button>
      </div>
      {thread.schedules.length === 0 ? (
        <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("schedule.none")}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {thread.schedules.map((schedule) => (
            <ScheduleRow key={schedule.id} thread={thread} schedule={schedule} now={now} />
          ))}
        </ul>
      )}
    </section>
  );
}
