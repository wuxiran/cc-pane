// 把终端标签拖到 Agent 对话 / CLI 终端上：在目标输入框里放一条终端引用，不自动发送。
// 目标 agent 凭引用里的 id 用 ccpanes MCP 读输出、发命令或发消息。
import i18n from "@/i18n";
import { appendToStartPageDraft } from "@/components/agentchat/pendingDraft";
import { activeTerminalLeaf } from "@/lib/paneSessions";
import { terminalService } from "@/services/terminalService";
import { acquireChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import type { Tab } from "@/types";
import { getErrorCode, translateError } from "@/utils/errorTranslation";

const MAX_TITLE = 60;

function terminalOf(tab: Tab | undefined): { sessionId: string; isAgent: boolean } | null {
  if (!tab || tab.contentType !== "terminal") return null;
  const leaf = activeTerminalLeaf(tab);
  const sessionId = leaf ? leaf.sessionId : tab.sessionId;
  if (!sessionId || leaf?.disconnected || leaf?.leaseReadOnly) return null;
  const cliTool = leaf?.cliTool ?? tab.cliTool ?? ((leaf?.launchClaude ?? tab.launchClaude) ? "claude" : "none");
  return { sessionId, isAgent: cliTool !== "none" };
}

/** `target` 能不能接收 `source` 的引用：源是活着的终端，目标是 Agent 对话或正在跑的 CLI。 */
export function canReferenceTerminal(source: Tab | undefined, target: Tab | undefined): boolean {
  if (!source || !target || source.id === target.id || !terminalOf(source)) return false;
  return target.contentType === "agent-chat" || terminalOf(target)?.isAgent === true;
}

/**
 * 标题可能来自终端程序的输出（OSC 标题），会被写进另一个 CLI 的输入框：
 * 去掉换行与控制字符，否则换行会直接变成「提交」。
 */
export function safeReferenceTitle(title: string): string {
  const clean = title.replace(/[\p{C}\p{Zl}\p{Zp}\s]+/gu, " ").replace(/[[\]「」]/g, "").trim();
  const chars = [...clean];
  return chars.length > MAX_TITLE ? `${chars.slice(0, MAX_TITLE).join("")}…` : clean;
}

export function terminalReferenceText(source: Tab): string | null {
  const terminal = terminalOf(source);
  if (!terminal) return null;
  return i18n.t(terminal.isAgent ? "terminalReference.agent" : "terminalReference.shell", {
    ns: "panes",
    title: safeReferenceTitle(source.title),
    sessionId: terminal.sessionId,
    tabId: source.id,
    interpolation: { escapeValue: false },
  });
}

/** 放进目标输入框；不能放返回 false，写入失败抛错。 */
export async function insertTerminalReference(source: Tab, target: Tab): Promise<boolean> {
  if (!canReferenceTerminal(source, target)) return false;
  const text = terminalReferenceText(source);
  if (!text) return false;
  if (target.contentType === "agent-chat") {
    if (!appendToStartPageDraft(target.id, `${text} `)) {
      useAgentChatDraftStore.getState().appendText(target.id, acquireChatDraft(target.id), `${text} `);
    }
    return true;
  }
  await terminalService.paste(terminalOf(target)!.sessionId, `${text} `);
  return true;
}

/** 写入失败的提示。REST 通道的错误是 `[CODE] message` 纯文本，按错误码再查一次翻译。 */
export function terminalReferenceError(error: unknown): string {
  const key = `errors:${getErrorCode(error)}`;
  return i18n.exists(key) ? i18n.t(key as "errors:UNKNOWN_ERROR") : translateError(error);
}
