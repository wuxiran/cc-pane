// 标签关闭 / 重开 → 后端停下 / 恢复它的定时（docs/127 §1）。
//
// 关闭后马上撤销会连发两条命令，而 Tauri 的 async 命令之间不保证先后：这里排成一条链，
// 否则「先恢复后关闭」会让刚恢复的定时永远停着。
import { isTauriRuntime } from "@/services/runtime";
import { tabScheduleService } from "@/services/tabScheduleService";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import type { TabContentType } from "@/lib/tabContentType";
import { handleErrorSilent } from "@/utils/errorHandler";

/** 本次运行里关掉的对话：ACP 会话号 → 当时的标签 id。从历史重开时标签 id 是新的，靠它找回旧定时。 */
const closedChats = new Map<string, string>();
let chain: Promise<void> = Promise.resolve();

function enqueue(context: string, action: () => Promise<void>): void {
  chain = chain.then(action).catch((error) => handleErrorSilent(error, context));
}

/** 能挂定时的标签类型。 */
export function canScheduleTab(contentType: TabContentType): boolean {
  return contentType === "terminal" || contentType === "agent-chat";
}

/** 标签真的没了（所有布局里都不在）之后调用；必须与关闭同步，对话的渲染态随后就会被回收。 */
export function noteTabsClosed(tabIds: Iterable<string>): void {
  const ids = [...new Set(tabIds)];
  if (ids.length === 0 || !isTauriRuntime()) return;
  const { chats } = useAgentChatStore.getState();
  for (const id of ids) {
    const acpSessionId = chats[id]?.snapshot?.acpSessionId;
    if (acpSessionId) closedChats.set(acpSessionId, id);
  }
  enqueue("stop schedules of closed tabs", () => tabScheduleService.tabsClosed(ids));
}

export function noteTabReopened(oldTabId: string, newTabId: string): void {
  if (!isTauriRuntime()) return;
  enqueue("resume tab schedules", () => tabScheduleService.tabReopened(oldTabId, newTabId));
}

/**
 * 对话在标签里启动了。标签自己停着的定时恢复（手机上结束过它，标签还开着）；
 * 从历史续上的，它以前所在标签的定时也跟过来。
 */
export function noteChatStarted(tabId: string, resumedAcpSessionId?: string | null): void {
  // 手机端的改动最多晚 10 秒才进列表，所以不看列表直接问后端；没有停着的定时就是空操作
  noteTabReopened(tabId, tabId);
  if (resumedAcpSessionId) noteChatResumed(resumedAcpSessionId, tabId);
}

function noteChatResumed(acpSessionId: string, tabId: string): void {
  const oldIds = new Set(
    useTabSchedulesStore.getState().schedules
      .filter((schedule) => schedule.closedAt && schedule.tabKind === "agentChat" && schedule.sessionId === acpSessionId)
      .map((schedule) => schedule.tabId),
  );
  const closedTabId = closedChats.get(acpSessionId);
  if (closedTabId) oldIds.add(closedTabId);
  closedChats.delete(acpSessionId);
  oldIds.delete(tabId);
  for (const oldId of oldIds) noteTabReopened(oldId, tabId);
}
