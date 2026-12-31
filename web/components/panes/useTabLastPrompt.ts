// 标签的小标题：这个会话里你最后发的那句话。
// 终端取 useSessionPromptStore（hook 实时推送 + 转录补读），对话取最后一条用户消息；
// 分屏标签跟着当前激活的那一格走。
import { useEffect } from "react";
import { ensureSessionPrompt } from "@/components/layoutbar/useSessionPromptBridge";
import { activeTerminalLeaf } from "@/lib/paneSessions";
import { useAgentChatStore, type AgentChatSessionState } from "@/stores/useAgentChatStore";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import type { Tab } from "@/types";

/** 小标题只有一行，多出来的留给悬停提示也没意义。 */
const MAX_CHARS = 200;

export function oneLinePrompt(text: string | null | undefined): string | null {
  const line = text?.replace(/\s+/g, " ").trim();
  if (!line) return null;
  const chars = Array.from(line);
  return chars.length > MAX_CHARS ? `${chars.slice(0, MAX_CHARS).join("")}…` : line;
}

/** 最后一条你发的消息；别的对话交来的（origin = chat）不算。 */
export function lastUserText(chat: AgentChatSessionState | undefined): string | null {
  const items = chat?.items ?? [];
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item.type === "user" && item.origin !== "chat" && item.text.trim()) return item.text;
  }
  return null;
}

export function useTabLastPrompt(tab: Tab): string | null {
  const leaf = activeTerminalLeaf(tab);
  const sessionId = tab.contentType === "terminal" ? (leaf ? leaf.sessionId : tab.sessionId) : null;
  const isAgent = Boolean(tab.cliTool && tab.cliTool !== "none");
  const terminalPrompt = useSessionPromptStore((s) => (sessionId ? s.prompts[sessionId] : undefined));
  const chatPrompt = useAgentChatStore((s) =>
    tab.contentType === "agent-chat" ? lastUserText(s.chats[tab.id]) : null,
  );

  // 重启后内存里没有，补读一次；普通 shell 没有可读的转录。
  const missing = isAgent && !terminalPrompt ? sessionId : null;
  useEffect(() => {
    if (missing) ensureSessionPrompt(missing);
  }, [missing]);

  const prompt = oneLinePrompt(terminalPrompt ?? chatPrompt);
  return prompt === oneLinePrompt(tab.title) ? null : prompt;
}
