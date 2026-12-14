import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { SegmentedTabs } from "@/components/ui/segmented";
import { usePanesStore } from "@/stores";
import {
  buildTimeline,
  timeToRatio,
  TIMELINE_WINDOWS_HOURS,
  type TimelineLane,
  type TimelineWindowHours,
} from "@/lib/workbench/timeline";
import type { TaskThread } from "@/types/workbench";
import { stateColor } from "./stateStyle";

interface WorkbenchTimelineProps {
  threads: readonly TaskThread[];
  now: number;
  selectedTaskId: string | null;
  onSelectTask: (taskId: string) => void;
  /** 双击段 = 回到现场 */
  onOpenTask: (taskId: string) => void;
}

interface LaneGroup {
  key: string;
  label: string;
  lanes: Array<{ lane: TimelineLane; label: string }>;
}

const LABEL_W = 168;

function hourTicks(startMs: number, endMs: number, windowHours: number): number[] {
  const step = windowHours <= 6 ? 1 : windowHours <= 24 ? 3 : 24;
  const stepMs = step * 3_600_000;
  const first = Math.ceil(startMs / stepMs) * stepMs;
  const ticks: number[] = [];
  for (let at = first; at <= endMs; at += stepMs) ticks.push(at);
  return ticks;
}

function formatTick(ms: number, windowHours: number): string {
  const date = new Date(ms);
  return windowHours > 24
    ? date.toLocaleString(undefined, { month: "numeric", day: "numeric", hour: "2-digit" })
    : date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

/** 时间线（docs/118 §7.1）：泳道 = 窗口（会话），按所在布局分组；段 = 任务在这个窗口里的时间段。 */
export function WorkbenchTimeline({ threads, now, selectedTaskId, onSelectTask, onOpenTask }: WorkbenchTimelineProps) {
  const { t } = useTranslation("workbench");
  const [windowHours, setWindowHours] = useState<TimelineWindowHours>(24);
  const data = useMemo(() => buildTimeline(threads, now, windowHours), [threads, now, windowHours]);
  // 布局 / 标签名只用于泳道标签：会话关了就落到「不在任何布局」组。
  const layouts = usePanesStore((s) => s.layouts);
  const groups = useMemo<LaneGroup[]>(() => {
    const find = usePanesStore.getState().findTabBySessionAcrossLayouts;
    const map = new Map<string, LaneGroup>();
    for (const lane of data.lanes) {
      const location = find(lane.sessionId);
      const key = location?.layoutId ?? "__none__";
      const group = map.get(key) ?? {
        key,
        label: location?.layoutName ?? t("timelineView.unplaced"),
        lanes: [],
      };
      group.lanes.push({
        lane,
        label: location?.tab.title || t("timelineView.lane", { cli: lane.cli }),
      });
      map.set(key, group);
    }
    return [...map.values()].sort((a, b) => Number(a.key === "__none__") - Number(b.key === "__none__"));
    // layouts 变化（标签改名、搬动）时重新反查
  }, [data, layouts, t]);
  const ticks = useMemo(() => hourTicks(data.startMs, data.endMs, windowHours), [data, windowHours]);

  return (
    <div className="flex h-full flex-col" data-testid="workbench-timeline">
      <div className="flex shrink-0 items-center gap-2 px-4 pb-2 pt-14">
        <span className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("timelineView.window")}</span>
        <SegmentedTabs
          size="sm"
          value={String(windowHours)}
          onValueChange={(value) => setWindowHours(Number(value) as TimelineWindowHours)}
          items={TIMELINE_WINDOWS_HOURS.map((hours) => ({ value: String(hours), label: t(`timelineView.range${hours}`) }))}
          aria-label={t("timelineView.window")}
        />
      </div>
      {groups.length === 0 ? (
        <div className="flex flex-1 items-center justify-center text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
          {t("timelineView.empty")}
        </div>
      ) : (
        <div className="app-scrollbar relative min-h-0 flex-1 overflow-auto px-4 pb-6">
          <div className="relative min-w-[720px]">
            <div className="sticky top-0 z-10 flex h-6 bg-[var(--app-bg-deep)]">
              <div style={{ width: LABEL_W }} className="shrink-0" />
              <div className="relative flex-1">
                {ticks.map((tick) => (
                  <span
                    key={tick}
                    className="absolute -translate-x-1/2 text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-tertiary)]"
                    style={{ left: `${timeToRatio(tick, data) * 100}%` }}
                  >
                    {formatTick(tick, windowHours)}
                  </span>
                ))}
                <span className="absolute right-0 text-[length:var(--text-caption)] font-semibold text-[var(--app-accent)]">
                  {t("timelineView.now")}
                </span>
              </div>
            </div>
            {groups.map((group) => (
              <section key={group.key} className="mt-3">
                <h4 className="mb-1 text-[length:var(--text-caption)] font-semibold text-[var(--app-text-secondary)]">
                  {group.label}
                </h4>
                {group.lanes.map(({ lane, label }) => (
                  <div key={lane.sessionId} className="flex h-9 items-center border-b border-[var(--app-border)]" data-testid="workbench-timeline-lane">
                    <div style={{ width: LABEL_W }} className="shrink-0 truncate pr-2 text-[length:var(--text-small)] text-[var(--app-text-primary)]">
                      {label}
                      {!lane.alive && (
                        <span className="ml-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">· {t("timelineView.closedLane")}</span>
                      )}
                    </div>
                    <div className="relative h-full flex-1">
                      {ticks.map((tick) => (
                        <span
                          key={tick}
                          className="absolute bottom-0 top-0 w-px bg-[var(--app-border)] opacity-50"
                          style={{ left: `${timeToRatio(tick, data) * 100}%` }}
                          aria-hidden="true"
                        />
                      ))}
                      {lane.segments.map((segment) => {
                        const left = timeToRatio(segment.startMs, data) * 100;
                        const width = Math.max(0.6, (timeToRatio(segment.endMs, data) - timeToRatio(segment.startMs, data)) * 100);
                        const color = stateColor(segment.state);
                        const waitLeft = segment.waitingSinceMs === null ? null : timeToRatio(segment.waitingSinceMs, data) * 100;
                        return (
                          <button
                            key={`${segment.taskId}:${segment.startMs}`}
                            type="button"
                            className="absolute top-1.5 flex h-6 items-center overflow-hidden rounded px-1.5 text-left text-[length:var(--text-caption)] text-[var(--app-text-primary)]"
                            style={{
                              left: `${left}%`,
                              width: `${width}%`,
                              background: `color-mix(in srgb, ${color} 22%, var(--app-panel-bg))`,
                              border: `1px solid ${color}`,
                              outline: selectedTaskId === segment.taskId ? "2px solid var(--app-accent)" : undefined,
                            }}
                            onClick={() => onSelectTask(segment.taskId)}
                            onDoubleClick={() => onOpenTask(segment.taskId)}
                          >
                            {waitLeft !== null && (
                              <span
                                className="workbench-waiting-stripes absolute bottom-0 top-0"
                                style={{ left: `${((waitLeft - left) / width) * 100}%`, right: 0 }}
                                aria-hidden="true"
                              />
                            )}
                            <span className="relative truncate">{segment.title}</span>
                          </button>
                        );
                      })}
                      {lane.nodes.map((node) => (
                        <span
                          key={`${node.taskId}:${node.atMs}:${node.kind}`}
                          className="absolute top-0.5 size-1.5 -translate-x-1/2 rounded-full"
                          style={{
                            left: `${timeToRatio(node.atMs, data) * 100}%`,
                            background: node.kind === "blocker" ? "var(--app-status-warning)" : "var(--app-text-tertiary)",
                          }}
                          aria-hidden="true"
                        />
                      ))}
                    </div>
                  </div>
                ))}
              </section>
            ))}
            <span className="pointer-events-none absolute bottom-0 right-0 top-0 w-px bg-[var(--app-accent)]" aria-hidden="true" />
          </div>
        </div>
      )}
    </div>
  );
}
