// 通知卡上的「你的输入」：会话最后一次用户输入的取值与截断。
// 数据源是 useSessionPromptStore（Claude / Grok 由 UserPromptSubmit hook 实时推送，
// Codex 等在新一轮开始后从转录补读）——主窗口布局条气泡用的同一份。
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";

/** 卡片上最多带这么多字符（上游已截到 200，这里再兜一道，防将来来源变长）。 */
export const NOTIFICATION_PROMPT_MAX_CHARS = 300;

/** 去首尾空白、按字符（非 UTF-16 码元）截断；空串返回 undefined。 */
export function clampNotificationPrompt(text: string | null | undefined): string | undefined {
  const trimmed = text?.trim();
  if (!trimmed) return undefined;
  const chars = Array.from(trimmed);
  if (chars.length <= NOTIFICATION_PROMPT_MAX_CHARS) return trimmed;
  return `${chars.slice(0, NOTIFICATION_PROMPT_MAX_CHARS).join("")}…`;
}

/** 会话此刻已知的最后一次用户输入（没有 / 没会话则 undefined）。 */
export function currentSessionPrompt(sessionId: string | undefined): string | undefined {
  if (!sessionId) return undefined;
  return clampNotificationPrompt(useSessionPromptStore.getState().prompts[sessionId]);
}
