// 输入框上方：侧边对话正在打开 / 没打开的原因。只在这里提示，不写进对话。
import "@/i18n/sideChatResources";
import { Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { useSideChatStore } from "@/stores/useSideChatStore";

export default function SideChatStatus({ chatId }: { chatId: string }) {
  const { t } = useTranslation("sideChat");
  const opening = useSideChatStore((state) => state.openings[chatId]);
  if (!opening) return null;
  if (opening.error === null) {
    return (
      <div role="status" className="flex items-center gap-1.5 px-1 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
        <Loader2 className="h-3 w-3 animate-spin" aria-hidden="true" />
        {t("opening")}
      </div>
    );
  }
  return (
    <div role="alert" className="flex items-start gap-1 px-1 text-[length:var(--text-caption)] text-[var(--app-status-danger)]">
      <span className="min-w-0 flex-1 break-words py-0.5">{opening.error}</span>
      <IconTooltipButton label={t("dismiss")} onClick={() => useSideChatStore.getState().setOpening(chatId, null)}>
        <X className="h-3 w-3" />
      </IconTooltipButton>
    </div>
  );
}
