// 列表里的一条标签定时：摘要、下次时间、最近运行，以及立即运行 / 暂停 / 编辑 / 删除。
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Pause, Pencil, Play, Trash2, Zap } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { toast } from "@/components/ui/toast";
import { cn } from "@/lib/utils";
import { collectTerminalLeaves } from "@/lib/paneSessions";
import { formatScheduleSummary, shortTime } from "@/lib/workbench/scheduleRules";
import { tabScheduleService } from "@/services/tabScheduleService";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import type { Tab } from "@/types";
import type { TabSchedule, TabScheduleRun } from "@/types/tabSchedule";
import { handleError } from "@/utils/errorHandler";
import { agentCliOf } from "./tabScheduleTarget";

const RUN_TONE: Partial<Record<TabScheduleRun["status"], string>> = {
  failed: "text-[var(--app-status-danger)]",
  missed: "text-[var(--app-status-warning)]",
  skipped_busy: "text-[var(--app-text-tertiary)]",
};

function RunRow({ run, now }: { run: TabScheduleRun; now: number }) {
  const { t } = useTranslation(["tabSchedules", "workbench"]);
  const parts = [t(`runStatus.${run.status}`, { defaultValue: run.status })];
  if (run.trigger === "manual" || run.trigger === "catch_up") parts.push(t(`workbench:schedule.triggers.${run.trigger}`));
  if (run.detail) parts.push(run.detail);
  const text = parts.join(" · ");
  return (
    <li className="flex gap-2 text-[length:var(--text-caption)]" data-testid="tab-schedule-run">
      <span className="w-20 shrink-0 tabular-nums text-[var(--app-text-tertiary)]">{shortTime(run.firedAt, now)}</span>
      <span className={cn("min-w-0 truncate text-[var(--app-text-secondary)]", RUN_TONE[run.status])} title={text}>{text}</span>
    </li>
  );
}

export default function TabScheduleRow({ tab, schedule, now, onEdit }: { tab: Tab; schedule: TabSchedule; now: number; onEdit: () => void }) {
  const { t, i18n } = useTranslation(["workbench", "tabSchedules"]);
  const [busy, setBusy] = useState(false);
  const next = shortTime(schedule.nextRunAt, now);
  const status = schedule.runRequestedAt ? t("tabSchedules:runRequested")
    : !schedule.enabled ? t("schedule.paused")
      : schedule.queuedFor ? t("tabSchedules:queued")
        : next ? t("schedule.nextRun", { time: next }) : t("schedule.noNext");
  const leaves = collectTerminalLeaves(tab.terminalRootPane);
  const leafIndex = schedule.paneId ? leaves.findIndex((leaf) => leaf.id === schedule.paneId) : -1;
  const pane = !schedule.paneId ? null
    : leafIndex < 0 ? t("tabSchedules:paneMissing")
      : leaves.length < 2 ? null : t("tabSchedules:paneOption", { index: leafIndex + 1, kind: agentCliOf(tab, leaves[leafIndex]) ?? t("tabSchedules:shell") });

  const act = async (context: string, action: () => Promise<unknown>, done?: string) => {
    setBusy(true);
    try {
      await action();
      if (done) toast.success(done);
    } catch (error) {
      handleError(error, context);
    } finally {
      setBusy(false);
    }
    await useTabSchedulesStore.getState().refresh();
  };

  return (
    <li
      className="flex flex-col gap-1 rounded-md border border-[var(--app-border)] px-2.5 py-2"
      data-testid="tab-schedule"
      data-paused={!schedule.enabled || undefined}
    >
      <div className="flex items-start gap-1">
        <div className={cn("min-w-0 flex-1", !schedule.enabled && "opacity-60")}>
          <div className="truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]" title={schedule.prompt}>
            {schedule.name || schedule.prompt}
          </div>
          <div className="text-[length:var(--text-caption)] text-[var(--app-text-secondary)]">
            {formatScheduleSummary(schedule.rule, schedule.options, t, i18n.language)}
          </div>
          <div className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{[status, pane].filter(Boolean).join(" · ")}</div>
        </div>
        <IconTooltipButton
          label={t("schedule.runNow")}
          disabled={busy}
          onClick={() => void act("run tab schedule now", () => tabScheduleService.runNow(schedule.id), t("tabSchedules:toasts.requested"))}
        >
          <Zap className="size-3.5" />
        </IconTooltipButton>
        <IconTooltipButton
          label={schedule.enabled ? t("schedule.pause") : t("schedule.resume")}
          disabled={busy}
          onClick={() => void act("toggle tab schedule", () => tabScheduleService.setEnabled(schedule.id, !schedule.enabled))}
        >
          {schedule.enabled ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
        </IconTooltipButton>
        <IconTooltipButton label={t("schedule.edit")} disabled={busy} onClick={onEdit}>
          <Pencil className="size-3.5" />
        </IconTooltipButton>
        <IconTooltipButton
          label={t("schedule.delete")}
          disabled={busy}
          onClick={() => void act("delete tab schedule", () => tabScheduleService.delete(schedule.id))}
        >
          <Trash2 className="size-3.5" />
        </IconTooltipButton>
      </div>
      {schedule.recentRuns.length > 0 && (
        <ul className="flex flex-col gap-0.5" aria-label={t("schedule.recentRuns")}>
          {schedule.recentRuns.map((run) => <RunRow key={run.id} run={run} now={now} />)}
        </ul>
      )}
    </li>
  );
}
