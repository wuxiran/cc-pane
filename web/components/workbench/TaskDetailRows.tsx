// 任务详情面板的列表行：会话段、脉络（含倒序与相邻重复合并）。从 TaskDetailPanel 拆出。
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { TaskCliIcons } from "./TaskCliIcons";
import type { ThreadSession, ThreadTimelineEntry } from "@/types/workbench";

function turnNumber(range: string | null): string {
  return range ? range.replace(/^turn:/, "") : "";
}

export function timeOf(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

export type TimelineOrder = "newest" | "oldest";
export const TIMELINE_ORDER_KEY = "ccpanes.workbench.timelineOrder";

export function loadTimelineOrder(): TimelineOrder {
  try {
    return window.localStorage.getItem(TIMELINE_ORDER_KEY) === "oldest" ? "oldest" : "newest";
  } catch {
    return "newest";
  }
}

export interface TimelineGroup {
  entry: ThreadTimelineEntry;
  count: number;
}

/** 相邻且内容相同的脉络（比如反复「接手了已经在跑的会话」）合成一行，带 ×N。 */
export function collapseTimeline(entries: readonly ThreadTimelineEntry[]): TimelineGroup[] {
  const out: TimelineGroup[] = [];
  for (const entry of entries) {
    const last = out[out.length - 1];
    if (last && last.entry.kind === entry.kind && last.entry.code === entry.code && last.entry.text === entry.text) {
      last.count += 1;
      continue;
    }
    out.push({ entry, count: 1 });
  }
  return out;
}

export function TimelineRow({ entry, count = 1 }: { entry: ThreadTimelineEntry; count?: number }) {
  const { t } = useTranslation("workbench");
  const text = entry.code
    ? t(`timelineCodes.${entry.code}`, { text: entry.text, defaultValue: entry.text || entry.code })
    : entry.text;
  const isDecision = entry.kind === "decision";
  return (
    <li className="flex gap-2 text-[length:var(--text-caption)]">
      <span className="w-10 shrink-0 tabular-nums text-[var(--app-text-tertiary)]">{timeOf(entry.at)}</span>
      <span className="shrink-0 text-[var(--app-text-tertiary)]">
        {isDecision ? "◆ " : ""}
        {t(`timelineKinds.${entry.kind}`, { defaultValue: entry.kind })}
      </span>
      <span className="min-w-0 break-words text-[var(--app-text-secondary)]">{text}</span>
      {count > 1 && (
        <span className="shrink-0 tabular-nums text-[var(--app-text-tertiary)]" data-testid="timeline-repeat">
          {t("detail.repeatCount", { count })}
        </span>
      )}
    </li>
  );
}

export function SessionRow({
  session,
  onTakeMeThere,
}: {
  session: ThreadSession;
  onTakeMeThere: () => void;
}) {
  const { t } = useTranslation("workbench");
  const closed = session.range.to !== null;
  const status = session.alive ? t("detail.alive") : closed ? t("detail.segmentClosed") : t("detail.ended");
  // 没切过的会话从第 0 轮开始，「第 0 轮起」没有信息量，不显示。
  const from = turnNumber(session.range.from);
  const range = closed
    ? t("detail.rangeClosed", { from, to: turnNumber(session.range.to) })
    : from && Number(from) > 0
      ? t("detail.rangeOpen", { from })
      : null;
  const canAct = session.alive || Boolean(session.resumeId);
  return (
    <li className="flex items-center gap-2 rounded-md border border-[var(--app-border)] px-2 py-1.5">
      <span
        className="size-1.5 shrink-0 rounded-full"
        style={{ background: session.alive ? "var(--app-accent)" : "var(--app-text-tertiary)" }}
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-1 truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]">
          <TaskCliIcons clis={session.cli ? [session.cli] : []} />
          <span className="truncate">{session.cli}</span>
          {session.role === "worker" && <span className="ml-1 text-[var(--app-text-tertiary)]">· worker</span>}
        </div>
        <div className="truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
          {status} · {t("detail.turns", { count: session.turns })}
          {range && ` · ${range}`}
        </div>
      </div>
      {canAct && !closed && (
        <Button size="sm" variant="outline" className="h-6 shrink-0 px-2" onClick={onTakeMeThere}>
          {session.alive ? t("detail.takeMeThere") : t("detail.continue")}
        </Button>
      )}
    </li>
  );
}

