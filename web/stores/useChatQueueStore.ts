// Agent Chat 的待发消息队列。只管数据，发送时机在 components/agentchat/chatQueue.ts。
// 只存内存，和草稿一致；关闭标签时随会话一起丢弃。
import { create } from "zustand";
import type { SubmittedChatPrompt } from "./agentChatPromptSubmission";

export interface QueuedChatMessage {
  id: string;
  prompt: SubmittedChatPrompt;
  /** 命中 Bot / 引擎的 `@token`，编辑后重新组装 blocks 时仍不当文件。 */
  excludedMentions: string[];
  /**
   * queued：等前面的都发完；steering：正在插进当前回合，结果未定，谁都不能动它；
   * next：用户点了插话但这一轮收不了，回合一结束就发，不受暂停影响。
   */
  status: "queued" | "steering" | "next";
}

export interface ChatQueue {
  messages: QueuedChatMessage[];
  /** 用户停止、回合出错或会话退出后暂停，等用户点继续。 */
  paused: boolean;
  /** 正在改的那条先不发出去。 */
  editing: { id: string; text: string } | null;
}

interface ChatQueueStore {
  queues: Record<string, ChatQueue>;
  enqueue: (chatId: string, prompt: SubmittedChatPrompt, excludedMentions?: Iterable<string>) => string;
  /** 发送失败时放回最前面并暂停。 */
  putBack: (chatId: string, message: QueuedChatMessage) => void;
  remove: (chatId: string, id: string) => void;
  /** 标成插话中 / 下一条，并提到普通排队消息前面。 */
  promote: (chatId: string, id: string, status: "steering" | "next") => void;
  replacePrompt: (chatId: string, id: string, prompt: SubmittedChatPrompt) => void;
  setEditing: (chatId: string, editing: ChatQueue["editing"]) => void;
  pause: (chatId: string) => void;
  resume: (chatId: string) => void;
  drop: (chatId: string) => void;
}

let sequence = 0;

export const useChatQueueStore = create<ChatQueueStore>((set) => {
  const update = (chatId: string, change: (queue: ChatQueue) => ChatQueue) => set((state) => {
    const queue = state.queues[chatId];
    if (!queue) return state;
    const next = change(queue);
    if (next === queue) return state;
    const queues = { ...state.queues };
    if (next.messages.length === 0) delete queues[chatId];
    else queues[chatId] = next;
    return { queues };
  });
  return {
    queues: {},
    enqueue: (chatId, prompt, excludedMentions = []) => {
      const id = `queued-${++sequence}`;
      const message: QueuedChatMessage = { id, prompt, excludedMentions: [...excludedMentions], status: "queued" };
      set((state) => {
        const queue = state.queues[chatId] ?? { messages: [], paused: false, editing: null };
        return { queues: { ...state.queues, [chatId]: { ...queue, messages: [...queue.messages, message] } } };
      });
      return id;
    },
    putBack: (chatId, message) => set((state) => {
      const queue = state.queues[chatId] ?? { messages: [], paused: true, editing: null };
      const messages = [{ ...message, status: "queued" as const }, ...queue.messages.filter((item) => item.id !== message.id)];
      return { queues: { ...state.queues, [chatId]: { ...queue, messages, paused: true } } };
    }),
    remove: (chatId, id) => update(chatId, (queue) => ({
      ...queue,
      messages: queue.messages.filter((message) => message.id !== id),
      editing: queue.editing?.id === id ? null : queue.editing,
    })),
    promote: (chatId, id, status) => update(chatId, (queue) => {
      const message = queue.messages.find((item) => item.id === id);
      if (!message) return queue;
      const others = queue.messages.filter((item) => item.id !== id);
      // 先插的话先发：排在已有的插话后面。
      const urgent = message.status === "queued" ? others.filter((item) => item.status !== "queued").length
        : queue.messages.indexOf(message);
      return { ...queue, messages: [...others.slice(0, urgent), { ...message, status }, ...others.slice(urgent)] };
    }),
    replacePrompt: (chatId, id, prompt) => update(chatId, (queue) => ({
      ...queue,
      messages: queue.messages.map((message) => message.id === id ? { ...message, prompt } : message),
      editing: queue.editing?.id === id ? null : queue.editing,
    })),
    setEditing: (chatId, editing) => update(chatId, (queue) => ({ ...queue, editing })),
    pause: (chatId) => update(chatId, (queue) => {
      if (queue.paused && !queue.messages.some((message) => message.status === "next")) return queue;
      return {
        ...queue,
        paused: true,
        messages: queue.messages.map((message) => message.status === "next" ? { ...message, status: "queued" } : message),
      };
    }),
    resume: (chatId) => update(chatId, (queue) => ({ ...queue, paused: false })),
    drop: (chatId) => set((state) => {
      if (!state.queues[chatId]) return state;
      const queues = { ...state.queues };
      delete queues[chatId];
      return { queues };
    }),
  };
});

/** 回合没有正常结束就暂停；为插话而打断的除外，那条消息正等着发。 */
export function pauseQueueAfterTurn(chatId: string, stopReason: string): void {
  if (stopReason === "end_turn") return;
  const queue = useChatQueueStore.getState().queues[chatId];
  if (!queue || queue.messages.some((message) => message.status === "next")) return;
  useChatQueueStore.getState().pause(chatId);
}
