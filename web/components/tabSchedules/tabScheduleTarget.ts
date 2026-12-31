// 定时的目标：某个标签的哪一格、是 agent 还是普通 shell。弹窗与投递共用同一套判断。
import { activeTerminalLeaf, collectTerminalLeaves } from "@/lib/paneSessions";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import type { Tab, TerminalPaneLeaf } from "@/types";
import type { SetTabScheduleRequest } from "@/types/tabSchedule";

/** 这一格跑的 agent CLI；普通 shell 返回 null。`launchClaude` 是老快照的遗留字段。 */
export function agentCliOf(tab: Tab, leaf?: TerminalPaneLeaf | null): string | null {
  const cli = leaf?.cliTool ?? tab.cliTool;
  if (cli) return cli === "none" ? null : cli;
  return (leaf?.launchClaude ?? tab.launchClaude) ? "claude" : null;
}

/**
 * 投递到哪一格。指定了格就只认那一格，它已经关掉则返回 null，绝不改投别的格；
 * 没指定 → 活动格，但给 agent 的定时遇到活动格是 shell 时改投 agent 那格，免得把一句话当命令敲进去。
 */
export function targetLeaf(tab: Tab, paneId: string | null, cliTool?: string | null): TerminalPaneLeaf | null {
  const leaves = collectTerminalLeaves(tab.terminalRootPane);
  if (paneId) return leaves.find((leaf) => leaf.id === paneId) ?? null;
  const active = activeTerminalLeaf(tab);
  if (!cliTool || cliTool === "none" || (active && agentCliOf(tab, active))) return active;
  return leaves.find((leaf) => agentCliOf(tab, leaf) === cliTool)
    ?? leaves.find((leaf) => agentCliOf(tab, leaf))
    ?? active;
}

/** 新建请求里描述目标标签的那部分。 */
export function targetRequest(tab: Tab, paneId: string | null): Omit<SetTabScheduleRequest, "prompt" | "rule"> {
  const base = { tabId: tab.id, tabTitle: tab.title, projectPath: tab.projectPath || null };
  if (tab.contentType === "agent-chat") {
    const snapshot = useAgentChatStore.getState().chats[tab.id]?.snapshot;
    // 记下 ACP 会话号：以后从历史重开这个对话（标签 id 是新的）时靠它找回定时
    return { ...base, tabKind: "agentChat", paneId: null, sessionId: snapshot?.acpSessionId ?? null, cliTool: snapshot?.engineId ?? tab.agentEngineId ?? null };
  }
  const leaf = targetLeaf(tab, paneId);
  return {
    ...base,
    tabKind: "terminal",
    paneId,
    sessionId: leaf?.sessionId ?? leaf?.savedSessionId ?? tab.sessionId ?? null,
    cliTool: agentCliOf(tab, leaf),
  };
}
