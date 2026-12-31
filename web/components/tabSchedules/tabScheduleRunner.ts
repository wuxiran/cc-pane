/**
 * 执行后端发来的标签定时触发（`tab-schedule-fire`，docs/127 §4）：找到标签、投递、回报一次。
 * 标签在忙只回报 `busy`，跳过还是排队由后端按规则决定；绝不拿这句话去回答审批或提问。
 */
import i18n from "@/i18n";
import { buildPromptBlocks } from "@/components/agentchat/chatPrompt";
import { residentAgentChatCwd } from "@/components/agentchat/chatPaths";
import { shouldQueue } from "@/components/agentchat/chatQueue";
import { mentionTokens } from "@/components/agentchat/botMentions";
import { submitReservedPrompt } from "@/components/agentchat/submitReservedPrompt";
import { phaseOf } from "@/lib/terminalRuntimePhase";
import { agentChatService } from "@/services/agentChatService";
import { tabScheduleService } from "@/services/tabScheduleService";
import { terminalService } from "@/services/terminalService";
import { ensureAgentChatListener } from "@/stores/agentChatEvents";
import { getAgentChatRemoteTarget } from "@/stores/useAgentChatRemoteStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useBotAskStore } from "@/stores/useBotAskStore";
import { useDockChatStore } from "@/stores/useDockChatStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import type { Tab, TerminalPaneLeaf, TerminalStatusInfo } from "@/types";
import { isBusyStatus } from "@/types/settings";
import type { TabScheduleFire, TabScheduleReportStatus } from "@/types/tabSchedule";
import { handleErrorSilent } from "@/utils/errorHandler";
import { translateError } from "@/utils/errorTranslation";
import { agentCliOf, targetLeaf } from "./tabScheduleTarget";

/** 刚启动 / 正在恢复的终端最多等这么久；后端 60 秒没回报记错过，必须留余量。 */
const SESSION_WAIT_MS = 45_000;
const SESSION_POLL_MS = 1_000;
/** 刚往 agent 里发过一条：状态还没来得及变忙，这段时间内的下一条按在忙处理。 */
const JUST_SENT_MS = 5_000;

interface Outcome {
  status: TabScheduleReportStatus;
  sessionId?: string | null;
  detail?: string;
}

const lastSentAt = new Map<string, number>();

function failed(key: "tabNotOpen" | "paneClosed" | "terminalNotRunning" | "chatNotRunning" | "chatSetupFailed"): Outcome {
  return { status: "failed", detail: i18n.t(`tabSchedules:errors.${key}`) };
}

function findTab(tabId: string): Tab | null {
  return usePanesStore.getState().findTabAcrossLayouts(tabId)?.tab ?? null;
}

/** 以后端为准问一次；问不到就用界面上已有的状态。 */
async function liveStatuses(): Promise<TerminalStatusInfo[]> {
  try {
    const statuses = await terminalService.getAllStatus();
    if (Array.isArray(statuses)) return statuses;
  } catch (error) {
    handleErrorSilent(error, "read terminal status for tab schedule");
  }
  return [...useTerminalStatusStore.getState().statusMap.values()];
}

/** 会话正在起来（启动 / 恢复中），值得等一会儿。 */
function isStarting(tab: Tab, leaf: TerminalPaneLeaf | null): boolean {
  const phase = phaseOf(leaf ?? tab);
  return phase === "launching" || phase === "restoring";
}

async function deliverToTerminal(fire: TabScheduleFire): Promise<Outcome> {
  const cliTool = useTabSchedulesStore.getState().schedules.find((item) => item.id === fire.scheduleId)?.cliTool;
  const deadline = Date.now() + SESSION_WAIT_MS;
  for (;;) {
    const tab = findTab(fire.tabId);
    if (!tab || tab.contentType !== "terminal") return failed("tabNotOpen");
    const leaf = targetLeaf(tab, fire.paneId, cliTool);
    if (fire.paneId && !leaf) return failed("paneClosed");
    const { sessionId: current, savedSessionId } = leaf ?? tab;
    const sessionId = current ?? savedSessionId;
    const info = sessionId ? (await liveStatuses()).find((item) => item.sessionId === sessionId) : undefined;
    if (sessionId && info && info.status !== "exited") {
      const agent = agentCliOf(tab, leaf) !== null;
      const justSent = Date.now() - (lastSentAt.get(sessionId) ?? 0) < JUST_SENT_MS;
      if (isBusyStatus(info.status) || info.status === "waitingInput" || (agent && (info.status === "initializing" || justSent))) {
        return { status: "busy", sessionId };
      }
      lastSentAt.set(sessionId, Date.now());
      try {
        await terminalService.submitToSession(sessionId, fire.prompt);
      } catch (error) {
        lastSentAt.delete(sessionId);
        throw error;
      }
      return { status: "sent", sessionId };
    }
    if (!isStarting(tab, leaf) || Date.now() >= deadline) return failed("terminalNotRunning");
    await new Promise((resolve) => setTimeout(resolve, SESSION_POLL_MS));
  }
}

/** 界面知道这个对话正忙：回合在跑、正在启动，或在等审批 / 回答。 */
function isChatBusy(chatId: string): boolean {
  const chat = useAgentChatStore.getState().chats[chatId];
  return Boolean(chat && (chat.setup?.pending || chat.pendingPrompt || chat.replay || chat.pendingPermissions.length > 0
    || chat.pendingElicitations.length > 0 || chat.snapshot?.phase === "starting" || shouldQueue(chatId)));
}

/** 桌面上没有标签的对话（手机上开的）：以后端为准，活着就直接发。 */
async function deliverToDetachedChat(chatId: string, text: string): Promise<Outcome> {
  const snapshot = await agentChatService.get(chatId);
  const sessionId = snapshot?.acpSessionId ?? null;
  if (!snapshot || snapshot.phase === "exited" || snapshot.phase === "failed") return failed("chatNotRunning");
  const justSent = Date.now() - (lastSentAt.get(chatId) ?? 0) < JUST_SENT_MS;
  if (snapshot.phase !== "ready" || justSent || isChatBusy(chatId)) return { status: "busy", sessionId };
  lastSentAt.set(chatId, Date.now());
  // 不知道它的工作目录，`@文件` 原样留在正文里由 agent 自己解析
  const blocks = [{ type: "text", text }];
  try {
    // 界面一直在跟这个对话：照常进画面。没跟过的不建半截状态，否则回合结束会拿它覆盖已保存的完整记录
    if (useAgentChatStore.getState().chats[chatId]?.snapshot?.phase === "ready") {
      const token = useAgentChatStore.getState().beginPrompt(chatId, { text, attachments: [], promptBlocks: blocks });
      if (token === null) return { status: "busy", sessionId };
      await submitReservedPrompt(chatId, token, blocks);
    } else {
      await agentChatService.prompt(chatId, blocks);
    }
  } catch (error) {
    lastSentAt.delete(chatId);
    throw error;
  }
  return { status: "sent", sessionId };
}

async function deliverToChat({ tabId: chatId, prompt }: TabScheduleFire): Promise<Outcome> {
  const tab = findTab(chatId);
  const dock = useDockChatStore.getState().chats.find((chat) => chat.id === chatId);
  if (!dock && tab?.contentType !== "agent-chat") return deliverToDetachedChat(chatId, prompt.trim());
  ensureAgentChatListener();
  if (!useAgentChatStore.getState().chats[chatId]?.snapshot) {
    // 标签还没显示过，画面状态是空的，但进程可能活着：与标签挂载时同样对一次账
    const snapshot = await agentChatService.get(chatId);
    if (snapshot && !useAgentChatStore.getState().chats[chatId]?.snapshot) useAgentChatStore.getState().setSnapshot(chatId, snapshot);
  }
  const chat = useAgentChatStore.getState().chats[chatId];
  const sessionId = chat?.snapshot?.acpSessionId ?? null;
  const phase = chat?.snapshot?.phase;
  if (chat?.setup?.error) return failed("chatSetupFailed");
  if (isChatBusy(chatId)) return { status: "busy", sessionId };
  if (!chat || phase !== "ready") return failed("chatNotRunning");
  const text = prompt.trim();
  const cwd = getAgentChatRemoteTarget(chatId)?.cwd || chat.cwdOverride || tab?.projectPath || dock?.cwd
    || residentAgentChatCwd(useWorkspacesStore.getState().workspaces);
  const blocks = buildPromptBlocks(text, [], cwd, mentionTokens([], useBotAskStore.getState().bots));
  const token = useAgentChatStore.getState().beginPrompt(chatId, { text, attachments: [], promptBlocks: blocks });
  if (token === null) return { status: "busy", sessionId };
  await submitReservedPrompt(chatId, token, blocks);
  return { status: "sent", sessionId };
}

/** 每次触发恰好回报一次；投递抛错也算 failed，不让后端等到超时。 */
export async function runTabScheduleFire(fire: TabScheduleFire): Promise<Outcome> {
  let outcome: Outcome;
  try {
    outcome = await (fire.tabKind === "agentChat" ? deliverToChat(fire) : deliverToTerminal(fire));
  } catch (error) {
    outcome = { status: "failed", detail: translateError(error) };
  }
  try {
    await tabScheduleService.report(fire.runId, outcome.status, outcome.sessionId, outcome.detail);
  } catch (error) {
    handleErrorSilent(error, "report tab schedule run");
  }
  return outcome;
}
