// 额度重置后继续对话。订阅和定时器挂在模块上：标签切到后台、组件卸载后照样到点继续。
import i18n from "@/i18n";
import "@/i18n/chatLimitResources";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatLimitStore, type ChatLimit } from "@/stores/useChatLimitStore";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import { handleErrorSilent } from "@/utils/errorHandler";
import { isIdle } from "./chatQueue";
import { submitReservedPrompt } from "./submitReservedPrompt";

/** 短间隔对墙上时间：不受睡眠影响，也不碰 setTimeout 的 24.8 天上限。 */
const CHECK_INTERVAL_MS = 15_000;
/** 两边时钟可能差一点，过了重置时间再稍等，免得白发一条。 */
const RESET_GRACE_MS = 30_000;

/** 发一条「继续」。automatic = 到点自动发；否则是用户点的。 */
export function continueAfterLimit(chatId: string, automatic = false): void {
  const store = useChatLimitStore.getState();
  const limit = store.limits[chatId];
  if (!limit || limit.status === "sending" || !isIdle(useAgentChatStore.getState().chats[chatId])) return;
  // 目标被额度拦下时，普通消息只会多跑一轮；要恢复目标才会接着干。
  const { goal, goalActions } = useAgentChatStore.getState().chats[chatId]?.snapshot ?? {};
  const text = goal?.status === "usageLimited" && goalActions?.includes("resume")
    ? "/goal resume" : i18n.t("prompt", { ns: "chatLimit" });
  const promptBlocks = [{ type: "text", text }];
  // 先记成 sending，这样自己发的消息不会被当成用户的而取消。
  const sending: ChatLimit = { ...limit, status: "sending", automatic, attempts: automatic ? limit.attempts + 1 : 0 };
  store.put(chatId, sending);
  const token = useAgentChatStore.getState().beginPrompt(chatId, { text, promptBlocks });
  if (token === null) {
    store.put(chatId, limit);
    return;
  }
  // 这一轮正常结束后，被额度中断的队列接着走。
  if (limit.resumeQueue) useChatQueueStore.getState().resume(chatId);
  void submitReservedPrompt(chatId, token, promptBlocks).catch((error) => {
    handleErrorSilent(error, "continue after usage limit");
    if (!useAgentChatStore.getState().chats[chatId]) return;
    // 说不准送没送到：不自动重发，也不留在「重试」里。
    useAgentChatStore.setState((state) => {
      if (state.chats[chatId]) state.chats[chatId].rejectedPrompt = null;
    });
    if (useChatLimitStore.getState().limits[chatId] === sending) {
      useChatLimitStore.getState().put(chatId, { ...sending, status: "failed" });
    }
  });
}

function resumeDue(): void {
  for (const [chatId, limit] of Object.entries(useChatLimitStore.getState().limits)) {
    if (limit.status !== "armed" || limit.resetsAt === null) continue;
    if (Date.now() >= limit.resetsAt + RESET_GRACE_MS) continueAfterLimit(chatId, true);
  }
}

let timer: ReturnType<typeof setInterval> | null = null;
useChatLimitStore.subscribe((state) => {
  const armed = Object.values(state.limits).some((limit) => limit.status === "armed");
  if (armed && timer === null) timer = setInterval(resumeDue, CHECK_INTERVAL_MS);
  else if (!armed && timer !== null) {
    clearInterval(timer);
    timer = null;
  }
});
