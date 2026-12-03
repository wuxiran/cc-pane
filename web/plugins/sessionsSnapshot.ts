// 插件看到的会话状态：终端状态 + 后台注意标记（跑完未看 = ready），纯函数便于测试。
import { terminalPetStatus } from "@/ccchan/petStatus";
import type { AttentionEntry } from "@/stores/useTabAttentionStore";
import type { TerminalStatusInfo } from "@/types";
import type { PluginSessionState, PluginSessionView, PluginSessionsSnapshot } from "@/types/plugin";

const PRIORITY: Record<PluginSessionState, number> = { idle: 0, running: 1, ready: 2, blocked: 3, needsInput: 4 };

export interface SessionTabRef {
  tabId: string;
  title: string;
  projectPath: string;
}

export function emptyCounts(): Record<PluginSessionState, number> {
  return { idle: 0, running: 0, needsInput: 0, ready: 0, blocked: 0 };
}

/**
 * @param statuses 终端状态表
 * @param attention 标签 → 注意标记（只认 completed，用来区分 ready 与 idle）
 * @param tabOf 会话 → 所在标签；找不到时为 null
 */
export function buildSessionsSnapshot(
  statuses: ReadonlyMap<string, TerminalStatusInfo>,
  attention: Readonly<Record<string, AttentionEntry>>,
  tabOf: (sessionId: string) => SessionTabRef | null,
): PluginSessionsSnapshot {
  const counts = emptyCounts();
  const sessions: PluginSessionView[] = [];
  let state: PluginSessionState = "idle";
  for (const [sessionId, info] of statuses) {
    const tab = tabOf(sessionId);
    const ready = tab ? attention[tab.tabId]?.reason === "completed" : false;
    const sessionState = terminalPetStatus(info.status, ready);
    if (!sessionState) continue;
    counts[sessionState] += 1;
    if (PRIORITY[sessionState] > PRIORITY[state]) state = sessionState;
    sessions.push({
      sessionId,
      status: info.status,
      state: sessionState,
      tabId: tab?.tabId ?? null,
      title: tab?.title ?? null,
      projectPath: tab?.projectPath ?? null,
    });
  }
  return { state, counts, sessions };
}

/** 两份快照对插件来说是否一样（避免状态表无关字段变化时重绘插件）。 */
export function sameSnapshot(a: PluginSessionsSnapshot, b: PluginSessionsSnapshot): boolean {
  if (a.state !== b.state || a.sessions.length !== b.sessions.length) return false;
  return a.sessions.every((s, i) => {
    const o = b.sessions[i];
    return s.sessionId === o.sessionId && s.status === o.status && s.state === o.state && s.tabId === o.tabId && s.title === o.title;
  });
}
