import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUpRight, Check } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { cn } from "@/lib/utils";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { minutesSince, needsYouQueue, waitUrgency } from "@/lib/workbench/threads";
import type { OpenTerminalOptions } from "@/types";
import type { TaskThread } from "@/types/workbench";
import { needsYouText, stateColor, stateLabel, waitedLabel } from "./stateStyle";
import { acknowledgeReview, openWorkbench, takeMeThere } from "./workbenchActions";
import { useNow } from "./useNow";

export const STRIP_MAX_ITEMS = 3;

interface WorkbenchNeedsYouStripProps {
  onOpenTerminal?: (opts: OpenTerminalOptions) => void;
}

function StripItem({ thread, now, onOpenTerminal }: { thread: TaskThread; now: number; onOpenTerminal?: WorkbenchNeedsYouStripProps["onOpenTerminal"] }) {
  const { t } = useTranslation("workbench");
  const kind = thread.needsYou?.kind ?? null;
  const color = stateColor(thread.state, kind);
  const urgency = waitUrgency(minutesSince(thread.needsYou?.since, now));
  return (
    <li
      className={cn(
        "group flex items-center gap-1 rounded-md border-l-2 py-1 pl-2 pr-1 hover:bg-[var(--app-hover)]",
        urgency === "strong" && "border-l-4",
      )}
      style={{ borderLeftColor: color }}
      data-testid="workbench-strip-item"
    >
      <button
        type="button"
        className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
        aria-label={`${stateLabel(t, thread)} · ${thread.title} · ${needsYouText(t, thread) ?? ""}`}
        onClick={() => void takeMeThere(thread, onOpenTerminal)}
      >
        <span className="shrink-0 text-[length:var(--text-caption)] font-semibold" style={{ color }}>
          {stateLabel(t, thread)}
        </span>
        <span className="min-w-0 flex-1 truncate text-[length:var(--text-small)] text-[var(--app-text-primary)]">
          {thread.title}
        </span>
        <span
          className={cn(
            "shrink-0 text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-tertiary)]",
            urgency !== "normal" && "text-[var(--app-status-warning)]",
          )}
        >
          {waitedLabel(t, thread.needsYou?.since, now)}
        </span>
      </button>
      {kind === "review" && (
        <IconTooltipButton
          label={t("strip.dismiss")}
          side="right"
          className="shrink-0"
          onClick={() => void acknowledgeReview(thread)}
        >
          <Check className="size-3.5" />
        </IconTooltipButton>
      )}
      <IconTooltipButton
        label={t("strip.open")}
        side="right"
        className="shrink-0 opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
        onClick={() => openWorkbench(thread.id)}
      >
        <ArrowUpRight className="size-3.5" />
      </IconTooltipButton>
    </li>
  );
}

/**
 * 侧栏「需要你」常驻条（docs/118 §7.2）：最多 3 条，按种类与等待时长排；点一条 = 带我去。
 * 没有时只占一行，不消失（让用户知道它在）。
 */
export default function WorkbenchNeedsYouStrip({ onOpenTerminal }: WorkbenchNeedsYouStripProps) {
  const { t } = useTranslation("workbench");
  const threads = useWorkbenchStore((s) => s.threads);
  const now = useNow();
  const queue = useMemo(() => needsYouQueue(threads), [threads]);
  const shown = queue.slice(0, STRIP_MAX_ITEMS);
  const rest = queue.length - shown.length;

  return (
    <section
      className="shrink-0 border-b border-[var(--app-border)] px-2 py-1.5"
      aria-label={t("strip.title")}
      data-testid="workbench-needs-you-strip"
    >
      <div className="flex items-center gap-1.5 px-1">
        <span
          className="size-1.5 rounded-full"
          style={{ background: queue.length > 0 ? "var(--app-status-warning)" : "var(--app-text-tertiary)" }}
          aria-hidden="true"
        />
        <span className="text-[length:var(--text-caption)] font-semibold text-[var(--app-text-secondary)]">
          {t("strip.title")}
          {queue.length > 0 && <span className="ml-1 tabular-nums text-[var(--app-status-warning)]">{queue.length}</span>}
        </span>
        {queue.length === 0 && (
          <span className="min-w-0 flex-1 truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
            · {t("strip.empty")}
          </span>
        )}
        <button
          type="button"
          className="ml-auto shrink-0 rounded px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
          onClick={() => openWorkbench()}
        >
          {t("strip.open")}
        </button>
      </div>
      {shown.length > 0 && (
        <ul className="mt-1 flex flex-col gap-0.5">
          {shown.map((thread) => (
            <StripItem key={thread.id} thread={thread} now={now} onOpenTerminal={onOpenTerminal} />
          ))}
        </ul>
      )}
      {rest > 0 && (
        <button
          type="button"
          className="mt-0.5 w-full rounded px-1 py-0.5 text-left text-[length:var(--text-caption)] text-[var(--app-accent)] hover:bg-[var(--app-hover)]"
          onClick={() => openWorkbench(queue[STRIP_MAX_ITEMS]?.id)}
        >
          {t("strip.more", { count: rest })}
        </button>
      )}
    </section>
  );
}
