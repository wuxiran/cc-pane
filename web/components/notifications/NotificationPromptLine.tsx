// 「你的输入：…」一行：最多两行、超出省略，悬停看全文。通知卡 / 卡片窗口 / 历史行共用。
import { useTranslation } from "react-i18next";

export interface NotificationPromptLineProps {
  prompt: string;
  /** 历史行更紧凑：只占一行 */
  compact?: boolean;
  className?: string;
}

export default function NotificationPromptLine({ prompt, compact = false, className }: NotificationPromptLineProps) {
  const { t } = useTranslation("notifications");
  const text = t("center.lastPrompt", { prompt });
  return (
    <span
      data-testid="notification-last-prompt"
      title={text}
      className={`${compact ? "block truncate" : "line-clamp-2 whitespace-pre-wrap break-words"} text-[length:var(--text-caption)] text-[var(--app-text-secondary)] ${className ?? ""}`}
    >
      {text}
    </span>
  );
}
