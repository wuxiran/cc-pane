// 排队与插话的发送时机。订阅挂在模块上而不是组件里：标签切到后台、组件卸载后队列照样往下走。
import { agentChatService } from "@/services/agentChatService";
import { useAgentChatStore, type AgentChatSessionState } from "@/stores/useAgentChatStore";
import { useChatQueueStore, type QueuedChatMessage } from "@/stores/useChatQueueStore";
import { handleErrorSilent } from "@/utils/errorHandler";
import { parseGoalCommand } from "./chatGoal";
import { submitReservedPrompt } from "./submitReservedPrompt";
import type { SubmittedChatPrompt } from "@/stores/agentChatPromptSubmission";

/** 用户已按停止、回合还没真正结束的会话。 */
const stopping = new Set<string>();

/** 用户喊停：已排队的消息留着，但不接着发。 */
export async function stopTurn(chatId: string): Promise<void> {
  useChatQueueStore.getState().pause(chatId);
  if (useAgentChatStore.getState().chats[chatId]?.snapshot?.phase === "generating") stopping.add(chatId);
  try {
    await agentChatService.cancel(chatId);
  } catch (error) {
    stopping.delete(chatId);
    throw error;
  }
}

/** 停止之后才写的消息是「停下来改口」：回合一结束就发，不跟旧队列一起暂停。 */
export function enqueuePrompt(chatId: string, prompt: SubmittedChatPrompt, excludedMentions?: Iterable<string>): string {
  const store = useChatQueueStore.getState();
  const id = store.enqueue(chatId, prompt, excludedMentions);
  if (stopping.has(chatId)) store.promote(chatId, id, "next");
  return id;
}

export const isIdle = (chat: AgentChatSessionState | undefined): boolean =>
  Boolean(chat && chat.snapshot?.phase === "ready" && !chat.pendingPrompt && !chat.setup && !chat.replay);

/** 现在按 Enter 应该排队而不是直接发。队列暂停且会话空闲时，新消息直接发，不带动旧队列。 */
export function shouldQueue(chatId: string): boolean {
  const chat = useAgentChatStore.getState().chats[chatId];
  if (!chat?.snapshot || chat.setup) return false;
  if (chat.snapshot.phase === "generating") return true;
  if (chat.snapshot.phase !== "ready") return false;
  const queue = useChatQueueStore.getState().queues[chatId];
  return Boolean(chat.pendingPrompt || (queue && !queue.paused));
}

function submitQueued(chatId: string, message: QueuedChatMessage): void {
  const { prompt } = message;
  const token = useAgentChatStore.getState().beginPrompt(chatId, prompt);
  if (token === null) return;
  useChatQueueStore.getState().remove(chatId, message.id);
  void submitReservedPrompt(chatId, token, prompt.promptBlocks).catch((error) => {
    handleErrorSilent(error, "submit queued prompt");
    if (!useAgentChatStore.getState().chats[chatId]) return;
    // 放回队列等用户处理；同一条不再留在「重试」里，免得发两遍。
    useChatQueueStore.getState().putBack(chatId, message);
    useAgentChatStore.setState((state) => {
      if (state.chats[chatId]) state.chats[chatId].rejectedPrompt = null;
    });
  });
}

const draining = new Set<string>();
function drain(chatId: string): void {
  if (draining.has(chatId)) return;
  const queue = useChatQueueStore.getState().queues[chatId];
  const head = queue?.messages[0];
  if (!queue || !head || head.status === "steering" || queue.editing?.id === head.id) return;
  if (queue.paused && head.status !== "next") return;
  if (!isIdle(useAgentChatStore.getState().chats[chatId])) return;
  draining.add(chatId);
  try {
    submitQueued(chatId, head);
  } finally {
    draining.delete(chatId);
  }
}

useAgentChatStore.subscribe((state, previous) => {
  for (const chatId of stopping) {
    if (state.chats[chatId]?.snapshot?.phase !== "generating") stopping.delete(chatId);
  }
  for (const chatId of Object.keys(useChatQueueStore.getState().queues)) {
    const chat = state.chats[chatId];
    if (chat === previous.chats[chatId]) continue;
    const phase = chat?.snapshot?.phase;
    const rejected = chat?.rejectedPrompt && chat.rejectedPrompt !== previous.chats[chatId]?.rejectedPrompt;
    // 会话退出 / 重启，或前一条没发出去：后面的先别接着发。
    if (rejected || (phase && phase !== "ready" && phase !== "generating")) useChatQueueStore.getState().pause(chatId);
    else drain(chatId);
  }
});
useChatQueueStore.subscribe((state) => {
  for (const chatId of Object.keys(state.queues)) drain(chatId);
});

/**
 * 立即发送一条排队消息。空闲时直接发；生成中优先插进当前回合，
 * 引擎不支持插话就打断当前回合，结束后马上发它。
 */
export async function sendQueuedNow(chatId: string, id: string): Promise<void> {
  const queueStore = useChatQueueStore.getState();
  const message = queueStore.queues[chatId]?.messages.find((item) => item.id === id);
  if (!message || message.status !== "queued") return;
  const chat = useAgentChatStore.getState().chats[chatId];
  if (isIdle(chat)) {
    submitQueued(chatId, message);
    return;
  }
  // 前一条还在提交，没有可插的回合：排到最前面。
  // 正在停的回合收不了插话；`/goal` 也不能插话，那样会变成一句普通的话。
  if (chat?.snapshot?.phase !== "generating" || stopping.has(chatId) || parseGoalCommand(message.prompt.text)) {
    queueStore.promote(chatId, id, "next");
    return;
  }
  const wasPaused = queueStore.queues[chatId].paused;
  queueStore.promote(chatId, id, "steering");
  const { text, attachments, promptBlocks } = message.prompt;
  try {
    const outcome = await agentChatService.steer(chatId, promptBlocks);
    if (!useAgentChatStore.getState().chats[chatId]) return;
    if (outcome === "accepted") {
      useAgentChatStore.getState().addUserMessage(chatId, text, attachments, promptBlocks);
      queueStore.remove(chatId, id);
      return;
    }
    // 等结果的时候用户按了停止：这条也留着，不自动发。
    if (!wasPaused && useChatQueueStore.getState().queues[chatId]?.paused) {
      queueStore.putBack(chatId, message);
      return;
    }
    queueStore.promote(chatId, id, "next");
    if (outcome === "unsupported" && useAgentChatStore.getState().chats[chatId]?.snapshot?.phase === "generating") {
      await agentChatService.cancel(chatId);
    }
  } catch (error) {
    handleErrorSilent(error, "steer acp chat turn");
    const current = useChatQueueStore.getState().queues[chatId]?.messages.find((item) => item.id === id);
    if (!current) return;
    // 说不准送没送到，交给用户决定，不自动重发。
    queueStore.putBack(chatId, current);
    useAgentChatStore.getState().pushNotice(chatId, error instanceof Error ? error.message : String(error));
  }
}
