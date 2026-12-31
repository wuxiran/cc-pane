// 「从这里编辑」的流程：检查 →（可选）恢复文件 → 退回或重开会话 → 发送改过的消息。
// 不依赖组件：标签切走后照常走完，任何一步失败都留住改过的文字。
import i18n from "@/i18n";
import "@/i18n/chatRewindResources";
import { agentChatService } from "@/services/agentChatService";
import { isTauriRuntime } from "@/services/runtime";
import { turnCheckpointService } from "@/services/turnCheckpointService";
import { persistAgentChatTranscript } from "@/stores/agentChatTranscript";
import type { SubmittedChatPrompt } from "@/stores/agentChatPromptSubmission";
import { getAgentChatRemoteTarget } from "@/stores/useAgentChatRemoteStore";
import { useAgentChatStore, type AgentChatSessionState } from "@/stores/useAgentChatStore";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import { useChatRewindStore, type ChatRewindEdit } from "@/stores/useChatRewindStore";
import type { AcpRewindOutcome } from "@/services/agentChatService";
import { botIdOfChat } from "@/types/bot";
import { getErrorCode, getErrorMessage } from "@/utils";
import { handleErrorSilent } from "@/utils/errorHandler";
import { canSwitchEngine } from "./chatEngineHandoff";
import { findRewindFiles } from "./chatRewindFiles";
import { buildRewindRequest, composeEditedPrompt, readEditableMessage, type UserItem } from "./chatRewindMessage";
import { restartFrom, RewindNotice } from "./chatRewindRestart";
import { submitReservedPrompt } from "./submitReservedPrompt";

const chatOf = (chatId: string) => useAgentChatStore.getState().chats[chatId];
const editOf = (chatId: string) => useChatRewindStore.getState().edits[chatId];
const usersOf = (chat: AgentChatSessionState) => chat.items.filter((item): item is UserItem => item.type === "user");
const message = (key: "busy" | "needsRestart") => i18n.t(key, { ns: "chatRewind" });

/** 会话在忙（例如 Codex 目标的两轮之间）是暂时的，不说成失败。 */
const failureText = (error: unknown): string => {
  if (error instanceof RewindNotice) return error.message;
  if (getErrorCode(error) === "ACP_TURN_IN_PROGRESS") return message("busy");
  return i18n.t("failed", { ns: "chatRewind", error: getErrorMessage(error) });
};

/** 本机、空闲的会话才能编辑。Bot 的人设和线程由 Bot 自己管，不在这里重开。 */
export function canEditFromHere(chatId: string, chat: AgentChatSessionState | undefined): boolean {
  return isTauriRuntime() && !botIdOfChat(chatId) && !getAgentChatRemoteTarget(chatId)
    && canSwitchEngine(chat) && !chat?.replay;
}

export function openRewindEdit(chatId: string, item: UserItem, cwd: string): void {
  const chat = chatOf(chatId);
  if (!chat || !canEditFromHere(chatId, chat)) return;
  const ordinal = usersOf(chat).findIndex((entry) => entry.id === item.id);
  if (ordinal < 0) return;
  useChatRewindStore.getState().open(chatId, { itemId: item.id, ordinal, original: readEditableMessage(item, cwd) });
}

const planChecks = new Map<string, number>();

/** 编辑框打开、会话重新空闲时各跑一次；只读，不改会话。 */
export async function refreshRewindPlan(chatId: string): Promise<void> {
  const edit = editOf(chatId);
  const chat = chatOf(chatId);
  const item = chat?.items.find((entry): entry is UserItem => entry.type === "user" && entry.id === edit?.itemId);
  if (!edit || edit.running || !chat || !item) return;
  const { patch } = useChatRewindStore.getState();
  const check = (planChecks.get(chatId) ?? 0) + 1;
  planChecks.set(chatId, check);
  const fresh = () => planChecks.get(chatId) === check && editOf(chatId)?.running === false;
  patch(chatId, edit.token, {
    plan: "checking", files: null, restoreFiles: false, ...(edit.plan === "failed" ? { error: null } : {}),
  });
  const request = edit.nativeRefused ? null : buildRewindRequest(chat, item.id, false);
  const files = edit.filesRestored ? Promise.resolve(null) : findRewindFiles(chatId, chat.items, item).catch((error) => {
    handleErrorSilent(error, "find rewind checkpoint");
    return null;
  });
  let outcome: AcpRewindOutcome = "unsupported";
  try {
    if (request) outcome = await agentChatService.rewind(chatId, request);
  } catch (error) {
    // 没检查成不等于不支持：重开会话代价大，只在引擎明确说不支持时才走。
    handleErrorSilent(error, "check chat rewind");
    if (fresh()) patch(chatId, edit.token, { plan: "failed", error: failureText(error) });
    return;
  }
  if (!fresh()) return;
  patch(chatId, edit.token, { plan: outcome === "ready" ? "native" : "restart" });
  const review = await files;
  if (fresh()) patch(chatId, edit.token, { files: review });
}

/** 发不出去就放进排队列表并暂停，等用户处理。 */
function park(chatId: string, prompt: SubmittedChatPrompt): void {
  useChatQueueStore.getState().putBack(chatId, {
    id: `rewind-${Date.now().toString(36)}`, prompt, excludedMentions: [], status: "queued",
  });
}

async function sendEdited(chatId: string, prompt: SubmittedChatPrompt, setupToken?: number): Promise<void> {
  if (!chatOf(chatId)) return;
  const store = useAgentChatStore.getState();
  const submission = store.beginPrompt(chatId, prompt, setupToken);
  if (setupToken !== undefined) store.finishSetup(chatId, setupToken);
  if (submission === null) {
    if (chatOf(chatId)) park(chatId, prompt);
    return;
  }
  // 失败时 finishPrompt 已把原文放进「重试」。
  await submitReservedPrompt(chatId, submission, prompt.promptBlocks)
    .catch((error) => handleErrorSilent(error, "send edited chat message"));
}

function dropFrom(chatId: string, itemId: string): void {
  useAgentChatStore.setState((state) => {
    const chat = state.chats[chatId];
    const index = chat?.items.findIndex((item) => item.id === itemId) ?? -1;
    if (!chat || index < 0) return;
    chat.items = chat.items.slice(0, index);
    chat.usage = null;
  });
  persistAgentChatTranscript(chatId);
}

class NeedsRestart extends RewindNotice {}

async function rewindNative(chatId: string, itemId: string, apply: boolean): Promise<void> {
  const chat = chatOf(chatId);
  const request = chat ? buildRewindRequest(chat, itemId, apply) : null;
  const outcome = request ? await agentChatService.rewind(chatId, request) : "unsupported";
  if (outcome === "unsupported") throw new NeedsRestart(message("needsRestart"));
}

async function restoreFiles(chatId: string, edit: ChatRewindEdit): Promise<void> {
  if (!edit.restoreFiles || edit.filesRestored || !edit.files) return;
  await turnCheckpointService.restoreSince(chatId, edit.files.record.id, edit.files.revision);
  useChatRewindStore.getState().patch(chatId, edit.token, { filesRestored: true, restoreFiles: false, files: null });
}

export async function submitRewindEdit(chatId: string, cwd: string): Promise<void> {
  const edit = editOf(chatId);
  if (!edit || edit.running || edit.plan === "checking" || edit.plan === "failed") return;
  const prompt = composeEditedPrompt(edit.original, edit.text, cwd);
  if (!prompt) return;
  const { patch, close } = useChatRewindStore.getState();
  const store = useAgentChatStore.getState();
  // 占住会话：处理期间不能发消息、不能重复提交。
  const setup = canEditFromHere(chatId, chatOf(chatId)) ? store.beginSetup(chatId) : null;
  if (setup === null) {
    patch(chatId, edit.token, { error: message("busy") });
    return;
  }
  useChatQueueStore.getState().pause(chatId);
  patch(chatId, edit.token, { running: true, error: null });
  try {
    if (edit.plan === "native") {
      // 要动文件就先确认对话退得回去，免得只恢复了一半。
      if (edit.restoreFiles) await rewindNative(chatId, edit.itemId, false);
      await restoreFiles(chatId, edit);
      await rewindNative(chatId, edit.itemId, true);
      if (!chatOf(chatId)) return;
      dropFrom(chatId, edit.itemId);
      close(chatId, edit.token);
      await sendEdited(chatId, prompt, setup);
      return;
    }
    await restoreFiles(chatId, edit);
    if (!chatOf(chatId)) return;
    store.finishSetup(chatId, setup);
    await restartFrom(chatId, edit.itemId, cwd);
    close(chatId, edit.token);
    await sendEdited(chatId, prompt);
  } catch (error) {
    store.finishSetup(chatId, setup);
    const needsRestart = error instanceof NeedsRestart;
    patch(chatId, edit.token, {
      running: false,
      ...(needsRestart ? { nativeRefused: true, plan: "restart" as const } : {}),
      error: failureText(error),
    });
    relocate(chatId);
  }
}

/** 续接回放会换掉所有条目 id：按次序找回正在改的那条；找不到就把改过的文字放进排队列表。 */
function relocate(chatId: string): void {
  const edit = editOf(chatId);
  if (!edit) return;
  const chat = chatOf(chatId);
  if (!chat) {
    useChatRewindStore.getState().close(chatId);
    return;
  }
  if (edit.running || chat.replay || chat.items.some((item) => item.id === edit.itemId)) return;
  const candidate = usersOf(chat)[edit.ordinal];
  if (candidate && candidate.text.trim().endsWith(edit.original.text.trim())) {
    useChatRewindStore.getState().patch(chatId, edit.token, { itemId: candidate.id });
    return;
  }
  useChatRewindStore.getState().close(chatId, edit.token);
  const prompt = edit.text.trim() === edit.original.text.trim() ? null : composeEditedPrompt(edit.original, edit.text, chat.cwdOverride ?? "");
  if (prompt) park(chatId, prompt);
}

useAgentChatStore.subscribe((state, previous) => {
  for (const chatId of Object.keys(useChatRewindStore.getState().edits)) {
    if (state.chats[chatId] !== previous.chats[chatId]) relocate(chatId);
  }
});
