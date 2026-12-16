// 卡片窗口里的一张卡：复用主窗口的 NotificationCard / NotificationInputCard 骨架，
// 只替换标题（状态 · 任务标题）、元信息（项目 · CLI · 耗时）与动作行：
// 会话在主窗口布局里 → 「弹出终端 / 去布局」两个明确去向；不在布局（快捷终端、无标签）→ 「查看」。
import { useTranslation } from "react-i18next";
import type { SessionDirectoryEntry } from "@/ccchan/types";
import NotificationCard from "@/components/notifications/NotificationCard";
import NotificationInputCard from "@/components/notifications/NotificationInputCard";
import { formatRelativeTime } from "@/components/notifications/notificationActions";
import SessionLocationActions from "@/components/notifications/SessionLocationActions";
import { Button } from "@/components/ui/button";
import type { NotifyPopupCard as PopupCard } from "@/services/notifyPopupService";
import { canReply, cardHeadingSubject, cardMetaParts, toNotificationRecord } from "./notifyPopupModel";

export interface NotifyPopupCardProps {
  card: PopupCard;
  entry: SessionDirectoryEntry | undefined;
  respondedAt?: number;
  /** 这张卡快照下来的「你的输入」（卡片出现时会话的最后输入） */
  lastPrompt?: string;
  onView: (card: PopupCard) => void;
  onPopOut: (card: PopupCard) => void;
  onGoToLayout: (card: PopupCard) => void;
  onDismiss: (card: PopupCard) => void;
  onReply: (card: PopupCard, text: string) => Promise<void>;
}

export default function NotifyPopupCard({
  card,
  entry,
  respondedAt,
  lastPrompt,
  onView,
  onPopOut,
  onGoToLayout,
  onDismiss,
  onReply,
}: NotifyPopupCardProps) {
  const { t } = useTranslation("notifications");
  const record = toNotificationRecord(card, respondedAt, lastPrompt);
  const projectInHeading = Boolean(lastPrompt && entry?.projectName?.trim());
  const heading = `${t(`notifyPopup.status.${card.category}` as never)} · ${cardHeadingSubject(card, entry, Boolean(lastPrompt))}`;
  const parts = cardMetaParts(card, entry, (value) => t("notifyPopup.duration", { value }), projectInHeading);
  parts.push(formatRelativeTime(card.timestamp, t));
  const meta = parts.join(" · ");
  const dismiss = () => onDismiss(card);

  const actions = respondedAt !== undefined ? null : entry?.inLayout ? (
    <SessionLocationActions
      layoutName={entry.layoutName}
      paneIndex={entry.paneIndex}
      onPopOut={() => onPopOut(card)}
      onGoToLayout={() => onGoToLayout(card)}
    />
  ) : (
    <Button
      size="sm"
      variant="secondary"
      className="h-6 px-2 text-[length:var(--text-small)]"
      onClick={() => onView(card)}
    >
      {t("notifyPopup.view")}
    </Button>
  );
  const cardProps = { heading, meta, showPreferenceControls: false } as const;

  if (!canReply(entry)) {
    return <NotificationCard record={record} onDismiss={dismiss} actions={actions} {...cardProps} />;
  }
  return (
    <NotificationInputCard
      record={{
        ...record,
        inputPlaceholder: record.inputPlaceholder
          ?? (card.category === "waiting" ? undefined : t("notifyPopup.replyPlaceholder")),
      }}
      onDismiss={dismiss}
      sessionAlive
      onRespond={(text) => onReply(card, text)}
      actions={actions}
      cardProps={cardProps}
    />
  );
}
