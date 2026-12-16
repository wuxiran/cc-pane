import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { CalendarClock, RefreshCw, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { cn } from "@/lib/utils";
import { minutesSince, projectName, waitUrgency } from "@/lib/workbench/threads";
import type { PanelRect } from "@/lib/workbench/canvasLayout";
import type { TaskThread, ThreadSession, ThreadTimelineEntry } from "@/types/workbench";
import { needsYouText, stateBackground, stateColor, stateLabel, waitedLabel } from "./stateStyle";

export const DEFAULT_PANEL: PanelRect = { x: 24, y: 72, width: 360, height: 520 };
const MIN_W = 280;
const MIN_H = 240;

interface TaskDetailPanelProps {
  thread: TaskThread;
  threads: readonly TaskThread[];
  now: number;
  rect: PanelRect | null;
  onRectChange: (rect: PanelRect) => void;
  onClose: () => void;
  onTakeMeThere: (thread: TaskThread) => void;
  onSelectTask: (taskId: string) => void;
  onMarkDone: (thread: TaskThread) => void;
  onReopen: (thread: TaskThread) => void;
  onRefreshDigest: (thread: TaskThread) => void;
  onRename: (thread: TaskThread, title: string) => void;
}

function turnNumber(range: string | null): string {
  return range ? range.replace(/^turn:/, "") : "";
}

function timeOf(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

function TimelineRow({ entry }: { entry: ThreadTimelineEntry }) {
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
    </li>
  );
}

function SessionRow({
  session,
  onTakeMeThere,
}: {
  session: ThreadSession;
  onTakeMeThere: () => void;
}) {
  const { t } = useTranslation("workbench");
  const closed = session.range.to !== null;
  const status = session.alive ? t("detail.alive") : closed ? t("detail.segmentClosed") : t("detail.ended");
  const range = closed
    ? t("detail.rangeClosed", { from: turnNumber(session.range.from), to: turnNumber(session.range.to) })
    : t("detail.rangeOpen", { from: turnNumber(session.range.from) });
  const canAct = session.alive || Boolean(session.resumeId);
  return (
    <li className="flex items-center gap-2 rounded-md border border-[var(--app-border)] px-2 py-1.5">
      <span
        className="size-1.5 shrink-0 rounded-full"
        style={{ background: session.alive ? "var(--app-accent)" : "var(--app-text-tertiary)" }}
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <div className="truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]">
          {session.cli}
          {session.role === "worker" && <span className="ml-1 text-[var(--app-text-tertiary)]">· worker</span>}
        </div>
        <div className="truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
          {status} · {t("detail.turns", { count: session.turns })} · {range}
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

export interface PanelBounds {
  width: number;
  height: number;
}

/**
 * 显示用的面板矩形：尺寸不超过容器、整个面板落在可见区内。只管显示——存下的尺寸不跟着缩，
 * 回到宽容器（右侧面板 → 首页）还是原来的大小。没量到容器（null）就原样返回。
 */
export function fitPanelToBounds(rect: PanelRect, bounds: PanelBounds | null): PanelRect {
  if (!bounds) return rect;
  const width = Math.min(rect.width, bounds.width);
  const height = Math.min(rect.height, bounds.height);
  return {
    width,
    height,
    x: Math.max(0, Math.min(rect.x, bounds.width - width)),
    y: Math.max(0, Math.min(rect.y, bounds.height - height)),
  };
}

function measure(element: HTMLElement | null | undefined): PanelBounds | null {
  if (!element || element.clientWidth === 0 || element.clientHeight === 0) return null;
  return { width: element.clientWidth, height: element.clientHeight };
}

/** 卡片详情浮层（docs/118 §7.1）：拖标题栏移动，右下角调整大小，位置随画布视图持久化。 */
export function TaskDetailPanel(props: TaskDetailPanelProps) {
  const { t } = useTranslation("workbench");
  const { thread, now } = props;
  const panelRef = useRef<HTMLDivElement>(null);
  const [rect, setRect] = useState<PanelRect>(() => props.rect ?? DEFAULT_PANEL);
  const [editing, setEditing] = useState(false);
  const [draftTitle, setDraftTitle] = useState(thread.title);
  const rectRef = useRef(rect);
  rectRef.current = rect;
  const onRectChange = props.onRectChange;

  useEffect(() => setDraftTitle(thread.title), [thread.title]);

  // 容器尺寸（挂载时量一次，之后跟着容器变）：存下的面板可能比当前容器宽（首页 → 窄的右侧面板），
  // 也可能是面板打开后容器才被拖窄。显示时按它收进可见区（fitPanelToBounds），不落盘。
  const [bounds, setBounds] = useState<PanelBounds | null>(null);
  useLayoutEffect(() => {
    const container = panelRef.current?.parentElement;
    setBounds(measure(container));
    if (!container || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => setBounds(measure(container)));
    observer.observe(container);
    return () => observer.disconnect();
  }, []);
  const display = fitPanelToBounds(rect, bounds);
  const displayRef = useRef(display);
  displayRef.current = display;

  // CSS resize 改尺寸后同步回状态（并持久化）。
  useEffect(() => {
    const node = panelRef.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      const current = rectRef.current;
      const width = Math.round(node.offsetWidth);
      const height = Math.round(node.offsetHeight);
      if (width === current.width && height === current.height) return;
      // 只是被容器收窄（显示尺寸），不是用户拖的：不落盘。
      if (width === displayRef.current.width && height === displayRef.current.height) return;
      const next = { ...current, width, height };
      setRect(next);
      onRectChange(next);
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [onRectChange]);

  const startDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || (event.target as HTMLElement).closest("button,input")) return;
    event.preventDefault();
    const startX = event.clientX;
    const startY = event.clientY;
    const origin = rectRef.current;
    const container = panelRef.current?.parentElement ?? null;
    const move = (moveEvent: PointerEvent) => {
      // 拖动只改位置；按当前显示尺寸收进容器，存下的尺寸不变。
      const moved = { ...origin, x: origin.x + moveEvent.clientX - startX, y: origin.y + moveEvent.clientY - startY };
      const fitted = fitPanelToBounds(moved, measure(container));
      setRect({ ...origin, x: fitted.x, y: fitted.y });
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      onRectChange(rectRef.current);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  const titles = new Map(props.threads.map((item) => [item.id, item.title]));
  const kind = thread.needsYou?.kind ?? null;
  const color = stateColor(thread.state, kind);
  const waitMinutes = thread.state === "needs_you" ? minutesSince(thread.needsYou?.since, now) : null;
  const urgency = waitUrgency(waitMinutes);
  const relation = (label: string, ids: readonly string[]) =>
    ids.length === 0 ? null : (
      <div className="flex flex-wrap items-center gap-1 text-[length:var(--text-caption)]">
        <span className="text-[var(--app-text-tertiary)]">{label}</span>
        {ids.map((id) => (
          <button
            key={id}
            type="button"
            className="max-w-full truncate rounded px-1 text-[var(--app-accent)] hover:bg-[var(--app-hover)]"
            onClick={() => props.onSelectTask(id)}
          >
            {titles.get(id) ?? id}
          </button>
        ))}
      </div>
    );

  const commitTitle = () => {
    setEditing(false);
    if (draftTitle.trim() && draftTitle.trim() !== thread.title) props.onRename(thread, draftTitle);
    else setDraftTitle(thread.title);
  };

  return (
    <div
      ref={panelRef}
      data-testid="workbench-detail-panel"
      className="absolute z-20 flex flex-col overflow-hidden rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] shadow-xl"
      style={{
        left: display.x,
        top: display.y,
        width: display.width,
        height: display.height,
        resize: "both",
        minWidth: Math.min(MIN_W, bounds?.width ?? MIN_W),
        minHeight: Math.min(MIN_H, bounds?.height ?? MIN_H),
        maxWidth: bounds?.width,
        maxHeight: bounds?.height,
      }}
      onContextMenu={(event) => event.stopPropagation()}
    >
      <div
        className="flex shrink-0 cursor-grab items-center gap-2 border-b border-[var(--app-border)] px-3 py-2 active:cursor-grabbing"
        onPointerDown={startDrag}
        aria-label={t("detail.dragHint")}
      >
        <span
          className="shrink-0 rounded px-1.5 py-px text-[length:var(--text-caption)] font-semibold"
          style={{ color, background: stateBackground(thread.state, kind) }}
        >
          {stateLabel(t, thread)}
        </span>
        {editing ? (
          <input
            className="min-w-0 flex-1 rounded border border-[var(--app-border)] bg-transparent px-1 text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)] outline-none"
            autoFocus
            value={draftTitle}
            onChange={(event) => setDraftTitle(event.target.value)}
            onBlur={commitTitle}
            onKeyDown={(event) => {
              if (event.key === "Enter") commitTitle();
              if (event.key === "Escape") {
                setDraftTitle(thread.title);
                setEditing(false);
              }
            }}
          />
        ) : (
          <button
            type="button"
            className="min-w-0 flex-1 truncate text-left text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)]"
            aria-label={t("detail.rename")}
            onClick={() => setEditing(true)}
          >
            {thread.title}
          </button>
        )}
        <IconTooltipButton label={t("detail.close")} onClick={props.onClose}>
          <X className="size-4" />
        </IconTooltipButton>
      </div>

      <div className="app-scrollbar flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-3 py-3">
        {thread.state === "needs_you" && (
          <div
            className={cn("rounded-md border px-2.5 py-2", urgency === "strong" && "border-l-4")}
            style={{ borderColor: color, background: stateBackground(thread.state, kind) }}
          >
            <div className="flex items-center gap-2 text-[length:var(--text-caption)] font-semibold" style={{ color }}>
              {t("detail.needsYou")}
              <span className="ml-auto font-normal tabular-nums">{waitedLabel(t, thread.needsYou?.since, now)}</span>
            </div>
            <p className="mt-1 text-[length:var(--text-small)] text-[var(--app-text-primary)]">
              {needsYouText(t, thread, titles)}
            </p>
          </div>
        )}

        <section className="flex flex-col gap-1">
          <h4 className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-tertiary)]">{t("detail.goal")}</h4>
          <p className="text-[length:var(--text-small)] text-[var(--app-text-primary)]">{thread.goal ?? thread.title}</p>
          <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
            {t("detail.project")} · {projectName(thread.project.path)}
            {thread.project.workspace ? ` · ${thread.project.workspace}` : ""}
          </p>
        </section>

        <section className="flex flex-col gap-1">
          <h4 className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-tertiary)]">{t("detail.stoppedAt")}</h4>
          {thread.digest?.stoppedAt || thread.progress.now ? (
            <p className="text-[length:var(--text-small)] text-[var(--app-text-primary)]">
              {thread.digest?.stoppedAt ?? thread.progress.now}
            </p>
          ) : (
            <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("detail.noDigest")}</p>
          )}
          {thread.digest?.source === "fallback" && (
            <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("detail.digestFallback")}</p>
          )}
        </section>

        <section className="flex flex-col gap-1.5">
          <h4 className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-tertiary)]">
            {t("detail.sessions")} · {thread.sessions.length}
          </h4>
          {thread.sessions.length === 0 ? (
            <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
              {thread.pendingCli ? t("pendingClaim", { cli: thread.pendingCli }) : t("noSession")}
            </p>
          ) : (
            <ul className="flex flex-col gap-1">
              {thread.sessions.map((session) => (
                <SessionRow
                  key={`${session.sessionId}:${session.range.from}`}
                  session={session}
                  onTakeMeThere={() => props.onTakeMeThere(thread)}
                />
              ))}
            </ul>
          )}
        </section>

        {(thread.relations.parent || thread.relations.children.length > 0 || thread.relations.follows || thread.relations.followedBy) && (
          <section className="flex flex-col gap-1">
            <h4 className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-tertiary)]">{t("detail.relations")}</h4>
            {relation(t("detail.parent"), thread.relations.parent ? [thread.relations.parent] : [])}
            {relation(t("detail.children"), thread.relations.children)}
            {relation(t("detail.follows"), thread.relations.follows ? [thread.relations.follows] : [])}
            {relation(t("detail.followedBy"), thread.relations.followedBy ? [thread.relations.followedBy] : [])}
          </section>
        )}

        <section className="flex flex-col gap-1">
          <h4 className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-tertiary)]">{t("detail.timeline")}</h4>
          {thread.earlier && <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("detail.earlier")}</p>}
          {thread.timeline.length === 0 ? (
            <p className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("detail.noTimeline")}</p>
          ) : (
            <ul className="flex flex-col gap-1">
              {thread.timeline.map((entry, index) => (
                <TimelineRow key={`${entry.at}:${index}`} entry={entry} />
              ))}
            </ul>
          )}
        </section>
      </div>

      <div className="flex shrink-0 items-center gap-1.5 border-t border-[var(--app-border)] px-3 py-2">
        {thread.lifecycle === "active" ? (
          <Button size="sm" variant="outline" className="h-7" onClick={() => props.onMarkDone(thread)}>
            {t("menu.markDone")}
          </Button>
        ) : (
          <Button size="sm" variant="outline" className="h-7" onClick={() => props.onReopen(thread)}>
            {t("menu.reopen")}
          </Button>
        )}
        <Button size="sm" className="h-7" onClick={() => props.onTakeMeThere(thread)}>
          {thread.sessions.some((session) => session.alive) ? t("detail.takeMeThere") : t("detail.continue")}
        </Button>
        <IconTooltipButton label={t("menu.refreshDigest")} onClick={() => props.onRefreshDigest(thread)}>
          <RefreshCw className="size-3.5" />
        </IconTooltipButton>
        <IconTooltipButton label={t("placeholders.schedule")} disabled className="ml-auto">
          <CalendarClock className="size-3.5" />
        </IconTooltipButton>
      </div>
    </div>
  );
}
