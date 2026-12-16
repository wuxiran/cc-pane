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

/**
 * 归属容差：hook 推来的输入与「进入运行态」谁先到不确定，输入可能比记下的轮次开始早一点。
 */
export const PROMPT_TURN_LEAD_MS = 2_000;

/**
 * 一句输入是否属于 [turnStartedAt, turnEndedAt] 这一轮：早于本轮开始（减容差）是上一轮的，
 * 晚于本轮结束是之后某轮的——都不收。来源时刻 / 轮次开始不明时不归属（宁缺毋错）。
 */
export function promptForTurn(
  prompt: string | null | undefined,
  promptAt: number | null | undefined,
  turnStartedAt: number | null | undefined,
  turnEndedAt: number,
): string | undefined {
  if (!promptAt || turnStartedAt == null) return undefined;
  if (promptAt < turnStartedAt - PROMPT_TURN_LEAD_MS) return undefined;
  if (promptAt > turnEndedAt) return undefined;
  return clampNotificationPrompt(prompt);
}

/** 会话最近一轮的开始时刻；该轮在 `turnEndedAt` 之后才开始（已是更新的一轮）则视为不明。 */
export function turnStartedBefore(sessionId: string, turnEndedAt: number): number | undefined {
  const at = useSessionPromptStore.getState().turnStartedAt[sessionId];
  return at !== undefined && at <= turnEndedAt ? at : undefined;
}

/** 属于「在 turnEndedAt 结束、从 turnStartedAt 开始的那一轮」的输入；不确定就 undefined。 */
export function sessionPromptForTurn(
  sessionId: string,
  turnStartedAt: number | undefined,
  turnEndedAt: number,
): string | undefined {
  const state = useSessionPromptStore.getState();
  return promptForTurn(state.prompts[sessionId], state.promptAt[sessionId], turnStartedAt, turnEndedAt);
}
