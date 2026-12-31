import "@/i18n/chatFindStashResources";
import { useEffect, useMemo } from "react";
import { Square, Volume2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "@/components/ui/toast";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { hasSpeakableText, startReadAloud, stopReadAloud, useReadAloudStore, watchReadAloudVoices } from "./chatReadAloud";

export default function ReadAloudButton({ chatId, turnId, text }: { chatId: string; turnId: string; text: string }) {
  const { t } = useTranslation("chatFindStash");
  const available = useReadAloudStore((state) => state.available);
  const speaking = useReadAloudStore((state) => state.speaking?.chatId === chatId && state.speaking.turnId === turnId);
  const speakable = useMemo(() => available && hasSpeakableText(text), [available, text]);
  useEffect(watchReadAloudVoices, []);
  if (!speakable) return null;
  const failed = () => toast.error(t("readAloudFailed"));
  return (
    <IconTooltipButton
      label={t(speaking ? "readAloudStop" : "readAloud")}
      aria-pressed={speaking}
      className={speaking ? "text-[var(--app-accent)]" : "text-[var(--app-text-tertiary)]"}
      onClick={() => {
        if (speaking) stopReadAloud();
        else if (!startReadAloud(chatId, turnId, text, failed)) failed();
      }}
    >
      {speaking ? <Square className="h-3 w-3 fill-current" /> : <Volume2 className="h-3 w-3" />}
    </IconTooltipButton>
  );
}
