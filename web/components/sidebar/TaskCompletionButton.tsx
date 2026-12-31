import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";

interface TaskCompletionButtonProps {
  tabId: string;
  title: string;
  completedAt: number;
}

export default function TaskCompletionButton({ tabId, title, completedAt }: TaskCompletionButtonProps) {
  const { t } = useTranslation("sidebar");
  return (
    <button
      type="button"
      aria-label={t("taskBoard.markViewedFor", { title })}
      title={t("taskBoard.markViewed")}
      className="flex shrink-0 items-center gap-1 rounded-md px-1.5 py-1 text-[length:var(--text-caption)] text-[var(--app-text-secondary)] outline-none transition-colors hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)] focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
      onClick={() => useTabAttentionStore.getState().acknowledgeCompletion(tabId, completedAt)}
    >
      <Check className="size-3.5" aria-hidden="true" />
      {t("taskBoard.markViewed")}
    </button>
  );
}
