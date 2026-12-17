// 通知面板置顶区「需要你」：谁在等、等的是什么、等了多久；点一条就过去处理。
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { needsYouText, stateColor, stateLabel, waitedLabel } from "@/components/workbench/stateStyle";
import { useNow } from "@/components/workbench/useNow";
import { acknowledgeReview, openWorkbench, takeMeThere, type OpenTerminal } from "@/components/workbench/workbenchActions";
import { waitingDetail } from "@/lib/notificationText";
import { useNotificationStore } from "@/stores/useNotificationStore";
import { closeHistoryAfterAction } from "@/stores/useNotificationPanelStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { focusNotificationSession } from "./notificationActions";
import type { PendingItem } from "./usePendingItems";

export default function NotificationPendingSection({
  items,
  onOpenTerminal,
}: {
  items: readonly PendingItem[];
  onOpenTerminal?: OpenTerminal;
}) {
  const { t } = useTranslation("notifications");
  const { t: tw } = useTranslation("workbench");
  const notifications = useNotificationStore((s) => s.notifications);
  const now = useNow();
  if (items.length === 0) return null;

  const open = async ({ thread, sessionId }: PendingItem) => {
    const done = thread
      ? (await takeMeThere(thread, onOpenTerminal)) !== "unavailable"
      : await focusNotificationSession(sessionId as string);
    if (done) closeHistoryAfterAction();
  };

  return (
    <section
      aria-label={t("center.pendingTitle")}
      data-testid="notification-pending"
      className="shrink-0 border-b border-[var(--app-border)] px-1.5 pb-1.5 pt-2"
    >
      <div className="flex items-center gap-1.5 px-2 pb-1 text-[length:var(--text-small)] font-semibold">
        <span className="text-[var(--app-text-secondary)]">{t("center.pendingTitle")}</span>
        <span className="tabular-nums text-[var(--app-status-warning)]">{items.length}</span>
        <button
          type="button"
          className="ml-auto rounded px-1 font-normal text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
          onClick={() => {
            openWorkbench();
            closeHistoryAfterAction();
          }}
        >
          {t("center.openWorkbench")}
        </button>
      </div>
      <ul className="max-h-[200px] overflow-y-auto">
        {items.map((item) => {
          const { thread, sessionId } = item;
          const tab = sessionId ? usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId) : null;
          const label = thread ? stateLabel(tw, thread) : t("center.pendingWaiting");
          const detail =
            thread?.needsYou?.question.trim() ||
            (sessionId && thread?.needsYou?.kind !== "review" ? waitingDetail(notifications, sessionId) : null) ||
            (thread ? needsYouText(tw, thread) : t("center.pendingWaitingHint"));
          const color = thread ? stateColor(thread.state, thread.needsYou?.kind) : "var(--app-status-warning)";
          const waited = waitedLabel(tw, thread?.needsYou?.since, now);
          return (
            <li key={item.key} className="flex items-center gap-0.5" data-testid="notification-pending-item">
              <button
                type="button"
                className="min-w-0 flex-1 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
                onClick={() => void open(item)}
              >
                <span className="flex items-center gap-1.5">
                  <span
                    className="shrink-0 rounded px-1.5 py-px text-[length:var(--text-caption)] font-semibold"
                    style={{ color, background: `color-mix(in srgb, ${color} 15%, transparent)` }}
                  >
                    {label}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-[length:var(--text-row)] font-medium text-[var(--app-text-primary)]">
                    {thread?.title ?? tab?.tab.title ?? tab?.layoutName ?? (sessionId as string).slice(0, 8)}
                  </span>
                  {waited && (
                    <span className="shrink-0 text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-tertiary)]">
                      {waited}
                    </span>
                  )}
                </span>
                <span
                  title={detail ?? undefined}
                  className="mt-0.5 block truncate text-[length:var(--text-small)] text-[var(--app-text-secondary)]"
                >
                  {[tab?.layoutName, detail].filter(Boolean).join(" · ")}
                </span>
              </button>
              {thread?.needsYou?.kind === "review" && (
                <IconTooltipButton
                  label={t("center.dismissPending")}
                  side="left"
                  className="shrink-0"
                  onClick={() => void acknowledgeReview(thread)}
                >
                  <Check className="size-3.5" />
                </IconTooltipButton>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
