// 把一段文字引用进某个对话的输入框草稿：只追加，不覆盖，不发送。
import { acquireChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { quoteLines } from "./codexHandoffPrompt";

/** Markdown 引用块，后面留一个空行接着写。 */
export function quoteBlock(source: string): string {
  const text = source.replace(/\r\n?/g, "\n").trim();
  return text ? `${quoteLines(text)}\n\n` : "";
}

export function appendQuoteToDraft(chatId: string, source: string): boolean {
  const quote = quoteBlock(source);
  if (!quote) return false;
  const existing = useAgentChatDraftStore.getState().drafts[chatId]?.text ?? "";
  const lead = existing.trim() ? `${existing.trimEnd()}\n\n` : "";
  useAgentChatDraftStore.getState().setText(chatId, acquireChatDraft(chatId), `${lead}${quote}`);
  return true;
}

/** 等草稿渲染进输入框后聚焦，光标放到末尾。 */
export function focusComposerIn(shell: Element | null | undefined): void {
  requestAnimationFrame(() => {
    const input = shell?.querySelector<HTMLTextAreaElement>("textarea[data-pane-focus-target]");
    if (!input) return;
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
    input.scrollTop = input.scrollHeight;
  });
}
