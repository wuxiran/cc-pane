import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ContextMenuItem } from "@/components/ui/context-menu";
import { useTabAttentionStore } from "@/stores/useTabAttentionStore";

export default function CompletionMenuItem({ tabId }: { tabId: string }) {
  const { t } = useTranslation("sidebar");
  const entry = useTabAttentionStore((state) => state.entries[tabId]);
  if (entry?.reason !== "completed") return null;
  return (
    <ContextMenuItem onSelect={() => useTabAttentionStore.getState().acknowledgeCompletion(tabId, entry.at)}>
      <Check aria-hidden="true" /> {t("taskBoard.markViewed")}
    </ContextMenuItem>
  );
}
