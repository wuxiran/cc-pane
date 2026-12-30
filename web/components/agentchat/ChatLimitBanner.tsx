// 输入框上方的额度提示：什么时候重置，要不要到点自动继续。
import { useEffect, useState } from "react";
import { Hourglass, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import "@/i18n/chatLimitResources";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatLimitStore } from "@/stores/useChatLimitStore";
import { continueAfterLimit } from "./chatLimitResume";
import { isIdle } from "./chatQueue";

const BUTTON = "shrink-0 rounded-md border border-[var(--app-border)] px-2 py-0.5 text-[var(--app-text-primary)] transition-colors hover:bg-[var(--app-hover)] disabled:pointer-events-none disabled:opacity-40";

/** 本地时间；不是今天就带上日期。 */
export function formatResetTime(resetsAt: number, now: number, locale: string): string {
  const date = new Date(resetsAt);
  const sameDay = date.toDateString() === new Date(now).toDateString();
  return date.toLocaleString(locale, {
    ...(sameDay ? {} : { month: "short", day: "numeric", weekday: "short" }),
    hour: "numeric",
    minute: "2-digit",
  });
}

export default function ChatLimitBanner({ chatId }: { chatId: string }) {
  const { t, i18n } = useTranslation("chatLimit");
  const limit = useChatLimitStore((state) => state.limits[chatId]);
  const idle = useAgentChatStore((state) => isIdle(state.chats[chatId]));
  const ended = useAgentChatStore((state) => {
    const phase = state.chats[chatId]?.snapshot?.phase;
    return phase === "exited" || phase === "failed";
  });
  const [now, setNow] = useState(Date.now);
  const resetsAt = limit?.resetsAt ?? null;
  // 停在页面上时，过了重置时间要换成「继续」。
  useEffect(() => {
    setNow(Date.now());
    if (resetsAt === null) return;
    const timer = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(timer);
  }, [resetsAt]);

  if (!limit || limit.status === "sending") return null;
  const store = useChatLimitStore.getState();
  const armed = limit.status === "armed";
  const canSchedule = limit.status === "waiting" && resetsAt !== null && resetsAt > now;
  const detail = ended ? t("ended")
    : armed ? t("armed")
      : limit.status === "failed" ? t("sendFailed")
        : canSchedule ? t("keepOpen") : null;
  const reset = resetsAt === null ? t("resetUnknown")
    : resetsAt > now ? t("resetsAt", { time: formatResetTime(resetsAt, now, i18n.language) }) : t("resetPassed");

  return (
    <div className="px-3 pb-1.5">
      <div
        role="status"
        data-testid="chat-limit-banner"
        className="mx-auto flex max-w-[var(--agent-chat-reading-width,48rem)] flex-wrap items-center gap-2 rounded-xl border border-[var(--app-border)] bg-[var(--app-chat-composer-bg)] px-3 py-1.5 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]"
      >
        <Hourglass className="h-3.5 w-3.5 shrink-0 text-[var(--app-text-tertiary)]" />
        <span className="min-w-0 flex-1 basis-48">
          <span className="text-[var(--app-text-primary)]">{t("reached")}</span> {reset}{detail ? ` ${detail}` : ""}
        </span>
        {ended ? null : armed ? (
          <button type="button" className={BUTTON} onClick={() => store.disarm(chatId)}>{t("cancel")}</button>
        ) : canSchedule ? (
          <button type="button" className={BUTTON} onClick={() => store.arm(chatId)}>{t("resumeAtReset")}</button>
        ) : (
          <button type="button" className={BUTTON} disabled={!idle} onClick={() => continueAfterLimit(chatId)}>{t("continue")}</button>
        )}
        {armed ? null : (
          <IconTooltipButton label={t("dismiss")} onClick={() => store.clear(chatId)}>
            <X className="h-3.5 w-3.5" />
          </IconTooltipButton>
        )}
      </div>
    </div>
  );
}
