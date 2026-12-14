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
import { stateColor, WORKER_EDGE_COLOR } from "./stateStyle";

interface WorkbenchTimelineProps {
  threads: readonly TaskThread[];
  now: number;
  selectedTaskId: string | null;
  onSelectTask: (taskId: string) => void;
  /** 双击段 = 回到现场 */
  onOpenTask: (taskId: string) => void;
}

interface LaneRow {
  lane: TimelineLane;
  label: string;
  /** 标签用的是窗格标题（不是「worker · cli」这类兜底名），worker 要另外标一下身份 */
  titled: boolean;
  /** 缩进的 worker：leader 泳道的标签（读屏用） */
  leaderLabel: string | null;
  /** 缩进的 worker 实际在另一个布局里：注明在哪 */
  elsewhere: string | null;
}

interface LaneGroup {
  key: string;
  label: string;
  lanes: LaneRow[];
}

const LABEL_W = 168;
const UNPLACED = "__none__";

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
    // 顶层泳道落在哪个组：缩进的 worker 跟着 leader 走（buildTimeline 已保证 leader 排在它前面）
    const placed = new Map<string, { key: string; label: string }>();
    for (const lane of data.lanes) {
      const location = find(lane.sessionId);
      const ownKey = location?.layoutId ?? UNPLACED;
      const leader = lane.depth === 1 && lane.leaderSessionId ? placed.get(lane.leaderSessionId) : undefined;
      const key = leader?.key ?? ownKey;
      const group = map.get(key) ?? {
        key,
        label: location?.layoutName ?? t("timelineView.unplaced"),
        lanes: [],
      };
      const fallback = lane.role === "worker" ? t("workerLabel", { cli: lane.cli }) : t("timelineView.lane", { cli: lane.cli });
      const label = location?.tab.title || fallback;
      group.lanes.push({
        lane,
        label,
        titled: Boolean(location?.tab.title),
        leaderLabel: leader?.label ?? null,
        elsewhere: leader && location && ownKey !== leader.key ? location.layoutName : null,
      });
      map.set(key, group);
      if (lane.depth === 0) placed.set(lane.sessionId, { key, label });
    }
    return [...map.values()].sort((a, b) => Number(a.key === UNPLACED) - Number(b.key === UNPLACED));
    // layouts 变化（标签改名、搬动）时重新反查
  }, [data, layouts, t]);
  const ticks = useMemo(() => hourTicks(data.startMs, data.endMs, windowHours), [data, windowHours]);

  return (
    <div className="flex h-full flex-col" data-testid="workbench-timeline">
      <div className="flex shrink-0 items-center gap-2 px-4 pb-2 pt-24">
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
                {group.lanes.map((row) => {
                  const { lane } = row;
                  const nested = lane.depth === 1;
                  return (
                    <div
                      key={lane.sessionId}
                      className={`flex items-center border-b border-[var(--app-border)] ${nested ? "h-7" : "h-9"}`}
                      data-testid="workbench-timeline-lane"
                      data-depth={lane.depth}
                      data-role={lane.role}
                    >
                      <LaneLabel row={row} />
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
                              className={`absolute flex items-center overflow-hidden rounded px-1.5 text-left text-[length:var(--text-caption)] text-[var(--app-text-primary)] ${
                                nested ? "top-1 h-5" : "top-1.5 h-6"
                              }`}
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
                  );
                })}
              </section>
            ))}
            <span className="pointer-events-none absolute bottom-0 right-0 top-0 w-px bg-[var(--app-accent)]" aria-hidden="true" />
          </div>
        </div>
      )}
    </div>
  );
}

/** 泳道标签：worker 缩进一级，前面一个「└」形连接线挂到 leader 上（docs/118 §7.1）。 */
function LaneLabel({ row }: { row: LaneRow }) {
  const { t } = useTranslation("workbench");
  const { lane, label } = row;
  const nested = lane.depth === 1;
  return (
    <div style={{ width: LABEL_W }} className={`flex shrink-0 items-center gap-1 pr-2 ${nested ? "pl-3" : ""}`}>
      {nested && (
        <span
          role="img"
          aria-label={t("timelineView.workerOf", { leader: row.leaderLabel ?? "" })}
          className="mb-2 h-2.5 w-2 shrink-0 rounded-bl-sm border-b border-l"
          style={{ borderColor: WORKER_EDGE_COLOR }}
        />
      )}
      <span
        className={`min-w-0 truncate ${
          nested
            ? "text-[length:var(--text-caption)] text-[var(--app-text-secondary)]"
            : "text-[length:var(--text-small)] text-[var(--app-text-primary)]"
        }`}
      >
        {label}
      </span>
      {lane.role === "worker" && row.titled && (
        <span
          className="shrink-0 rounded px-1 text-[length:var(--text-micro)]"
          style={{ color: WORKER_EDGE_COLOR, border: `1px solid ${WORKER_EDGE_COLOR}` }}
        >
          {t("timelineView.workerTag")}
        </span>
      )}
      {row.elsewhere && (
        <span className="shrink-0 truncate text-[length:var(--text-micro)] text-[var(--app-text-tertiary)]">
          {t("timelineView.otherLayout", { layout: row.elsewhere })}
        </span>
      )}
      {!lane.alive && (
        <span className="shrink-0 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">· {t("timelineView.closedLane")}</span>
      )}
    </div>
  );
}
