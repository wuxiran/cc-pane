// 输入框上方的待发消息：立即发送、编辑、移除；暂停后可继续。
import { CornerDownRight, Pencil, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { useChatQueueStore, type QueuedChatMessage } from "@/stores/useChatQueueStore";
import { isImeKeyEvent } from "@/utils/imeKey";
import { buildPromptBlocks } from "./chatPrompt";
import { sendQueuedNow } from "./chatQueue";
import { isSideCommand } from "./sideCommand";

const TEXT_BUTTON = "shrink-0 rounded-md px-2 py-0.5 text-[var(--app-text-secondary)] transition-colors hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)] disabled:pointer-events-none disabled:opacity-40";

function QueueEditor({ chatId, cwd, message, text }: { chatId: string; cwd: string; message: QueuedChatMessage; text: string }) {
  const { t } = useTranslation("panes");
  const store = useChatQueueStore.getState();
  const attachments = message.prompt.attachments ?? [];
  // `/side` 只在输入框里生效，不能混进排队消息发给 agent。
  const canSave = (Boolean(text.trim()) || attachments.length > 0) && !isSideCommand(text);
  const save = () => {
    if (!canSave) return;
    const next = text.trim();
    store.replacePrompt(chatId, message.id, {
      ...message.prompt,
      text: next,
      promptBlocks: buildPromptBlocks(next, attachments, cwd, new Set(message.excludedMentions)),
    });
  };
  return (
    <div className="flex min-w-0 flex-1 items-end gap-1">
      <textarea
        autoFocus
        aria-label={t("agentChatQueueEdit")}
        value={text}
        rows={Math.min(6, text.split("\n").length)}
        className="min-w-0 flex-1 resize-none bg-transparent leading-relaxed text-[var(--app-text-primary)] outline-none"
        onChange={(event) => store.setEditing(chatId, { id: message.id, text: event.target.value })}
        onKeyDown={(event) => {
          if (isImeKeyEvent(event)) return;
          if (event.key === "Enter" && !event.shiftKey) {
            event.preventDefault();
            save();
          } else if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            store.setEditing(chatId, null);
          }
        }}
      />
      <button type="button" className={TEXT_BUTTON} onClick={() => store.setEditing(chatId, null)}>{t("agentChatQueueEditCancel")}</button>
      <button type="button" className={TEXT_BUTTON} disabled={!canSave} onClick={save}>{t("agentChatQueueEditSave")}</button>
    </div>
  );
}

export default function ChatQueueList({ chatId, cwd, generating }: { chatId: string; cwd: string; generating: boolean }) {
  const { t } = useTranslation("panes");
  const queue = useChatQueueStore((state) => state.queues[chatId]);
  if (!queue) return null;
  const store = useChatQueueStore.getState();
  return (
    <div
      data-testid="chat-queue"
      className="flex max-h-48 flex-col overflow-y-auto rounded-xl border border-[var(--app-border)] bg-[var(--app-chat-composer-bg)] px-1.5 py-1 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]"
    >
      {queue.paused ? (
        <div className="flex items-center justify-between gap-2 px-1.5 py-0.5 text-[var(--app-text-tertiary)]">
          <span>{t("agentChatQueuePaused")}</span>
          <button type="button" className={TEXT_BUTTON} onClick={() => store.resume(chatId)}>{t("agentChatQueueResume")}</button>
        </div>
      ) : null}
      <ul aria-label={t("agentChatQueueLabel")} className="flex flex-col">
        {queue.messages.map((message) => {
          const label = message.prompt.text || (message.prompt.attachments ?? []).map((item) => item.name).join(", ");
          return (
            <li key={message.id} className="flex min-w-0 items-center gap-1 rounded-lg px-1.5 py-0.5 hover:bg-[var(--app-hover)]">
              {queue.editing?.id === message.id ? (
                <QueueEditor chatId={chatId} cwd={cwd} message={message} text={queue.editing.text} />
              ) : (
                <>
                  <span className="min-w-0 flex-1 truncate" title={label}>{label}</span>
                  {message.status !== "queued" ? (
                    <span className="shrink-0 text-[var(--app-text-tertiary)]">
                      {t(message.status === "steering" ? "agentChatQueueSteering" : "agentChatQueueNext")}
                    </span>
                  ) : (
                    <IconTooltipButton
                      label={t(generating ? "agentChatQueueSteer" : "agentChatQueueSendNow")}
                      onClick={() => void sendQueuedNow(chatId, message.id)}
                    >
                      <CornerDownRight className="h-3.5 w-3.5" />
                    </IconTooltipButton>
                  )}
                  <IconTooltipButton
                    label={t("agentChatQueueEdit")}
                    disabled={message.status === "steering"}
                    onClick={() => store.setEditing(chatId, { id: message.id, text: message.prompt.text })}
                  >
                    <Pencil className="h-3.5 w-3.5" />
                  </IconTooltipButton>
                  <IconTooltipButton
                    label={t("agentChatQueueRemove")}
                    disabled={message.status === "steering"}
                    onClick={() => store.remove(chatId, message.id)}
                  >
                    <X className="h-3.5 w-3.5" />
                  </IconTooltipButton>
                </>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
