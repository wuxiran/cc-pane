// 侧边对话：带着当前对话的上下文另开一个会话，不往当前对话里写任何东西。
// 引擎支持原生分叉就分叉（同目录、不建工作树），否则开新会话并附上主对话摘录。
// 全部准备好才开标签；在那之前失败，主对话输入框里的文字原样留着。
import "@/i18n/sideChatResources";
import i18n from "@/i18n";
import { codexEngineLabel } from "@/lib/codexIntegration";
import { agentChatService } from "@/services/agentChatService";
import { supportsAcpFork } from "@/services/chatForkService";
import { usePanesStore } from "@/stores";
import { dropAgentChatState } from "@/stores/agentChatEvents";
import { acquireChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { useAgentChatRemoteStore, getAgentChatRemoteTarget } from "@/stores/useAgentChatRemoteStore";
import { useAgentChatStore, type AgentChatSessionState } from "@/stores/useAgentChatStore";
import { useBotAskStore } from "@/stores/useBotAskStore";
import { useSideChatStore } from "@/stores/useSideChatStore";
import type { AgentChatAttachment, AgentChatItem } from "@/types/agentChat";
import { handleErrorSilent } from "@/utils/errorHandler";
import { getErrorMessage } from "@/utils";
import { buildHandoffSummary } from "./chatHandoffSummary";
import { buildPromptBlocks } from "./chatPrompt";
import { lastAssistantReply } from "./codexHandoffPrompt";
import { remoteLaunchOf } from "./remoteTarget";
import { copySessionSettings } from "./sideChatSettings";
import { openSideChatBeside } from "./sideChatPane";
import { parseSideCommand } from "./sideCommand";
import { startConfiguredChat } from "./startConfiguredChat";
import { submitReservedPrompt } from "./submitReservedPrompt";

export { isSideCommand } from "./sideCommand";

const FORK_CONTEXT = "This is a side chat that starts from a copy of the conversation above. The main chat carries on separately, so do not continue its unfinished work here. Answer the user's message below.";
const EXCERPT_CONTEXT = "This is a side chat about another conversation, which carries on separately. Do not continue its unfinished work here.";
const REPLAY_TIMEOUT_MS = 5000;

const t = (key: "title" | "forkBusy" | "notReady" | "startNotice" | "startNoticeExcerpt" | "startNoticeEmpty" | "notSent") =>
  i18n.t(key, { ns: "sideChat" });
const chatOf = (chatId: string): AgentChatSessionState | undefined => useAgentChatStore.getState().chats[chatId];
const short = (text: string) => text.replace(/\s+/g, " ").trim().slice(0, 40);

function titleOf(chatId: string): string {
  const title = usePanesStore.getState().findTabAcrossLayouts(chatId)?.tab.title;
  if (title && title !== "Agent Chat") return title;
  const first = chatOf(chatId)?.items.find((item) => item.type === "user");
  return (first?.type === "user" && short(first.text)) || title || "Agent Chat";
}

/** 复制给侧边对话看的正文；主对话没跑完的工具卡不带，它们在这边永远不会结束。 */
function visibleCopy(source: AgentChatSessionState): AgentChatItem[] {
  const generating = source.snapshot?.phase === "generating";
  return structuredClone(source.items.filter((item, index) => !generating || index < source.transcriptStart
    || item.type !== "tool_call" || (item.call.status !== "pending" && item.call.status !== "in_progress")));
}

/** 原生 Codex 分叉时会回放历史；回放提交会整段替换正文，必须等它结束再往里写。 */
function replaySettled(chatId: string): Promise<void> {
  if (!chatOf(chatId)?.replay) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const finish = (done: () => void) => { window.clearTimeout(timer); unsubscribe(); done(); };
    const unsubscribe = useAgentChatStore.subscribe((state) => { if (!state.chats[chatId]?.replay) finish(resolve); });
    const timer = window.setTimeout(() => finish(() => reject(new Error("Chat history replay timed out"))), REPLAY_TIMEOUT_MS);
  });
}

type SourceChat = AgentChatSessionState & { snapshot: NonNullable<AgentChatSessionState["snapshot"]> };

/** 分叉或新开会话，返回要显示的说明和随第一条消息带给 agent 的上下文。 */
async function createSession(parentId: string, chatId: string, cwd: string, source: SourceChat): Promise<{ notice: string; context: string | null }> {
  const { snapshot } = source;
  const remote = getAgentChatRemoteTarget(parentId);
  // 刚换引擎、还没说过话的会话里没有内容可分叉，正文只在前缀里，走摘录。
  const hasTurns = source.items.slice(source.transcriptStart).some((item) => item.type === "user");
  if (!remote && hasTurns && snapshot.acpSessionId && supportsAcpFork(snapshot.agentCapabilities)) {
    const items = visibleCopy(source);
    const child = await agentChatService.fork(parentId, chatId, cwd, true);
    if (!child.acpSessionId) throw new Error("Fork returned no independent session ID");
    await replaySettled(chatId);
    useAgentChatStore.getState().seedFork(chatId, items, child.acpSessionId, source.transcriptStart);
    useAgentChatStore.getState().setSnapshot(chatId, child);
    return { notice: t("startNotice"), context: FORK_CONTEXT };
  }
  if (remote) useAgentChatRemoteStore.getState().setTarget(chatId, remote);
  const label = codexEngineLabel(snapshot.engineId);
  const context = buildHandoffSummary(source.items, { fromLabel: label, toLabel: label, intro: EXCERPT_CONTEXT });
  await startConfiguredChat({
    chatId, engineId: snapshot.engineId, cwd: remote?.cwd || cwd, remote: remoteLaunchOf(remote),
    autoApproveKinds: snapshot.autoApproveKinds ?? [], launchProfileId: remote ? undefined : snapshot.launchProfileId,
  });
  return { notice: t(context ? "startNoticeExcerpt" : "startNoticeEmpty"), context };
}

export interface SideChatRequest {
  parentId: string;
  cwd: string;
  /** 自动发送一次的问题。 */
  question?: string;
  attachments?: AgentChatAttachment[];
  excluded?: ReadonlySet<string>;
  /** 只放进侧边对话的输入框，等用户自己写问题。 */
  draft?: string;
}

function keepAsDraft(chatId: string, text: string, attachments: AgentChatAttachment[]): void {
  const token = acquireChatDraft(chatId);
  if (text) useAgentChatDraftStore.getState().setText(chatId, token, text);
  if (attachments.length > 0) useAgentChatDraftStore.getState().addAttachments(chatId, token, attachments);
}

/** 打开成功返回 true：问题已归侧边对话（已发出，或留在它的输入框里）。 */
export async function startSideChat({ parentId, cwd, question = "", attachments = [], excluded, draft = "" }: SideChatRequest): Promise<boolean> {
  const sideStore = useSideChatStore.getState();
  const opening = sideStore.openings[parentId];
  if (opening && opening.error === null) return false;
  const source = chatOf(parentId);
  const phase = source?.snapshot?.phase;
  if (!source?.snapshot || !cwd || source.setup || source.replay || (phase !== "ready" && phase !== "generating")) {
    sideStore.setOpening(parentId, { error: t("notReady") });
    return false;
  }
  sideStore.setOpening(parentId, { error: null });
  const chatId = `tab-${crypto.randomUUID()}`;
  const parentTitle = titleOf(parentId);
  const title = short(question) || t("title");
  const discard = async () => {
    await agentChatService.stop(chatId).catch((error) => handleErrorSilent(error, "stop failed side chat"));
    dropAgentChatState(chatId);
  };
  try {
    const { notice, context } = await createSession(parentId, chatId, cwd, source as SourceChat);
    let settingsError: string | null = null;
    try {
      await copySessionSettings(source.snapshot, chatId);
    } catch (error) {
      handleErrorSilent(error, "copy side chat settings");
      settingsError = getErrorMessage(error);
    }
    const sessionId = chatOf(chatId)?.snapshot?.acpSessionId;
    // 先定标题：否则历史标题会取第一条消息开头的那段说明。
    if (sessionId) {
      await agentChatService.renameHistory(sessionId, title)
        .catch((error) => handleErrorSilent(error, "name side chat"));
    }
    // 等待期间主对话被关掉：用户不要了，不发也不留进程。
    if (!chatOf(parentId)) {
      await discard();
      return false;
    }
    useAgentChatStore.getState().pushNotice(chatId, notice);
    useAgentChatStore.setState((state) => {
      if (context) state.chats[chatId].pendingHandoff = { id: `side-${chatId}`, text: context };
    });
    const inheritedReply = lastAssistantReply(chatOf(chatId)?.items ?? []);
    if (!openSideChatBeside({ chatId, parentId, cwd, title, engineId: source.snapshot.engineId })) {
      throw new Error("Unable to open the side chat tab");
    }
    useSideChatStore.getState().link(chatId, { parentId, parentTitle, inheritedReply });
    useSideChatStore.getState().setOpening(parentId, null);
    if (!question) {
      keepAsDraft(chatId, draft, attachments);
      return true;
    }
    const blocks = buildPromptBlocks(question, attachments, cwd, excluded);
    const token = settingsError === null
      ? useAgentChatStore.getState().beginPrompt(chatId, { text: question, attachments, promptBlocks: blocks }) : null;
    if (token === null) {
      keepAsDraft(chatId, question, attachments);
      useAgentChatStore.getState().pushNotice(chatId, settingsError === null
        ? t("notSent") : i18n.t("settingsNotCopied", { ns: "sideChat", error: settingsError }));
      return true;
    }
    // 发送失败时问题留在侧边对话的「重试上一轮」里，不自动重发。
    void submitReservedPrompt(chatId, token, blocks).catch((error) => handleErrorSilent(error, "submit side chat question"));
    return true;
  } catch (error) {
    handleErrorSilent(error, "open side chat");
    await discard();
    if (chatOf(parentId)) {
      const busy = (error as { code?: unknown } | null)?.code === "ACP_FORK_BUSY";
      useSideChatStore.getState().setOpening(parentId, {
        error: busy ? t("forkBusy") : i18n.t("openFailed", { ns: "sideChat", error: getErrorMessage(error) }),
      });
    }
    return false;
  }
}

/** 草稿是 `/side` 命令就接管并返回 true；输入框里的文字等侧边对话打开后才清。 */
export function submitSideCommand({ chatId, cwd, draftToken, draft, attachments, excluded }: {
  chatId: string; cwd: string; draftToken: number; draft: string; attachments: AgentChatAttachment[]; excluded: ReadonlySet<string>;
}): boolean {
  const question = parseSideCommand(draft);
  if (question === null) return false;
  void startSideChat({ parentId: chatId, cwd, question, attachments, excluded }).then((opened) => {
    if (!opened) return;
    const store = useAgentChatDraftStore.getState();
    const current = store.drafts[chatId];
    store.rememberSent(chatId, draftToken, draft.trim());
    if (current?.attachments.length && current.attachments === attachments) store.clearAttachments(chatId, draftToken);
    if (!current?.text.startsWith(draft)) return;
    // 等待时接着打的字留下。
    store.setText(chatId, draftToken, current.text.slice(draft.length).trimStart());
    useBotAskStore.getState().clearMentions(chatId);
  });
  return true;
}
