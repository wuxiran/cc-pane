// 「从这里编辑」的兜底：同引擎、同设置重开会话，把目标消息之前的对话交接过去。
// 新会话完全就绪之前不动画面；失败时续接原会话。
import i18n from "@/i18n";
import "@/i18n/chatRewindResources";
import { codexEngineLabel } from "@/lib/codexIntegration";
import { agentChatService } from "@/services/agentChatService";
import { sanitizeTranscriptItems } from "@/stores/agentChatTranscript";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { chatEngineTrail } from "@/stores/useAgentChatStoreHandoff";
import type { AcpChatSnapshot, AgentChatItem } from "@/types/agentChat";
import { getErrorMessage } from "@/utils";
import { handleErrorSilent } from "@/utils/errorHandler";
import { buildHandoffSummary } from "./chatHandoffSummary";
import { startConfiguredChat } from "./startConfiguredChat";

/** message 已是可直接展示的完整说明。 */
export class RewindNotice extends Error {}

const chatOf = (chatId: string) => useAgentChatStore.getState().chats[chatId];

function transcriptContext(items: readonly AgentChatItem[], engineId: string): string | null {
  const engine = codexEngineLabel(engineId);
  return buildHandoffSummary(items, { fromLabel: `an earlier ${engine} session`, toLabel: `a new ${engine} session` });
}

/** 把原会话当前的模式、模型和其他选项搬到新会话；搬不过去就算失败，不悄悄换设置。 */
async function carrySettings(chatId: string, from: AcpChatSnapshot): Promise<void> {
  const current = async () => (await agentChatService.get(chatId)) ?? chatOf(chatId)?.snapshot ?? null;
  const rank = (category?: string) => category === "model" ? 0 : category === "mode" ? 1 : 2;
  const wanted = [...(from.configOptions ?? [])].sort((left, right) => rank(left.category) - rank(right.category));
  for (const option of wanted) {
    // 换模型会改变后面选项的可选值，每次都看最新快照。
    const live = (await current())?.configOptions?.find((entry) => (entry.configId || entry.id) === option.configId);
    if (option.currentValue === undefined || option.currentValue === null || !live || live.currentValue === option.currentValue) continue;
    await agentChatService.setConfigOption(chatId, option.configId, option.currentValue);
  }
  const has = (category: string) => wanted.some((option) => option.category === category);
  const latest = await current();
  const model = from.models?.currentModelId;
  if (!has("model") && model && latest?.models?.currentModelId !== model) await agentChatService.setModel(chatId, model);
  const mode = from.modes?.currentModeId;
  if (!has("mode") && mode && latest?.modes?.currentModeId !== mode) await agentChatService.setMode(chatId, mode);
}

/** 新会话就绪：目标消息及其后的条目让位给分隔线，之前的条目成为只读前缀。 */
function adoptRestart(chatId: string, itemId: string, from: AcpChatSnapshot, sessionId: string | undefined): void {
  const before = chatOf(chatId);
  if (!before) return;
  const engines = chatEngineTrail(before);
  useAgentChatStore.setState((state) => {
    const chat = state.chats[chatId];
    const index = chat?.items.findIndex((item) => item.id === itemId) ?? -1;
    if (!chat || index < 0) throw new Error("The edited message is no longer in this conversation");
    const earlier = chat.items.slice(0, index);
    const context = transcriptContext(earlier, from.engineId);
    const id = `rewind-${sessionId ?? Date.now().toString(36)}`;
    const text = i18n.t(context ? "divider" : "dividerFirst", { ns: "chatRewind" });
    chat.items = [
      ...earlier,
      { type: "notice", id, at: Date.now(), divider: true, text },
      ...chat.items.slice(Math.max(chat.transcriptStart, index)),
    ];
    chat.transcriptStart = earlier.length + 1;
    chat.pendingHandoff = context ? { id, text: context } : null;
  });
  const after = chatOf(chatId);
  if (!sessionId || !after) return;
  void agentChatService.saveTranscript(sessionId, sanitizeTranscriptItems(after.items.slice(after.transcriptStart)), {
    inherited: sanitizeTranscriptItems(after.items.slice(0, after.transcriptStart)), engines,
  }).catch((error) => handleErrorSilent(error, "save rewound chat transcript"));
}

/** 回到原会话。返回给用户看的说明键。 */
async function recover(chatId: string, from: AcpChatSnapshot, cwd: string, source: AgentChatItem[]) {
  const live = await agentChatService.get(chatId).catch(() => null);
  if (live?.phase === "ready" && live.acpSessionId === from.acpSessionId) {
    // 还没走到替换进程那一步，原会话一直在。
    useAgentChatStore.setState((state) => { if (state.chats[chatId]) state.chats[chatId].setup = null; });
    useAgentChatStore.getState().setSnapshot(chatId, live);
    return "restartFailed" as const;
  }
  try {
    const resumed = await startConfiguredChat({
      chatId, engineId: from.engineId, cwd, resumeAcpSessionId: from.acpSessionId,
      autoApproveKinds: from.autoApproveKinds, launchProfileId: from.launchProfileId,
      onStarted: () => carrySettings(chatId, from),
    });
    if (resumed && resumed.acpSessionId === from.acpSessionId) return "restartFailed" as const;
    // 引擎不能续接：上下文没了，下一条消息带上整段对话。
    const context = transcriptContext(source, from.engineId);
    useAgentChatStore.setState((state) => {
      const chat = state.chats[chatId];
      if (chat && context) chat.pendingHandoff = { id: `rewind-recover-${Date.now().toString(36)}`, text: context };
    });
    return "restartFailedContext" as const;
  } catch (error) {
    handleErrorSilent(error, "resume chat after failed rewind");
    // 留住原会话 id，「重新启动」才能续接到它。
    useAgentChatStore.setState((state) => {
      const chat = state.chats[chatId];
      if (!chat) return;
      chat.setup = null;
      chat.snapshot = { ...from, phase: "failed", error: getErrorMessage(error) };
    });
    return "restartFailedStopped" as const;
  }
}

/** 成功后画面已截断、交接上下文已挂好，等调用方发出改过的消息。失败抛出可直接展示的错误。 */
export async function restartFrom(chatId: string, itemId: string, cwd: string): Promise<void> {
  const chat = chatOf(chatId);
  const from = chat?.snapshot;
  if (!chat || !from) throw new RewindNotice(i18n.t("busy", { ns: "chatRewind" }));
  const source = chat.items;
  let started: AcpChatSnapshot | null;
  try {
    started = await startConfiguredChat({
      chatId, engineId: from.engineId, cwd,
      autoApproveKinds: from.autoApproveKinds, launchProfileId: from.launchProfileId,
      onStarted: async (snapshot) => {
        await carrySettings(chatId, from);
        adoptRestart(chatId, itemId, from, snapshot.acpSessionId);
      },
    });
  } catch (error) {
    if (!chatOf(chatId)) throw error;
    const outcome = await recover(chatId, from, cwd, source);
    throw new RewindNotice(i18n.t(outcome, { ns: "chatRewind", error: getErrorMessage(error) }));
  }
  if (!started) throw new RewindNotice(i18n.t("busy", { ns: "chatRewind" }));
}
