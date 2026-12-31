// 输入框底栏的暂存计数：点开可恢复或删除。没有暂存时不显示。
import "@/i18n/chatFindStashResources";
import { useState } from "react";
import { Archive, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { Popover, PopoverAnchor, PopoverContent } from "@/components/ui/popover";
import { useChatDraftStashStore } from "@/stores/useChatDraftStashStore";
import { formatKeyCombo } from "@/stores/useShortcutsStore";

export default function DraftStashButton({ draftEmpty, className, onRestore }: {
  draftEmpty: boolean;
  className?: string;
  onRestore: (id: string) => void;
}) {
  const { t } = useTranslation("chatFindStash");
  const entries = useChatDraftStashStore((state) => state.entries);
  const [open, setOpen] = useState(false);
  if (entries.length === 0) return null;
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverAnchor asChild>
        <span className="inline-flex">
          <IconTooltipButton
            label={t("stash", { total: entries.length })}
            kbd={formatKeyCombo("Ctrl+S")}
            aria-haspopup="dialog"
            aria-expanded={open}
            className={`${className ?? ""} w-auto gap-0.5 px-1.5`}
            onClick={() => setOpen((previous) => !previous)}
          >
            <Archive className="h-3.5 w-3.5" />
            <span className="text-[length:var(--text-micro)] tabular-nums">{entries.length}</span>
          </IconTooltipButton>
        </span>
      </PopoverAnchor>
      <PopoverContent
        side="top"
        align="end"
        aria-label={t("stashTitle")}
        className="w-72 border-[var(--app-border)] bg-[var(--app-panel-bg)] p-1.5 text-xs text-[var(--app-text-primary)]"
        // 恢复后焦点要去输入框，不还给这个按钮。
        onCloseAutoFocus={(event) => event.preventDefault()}
      >
        <div className="px-1.5 py-1 font-medium">{t("stashTitle")}</div>
        {!draftEmpty ? <p className="px-1.5 pb-1 text-[var(--app-text-tertiary)]">{t("stashBlocked")}</p> : null}
        <ul className="flex max-h-60 flex-col overflow-y-auto">
          {[...entries].reverse().map((entry) => {
            const attachments = entry.attachments.length + (entry.missingImages?.length ?? 0);
            const label = entry.text.trim() || entry.attachments.map((attachment) => attachment.name).join(", ");
            return (
              <li key={entry.id} className="flex min-w-0 items-center gap-1 rounded-md hover:bg-[var(--app-hover)]">
                <button
                  type="button"
                  disabled={!draftEmpty}
                  title={label.slice(0, 500)}
                  className="min-w-0 flex-1 rounded-md px-1.5 py-1 text-left focus-visible:outline focus-visible:outline-1 focus-visible:outline-[var(--app-accent)] disabled:opacity-50"
                  onClick={() => { setOpen(false); onRestore(entry.id); }}
                >
                  <span className="sr-only">{t("stashRestore")}: </span>
                  <span className="block truncate">{label.slice(0, 200)}</span>
                  <span className="block truncate text-[length:var(--text-micro)] text-[var(--app-text-tertiary)]">
                    {new Date(entry.at).toLocaleString()}
                    {attachments > 0 ? ` · ${t("stashAttachments", { total: attachments })}` : ""}
                  </span>
                </button>
                <IconTooltipButton
                  label={t("stashDelete")}
                  onClick={() => {
                    useChatDraftStashStore.getState().take(entry.id);
                    if (entries.length === 1) setOpen(false);
                  }}
                >
                  <X className="h-3.5 w-3.5" />
                </IconTooltipButton>
              </li>
            );
          })}
        </ul>
      </PopoverContent>
    </Popover>
  );
}
