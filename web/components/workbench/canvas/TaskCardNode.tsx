import { memo, type CSSProperties } from "react";
import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { useTranslation } from "react-i18next";
import { AlarmClock, Link2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { latestPrompt, minutesSince, projectName, staleDays, waitUrgency } from "@/lib/workbench/threads";
import { useMachineResolver } from "../useMachineResolver";
import { snoozedUntil } from "@/lib/workbench/snooze";
import type { TaskThread } from "@/types/workbench";
import { TaskCliIcons, threadClis } from "../TaskCliIcons";
import { SEARCH_HIT_COLOR, needsYouText, stateBackground, stateColor, stateLabel, waitedLabel } from "../stateStyle";
import { ScheduleBadge } from "../schedule/ScheduleBadge";

/** 提醒时间：今天只写时分，别的日子带上月/日。 */
function snoozeLabel(at: Date, now: number): string {
  const hm = `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
  return at.toDateString() === new Date(now).toDateString() ? hm : `${at.getMonth() + 1}/${at.getDate()} ${hm}`;
}

export interface TaskCardData extends Record<string, unknown> {
  thread: TaskThread;
  /** 远景：只留标题与状态色 */
  far: boolean;
  now: number;
  /** 搜索未命中时变淡 */
  dimmed: boolean;
  /** 搜索直接命中这张卡：外圈彩色框 */
  searchHit?: boolean;
  /** 刚出现 / 被飞到：闪一下 */
  flash: boolean;
  titles: ReadonlyMap<string, string>;
  /** 绑定的区域框名（卡片右上角链条图标） */
  boundTo?: string | null;
  onMarkDone: (thread: TaskThread) => void;
}

export type TaskCardNodeType = Node<TaskCardData, "task">;

const HIDDEN_HANDLE = "!pointer-events-none !h-1 !w-1 !min-h-0 !min-w-0 !border-0 !bg-transparent";
/** 搁置超过这么多天，时长变琥珀色（docs/118 §7.1）。 */
export const STALE_WARN_DAYS = 3;

/** 需要你：状态色外发光，等得越久越亮。 */
function needsGlow(color: string, urgency: "normal" | "warn" | "strong"): string {
  const strength = urgency === "strong" ? 55 : urgency === "warn" ? 35 : 18;
  const blur = urgency === "strong" ? 18 : urgency === "warn" ? 12 : 6;
  return `0 0 ${blur}px 1px color-mix(in srgb, ${color} ${strength}%, transparent)`;
}

function TaskCardNodeImpl({ data, selected, width, height }: NodeProps<TaskCardNodeType>) {
  const { t } = useTranslation("workbench");
  const { thread, far, now, dimmed, flash, titles } = data;
  const snoozed = snoozedUntil(thread, now);
  const kind = thread.needsYou?.kind ?? null;
  const color = stateColor(thread.state, kind);
  const isParent = thread.relations.children.length > 0;
  const waitMinutes = thread.state === "needs_you" ? minutesSince(thread.needsYou?.since, now) : null;
  const urgency = waitUrgency(waitMinutes);
  const stale = staleDays(thread, now);
  const aliveCount = thread.sessions.filter((session) => session.alive).length;
  const clis = threadClis(thread);
  // 会话全关了（有过会话、一个都不活着）：整卡虚化，悬停 / 选中恢复。「需要你」照样醒目。
  const closed = thread.sessions.length > 0 && aliveCount === 0 && thread.state !== "needs_you";
  const host = useMachineResolver()(thread);
  const children = thread.childSummary;
  const progress = children && children.total > 0 ? Math.round((children.done / children.total) * 100) : null;
  // 远景只留标题；「需要你」和选中的卡照样完整（不然拉远就看不到谁在等）。
  const compact = far && thread.state !== "needs_you" && !selected;
  const staleWarn = stale !== null && stale >= STALE_WARN_DAYS;
  const prompt = latestPrompt(thread);
  const subtitle =
    thread.state === "needs_you"
      ? needsYouText(t, thread, titles)
      : thread.digest?.stoppedAt ?? thread.progress.now ?? thread.goal ?? null;

  return (
    <>
      {/* 父子线走上下两个隐藏口；左右是连线端口（ComfyUI 式：右口拖出、连到别的卡左口） */}
      <Handle type="target" position={Position.Top} className={HIDDEN_HANDLE} isConnectable={false} />
      <Handle type="source" position={Position.Bottom} className={HIDDEN_HANDLE} isConnectable={false} />
      <Handle
        id="left"
        type="target"
        position={Position.Left}
        className="workbench-port"
        data-testid="workbench-port-in"
        aria-label={t("links.portIn")}
      />
      <Handle
        id="right"
        type="source"
        position={Position.Right}
        className="workbench-port"
        data-testid="workbench-port-out"
        aria-label={t("links.portOut")}
      />
      <div
        data-testid="workbench-task-card"
        data-task-id={thread.id}
        data-state={thread.state}
        data-closed={closed || undefined}
        data-search-hit={data.searchHit || undefined}
        className={cn(
          "relative flex h-full flex-col overflow-hidden rounded-lg border text-left shadow-sm",
          // 不过渡 opacity：画布缩放层里有透明度 / 位移动画时，WebKit 会把整层按 1 倍画好再放大，字会糊
          "bg-[var(--app-panel-bg)] transition-[box-shadow] duration-[var(--dur-fast)]",
          selected && "ring-2 ring-[var(--app-accent)]",
          // 静态 opacity（无 transition）：缩放层里做透明度动画会让字发糊（#325）
          dimmed ? "opacity-35" : closed && !selected && "opacity-[0.55] hover:opacity-100",
          flash && "workbench-card-flash",
        )}
        style={{
          width,
          height,
          borderColor: !closed && (thread.state === "needs_you" || thread.state === "running") ? color : "var(--app-border)",
          borderLeftWidth: urgency === "strong" ? 5 : 1,
          boxShadow: thread.state === "needs_you" ? needsGlow(color, urgency) : undefined,
          // 外描边而不是改 border：border 色表达状态（待验收琥珀 / 在跑 accent），选中用 ring，三者互不覆盖
          ...(data.searchHit ? { outline: `3px solid ${SEARCH_HIT_COLOR}`, outlineOffset: 3 } : null),
        }}
      >
        {(data.boundTo != null || snoozed || thread.schedules.length > 0) && (
          <span className="absolute right-1 top-1 z-10 flex items-center gap-1 text-[var(--app-text-tertiary)]">
            <ScheduleBadge schedules={thread.schedules} now={now} />
            {snoozed && (
              <span
                className="flex items-center gap-0.5 text-[length:var(--text-micro)] tabular-nums"
                data-testid="workbench-card-snoozed"
              >
                <AlarmClock className="size-3" aria-hidden="true" />
                {t("snoozedUntil", { time: snoozeLabel(snoozed, now) })}
              </span>
            )}
            {data.boundTo != null && (
              <span data-testid="workbench-card-bound" aria-label={t("zones.boundTo", { name: data.boundTo })} role="img">
                <Link2 className="size-3" aria-hidden="true" />
              </span>
            )}
          </span>
        )}
        {compact ? (
          <div className="flex h-full items-center gap-2 px-3" style={{ background: stateBackground(thread.state, kind) }}>
            <span className="size-3 shrink-0 rounded-full" style={{ background: color }} aria-hidden="true" />
            <TaskCliIcons clis={clis.slice(0, 1)} iconClassName="size-4" />
            <span className="line-clamp-2 text-[length:var(--text-title)] font-semibold text-[var(--app-text-primary)]">
              {thread.title}
            </span>
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col gap-1 px-2.5 py-2">
            <div className="flex shrink-0 items-center gap-1.5">
              <span
                className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-px text-[length:var(--text-caption)] font-semibold"
                style={{ color, background: stateBackground(thread.state, kind) }}
              >
                <span
                  data-testid="workbench-card-dot"
                  className={cn("size-1.5 rounded-full", thread.state === "running" && "workbench-dot-pulse")}
                  style={{ "--workbench-dot": color, background: color } as CSSProperties}
                  aria-hidden="true"
                />
                {stateLabel(t, thread)}
              </span>
              <TaskCliIcons clis={clis} />
              {isParent && (
                <span className="shrink-0 rounded border border-[var(--app-border)] px-1 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]">
                  {t("parentTag")}
                </span>
              )}
              {waitMinutes !== null && (
                <span
                  className="ml-auto shrink-0 text-[length:var(--text-caption)] tabular-nums"
                  style={{ color: urgency === "normal" ? "var(--app-text-tertiary)" : color, fontWeight: urgency === "normal" ? 400 : 600 }}
                >
                  {waitedLabel(t, thread.needsYou?.since, now)}
                </span>
              )}
              {stale !== null && (
                <span
                  className={cn(
                    "ml-auto shrink-0 text-[length:var(--text-caption)]",
                    staleWarn ? "font-semibold text-[var(--app-status-warning)]" : "text-[var(--app-text-tertiary)]",
                  )}
                >
                  {t("staleDays", { count: stale })}
                </span>
              )}
            </div>
            <div
              title={thread.title}
              className={cn(
                "shrink-0 break-words text-[length:var(--text-row)] font-semibold leading-snug text-[var(--app-text-primary)]",
                prompt ? "line-clamp-1" : "line-clamp-2",
              )}
            >
              {thread.title}
            </div>
            {prompt && (
              <div
                title={prompt}
                data-testid="workbench-card-prompt"
                className="shrink-0 truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]"
              >
                <span className="text-[var(--app-accent)]">{t("youSaid")}</span>
                {prompt}
              </div>
            )}
            {subtitle && (
              <div className="shrink-0 truncate text-[length:var(--text-small)] text-[var(--app-text-secondary)]">{subtitle}</div>
            )}
            <div className="mt-auto flex shrink-0 items-center gap-1.5 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]">
              {host.kind !== "local" && (
                <span
                  data-testid="workbench-card-host"
                  className="max-w-[45%] shrink-0 truncate rounded border border-[var(--app-border)] px-1 text-[var(--app-text-tertiary)]"
                  title={host.label}
                >
                  {host.label}
                </span>
              )}
              <span className="truncate">{projectName(thread.project.path)}</span>
              <span aria-hidden="true">·</span>
              <span className="shrink-0">
                {thread.pendingCli
                  ? t("pendingClaim", { cli: thread.pendingCli })
                  : thread.sessions.length === 0
                    ? t("noSession")
                    : t("sessionCount", { count: aliveCount || thread.sessions.length })}
              </span>
              {thread.suggestDone && (
                <button
                  type="button"
                  className="nodrag ml-auto shrink-0 rounded px-1 font-semibold text-[var(--app-status-success)] hover:bg-[var(--app-hover)]"
                  onClick={(event) => {
                    event.stopPropagation();
                    data.onMarkDone(thread);
                  }}
                >
                  {t("suggestDone")}
                </button>
              )}
            </div>
            {isParent && children && (
              <div className="flex shrink-0 items-center gap-1.5">
                <div className="h-1 flex-1 overflow-hidden rounded bg-[var(--app-hover)]">
                  <div className="h-full rounded bg-[var(--app-status-success)]" style={{ width: `${progress ?? 0}%` }} />
                </div>
                <span className="shrink-0 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
                  {t("childProgress", { total: children.total, done: children.done })}
                </span>
              </div>
            )}
          </div>
        )}
      </div>
    </>
  );
}

export const TaskCardNode = memo(TaskCardNodeImpl);
