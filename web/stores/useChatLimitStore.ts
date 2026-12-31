// 因订阅额度用尽而停下的对话。只管数据和失效条件，发送时机在 components/agentchat/chatLimitResume.ts。
// 只存内存：关掉应用就不会再自动继续，横幅上写明了。
import { create } from "zustand";
import { useAgentChatStore } from "./useAgentChatStore";
import { useChatQueueStore } from "./useChatQueueStore";

/** 用户开启一次后，最多自动发这么多条「继续」。 */
export const MAX_AUTO_RESUMES = 3;

export interface ChatLimit {
  /** 重置时间只对这个引擎、运行配置和会话有效。 */
  engineId: string;
  profileId: string | null;
  sessionId: string | null;
  /** 毫秒；null = 不知道。 */
  resetsAt: number | null;
  /**
   * waiting：等用户决定；armed：到点自动继续；failed：「继续」没发成，不再自动重试；
   * sending：「继续」已交出去，这一轮还没结束。
   */
  status: "waiting" | "armed" | "sending" | "failed";
  /** sending 的这一条是不是自动发的。 */
  automatic: boolean;
  /** 本次开启后已自动发了几条。 */
  attempts: number;
  /** 队列是被这次额度中断暂停的，继续时一并恢复。 */
  resumeQueue: boolean;
}

interface ChatLimitStore {
  limits: Record<string, ChatLimit>;
  put: (chatId: string, limit: ChatLimit) => void;
  arm: (chatId: string) => void;
  disarm: (chatId: string) => void;
  clear: (chatId: string) => void;
}

export const useChatLimitStore = create<ChatLimitStore>((set, get) => ({
  limits: {},
  put: (chatId, limit) => set((state) => ({ limits: { ...state.limits, [chatId]: limit } })),
  arm: (chatId) => {
    const limit = get().limits[chatId];
    if (limit?.status === "waiting" && limit.resetsAt !== null) get().put(chatId, { ...limit, status: "armed", attempts: 0 });
  },
  disarm: (chatId) => {
    const limit = get().limits[chatId];
    if (limit?.status === "armed") get().put(chatId, { ...limit, status: "waiting" });
  },
  clear: (chatId) => set((state) => {
    if (!state.limits[chatId]) return state;
    const limits = { ...state.limits };
    delete limits[chatId];
    return { limits };
  }),
}));

/** 回合结束时调用，要早于队列自己的暂停。`usageLimit` 由后端识别，旧版 daemon 没有这个字段。 */
export function noteTurnLimit(chatId: string, usageLimit: { resetsAt?: number | null } | undefined): void {
  const store = useChatLimitStore.getState();
  const snapshot = useAgentChatStore.getState().chats[chatId]?.snapshot;
  if (!usageLimit || !snapshot) {
    store.clear(chatId);
    return;
  }
  const previous = store.limits[chatId];
  const reported = usageLimit.resetsAt;
  const resetsAt = typeof reported === "number" && reported > Date.now() ? reported : null;
  // 自动发的那一条又撞上额度：只有重置时间确实更晚才接着等，且有次数上限。
  const again = previous?.status === "sending" && previous.automatic && previous.attempts < MAX_AUTO_RESUMES
    && resetsAt !== null && previous.resetsAt !== null && resetsAt > previous.resetsAt;
  const queue = useChatQueueStore.getState().queues[chatId];
  store.put(chatId, {
    engineId: snapshot.engineId,
    profileId: snapshot.launchProfileId ?? null,
    sessionId: snapshot.acpSessionId ?? null,
    resetsAt,
    status: again ? "armed" : "waiting",
    automatic: false,
    attempts: again ? previous.attempts : 0,
    resumeQueue: Boolean(queue && !queue.paused),
  });
  // 等着插话的那条也一起停下，现在发出去只会再失败一次。
  useChatQueueStore.getState().pause(chatId);
}

useAgentChatStore.subscribe((state, previous) => {
  const store = useChatLimitStore.getState();
  for (const [chatId, limit] of Object.entries(store.limits)) {
    const chat = state.chats[chatId];
    const before = previous.chats[chatId];
    if (chat === before) continue;
    const snapshot = chat?.snapshot;
    if (!snapshot || snapshot.engineId !== limit.engineId || (snapshot.launchProfileId ?? null) !== limit.profileId) {
      store.clear(chatId);
      continue;
    }
    if (snapshot.phase === "exited" || snapshot.phase === "failed") {
      if (limit.status === "sending") store.clear(chatId);
      else store.disarm(chatId);
      continue;
    }
    if (snapshot.phase === "ready" && (snapshot.acpSessionId ?? null) !== limit.sessionId) {
      store.clear(chatId);
      continue;
    }
    if (limit.status === "sending") continue;
    // 用户自己发了消息（包括从手机发的）就不用再替他继续。
    const submitted = chat.pendingPrompt && chat.pendingPrompt.token !== before?.pendingPrompt?.token;
    if (submitted || (snapshot.phase === "generating" && before?.snapshot?.phase !== "generating")) store.clear(chatId);
  }
});
