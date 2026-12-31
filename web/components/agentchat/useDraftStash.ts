import "@/i18n/chatFindStashResources";
import { useCallback, type KeyboardEvent, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { filesystemService } from "@/services/filesystemService";
import { isTauriRuntime } from "@/services/runtime";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { isChatDraftCurrent, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { useBotAskStore } from "@/stores/useBotAskStore";
import { useChatDraftStashStore } from "@/stores/useChatDraftStashStore";
import type { AgentChatAttachment } from "@/types/agentChat";
import { isImeKeyEvent } from "@/utils/imeKey";
import { isAppModKey } from "./chatShortcutKeys";

const isDraftEmpty = (chatId: string) => {
  const draft = useAgentChatDraftStore.getState().drafts[chatId];
  return !draft?.text.trim() && !draft?.attachments.length;
};

/** 粘贴落盘的文件会按截图保留天数清理，恢复时查一下还在不在。 */
async function missingFiles(attachments: readonly AgentChatAttachment[]): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const checks = attachments.filter((attachment) => attachment.path && !attachment.data).map(async (attachment) => {
    try { await filesystemService.getEntryInfo(attachment.path as string); return []; }
    catch { return [attachment.name]; }
  });
  return (await Promise.all(checks)).flat();
}

export function useDraftStash({ chatId, draftToken, textareaRef, onReplace }: {
  chatId: string;
  draftToken: number;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  /** 草稿被整体换掉（清空或恢复）。 */
  onReplace: () => void;
}) {
  const { t } = useTranslation("chatFindStash");

  const restore = useCallback((id: string) => {
    if (!isChatDraftCurrent(chatId, draftToken) || !isDraftEmpty(chatId)) return;
    const entry = useChatDraftStashStore.getState().take(id);
    if (!entry) return;
    const drafts = useAgentChatDraftStore.getState();
    drafts.setText(chatId, draftToken, entry.text);
    drafts.addAttachments(chatId, draftToken, entry.attachments);
    entry.mentions.forEach((mention) => useBotAskStore.getState().addMention(chatId, mention));
    onReplace();
    const notice = (text: string) => useAgentChatStore.getState().pushNotice(chatId, text);
    if (entry.missingImages?.length) notice(t("stashImagesLost", { names: entry.missingImages.join(", ") }));
    void missingFiles(entry.attachments).then((names) => {
      if (names.length > 0 && isChatDraftCurrent(chatId, draftToken)) notice(t("stashFilesMissing", { names: names.join(", ") }));
    });
    requestAnimationFrame(() => {
      const element = textareaRef.current;
      element?.focus();
      element?.setSelectionRange(element.value.length, element.value.length);
    });
  }, [chatId, draftToken, onReplace, t, textareaRef]);

  const stash = useCallback(() => {
    const draft = useAgentChatDraftStore.getState().drafts[chatId];
    if (!draft || !isChatDraftCurrent(chatId, draftToken)) return;
    const mentions = useBotAskStore.getState().mentions[chatId] ?? [];
    const durability = useChatDraftStashStore.getState().add({ text: draft.text, attachments: draft.attachments, mentions });
    if (durability === "full") {
      useAgentChatStore.getState().pushNotice(chatId, t("stashFull"));
      return;
    }
    useAgentChatDraftStore.getState().setText(chatId, draftToken, "");
    useAgentChatDraftStore.getState().clearAttachments(chatId, draftToken);
    useBotAskStore.getState().clearMentions(chatId);
    onReplace();
    if (durability !== "saved") {
      useAgentChatStore.getState().pushNotice(chatId, t(durability === "memory-only" ? "stashMemoryOnly" : "stashNotSaved"));
    }
  }, [chatId, draftToken, onReplace, t]);

  /** ⌘S / Ctrl+S：有草稿就暂存，空输入框就恢复最新一份。挂在输入框上，不影响编辑器的保存键。 */
  const handleStashKey = useCallback((event: KeyboardEvent): boolean => {
    if (event.key.toLowerCase() !== "s" || event.shiftKey || !isAppModKey(event) || isImeKeyEvent(event)) return false;
    event.preventDefault();
    // 按住不放会连发：不拦的话刚暂存又立刻恢复。
    if (event.repeat) return true;
    if (!isDraftEmpty(chatId)) stash();
    else {
      const { entries } = useChatDraftStashStore.getState();
      const newest = entries[entries.length - 1];
      if (newest) restore(newest.id);
    }
    return true;
  }, [chatId, restore, stash]);

  return { restore, handleStashKey };
}
