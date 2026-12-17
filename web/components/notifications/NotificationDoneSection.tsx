// 通知面板「任务完成」：在别的布局做完 / 出错、你还没看过的会话。点一条过去看，× 或「全部已看」收掉。
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import { closeHistoryAfterAction } from "@/stores/useNotificationPanelStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { collectDoneItems } from "./doneItems";
import { focusNotificationSession } from "./notificationActions";

const KIND_COLOR = { done: "var(--app-status-success)", failed: "var(--app-status-danger)" } as const;

export default function NotificationDoneSection({ exclude }: { exclude: ReadonlySet<string> }) {
  const { t } = useTranslation("notifications");
  const unseen = useSessionPromptStore((s) => s.unseen);
  const prompts = useSessionPromptStore((s) => s.prompts);
  const clearUnseen = useSessionPromptStore((s) => s.clearUnseen);
  const statusMap = useTerminalStatusStore((s) => s.statusMap);
  const items = useMemo(() => collectDoneItems(unseen, statusMap, prompts, exclude), [unseen, statusMap, prompts, exclude]);
  if (items.length === 0) return null;

  const open = async (sessionId: string) => {
    if (!(await focusNotificationSession(sessionId))) return;
    clearUnseen([sessionId]);
    closeHistoryAfterAction();
  };

  return (
    <section
      aria-label={t("center.doneTitle")}
      data-testid="notification-done"
      className="shrink-0 border-b border-[var(--app-border)] px-1.5 pb-1.5 pt-2"
    >
      <div className="flex items-center gap-1.5 px-2 pb-1 text-[length:var(--text-small)] font-semibold">
        <span className="text-[var(--app-text-secondary)]">{t("center.doneTitle")}</span>
        <span className="tabular-nums text-[var(--app-status-success)]">{items.length}</span>
        <button
          type="button"
          className="ml-auto rounded px-1 font-normal text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)]"
          onClick={() => clearUnseen(items.map((item) => item.sessionId))}
        >
          {t("center.doneClearAll")}
        </button>
      </div>
      <ul className="max-h-[200px] overflow-y-auto">
        {items.map((item) => {
          const location = usePanesStore.getState().findTabBySessionAcrossLayouts(item.sessionId);
          const color = KIND_COLOR[item.kind];
          const title = location?.tab.title ?? location?.layoutName ?? item.sessionId.slice(0, 8);
          return (
            <li key={item.sessionId} className="flex items-center gap-0.5" data-testid="notification-done-item">
              <button
                type="button"
                className="min-w-0 flex-1 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
                onClick={() => void open(item.sessionId)}
              >
                <span className="flex items-center gap-1.5">
                  <span
                    className="shrink-0 rounded px-1.5 py-px text-[length:var(--text-caption)] font-semibold"
                    style={{ color, background: `color-mix(in srgb, ${color} 15%, transparent)` }}
                  >
                    {t(item.kind === "done" ? "center.doneLabel" : "center.failedLabel")}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-[length:var(--text-row)] font-medium text-[var(--app-text-primary)]">
                    {title}
                  </span>
                </span>
                <span
                  title={item.prompt ?? undefined}
                  className="mt-0.5 block truncate text-[length:var(--text-small)] text-[var(--app-text-secondary)]"
                >
                  {[location?.layoutName, item.prompt ? t("center.donePrompt", { prompt: item.prompt }) : null]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </button>
              <IconTooltipButton
                label={t("center.doneDismiss")}
                side="left"
                className="shrink-0"
                onClick={() => clearUnseen([item.sessionId])}
              >
                <X className="size-3.5" />
              </IconTooltipButton>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
