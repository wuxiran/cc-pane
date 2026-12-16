// 挂载期去重守卫：恢复路径要 reattach 的会话若已绑定在**另一个**格子上，
// 本格不再挂第二份视图，改为阻断面板（attach-rejected：「该终端已挂在别处」）。
//
// 为什么阻断而不是新建：savedSessionId 仍活着，这时新建等于同一个对话起第二个
// CLI 进程（各自往下聊、分叉）；而同挂两格正是 770cae85 冻死的起因（隐藏的那格
// 把会话报成 hidden，可见那格零输出；关掉任一格又按 user-close 杀掉共享 PTY）。
// 用户关掉这块阻断面板是安全的：关闭路径会保护仍被别处引用的会话。
import { usePanesStore } from "@/stores";
import { findOtherLeafBoundToSession, type TerminalLeafRef } from "@/stores/panes/sessionReferences";

export function blockIfSessionMountedElsewhere(
  sessionId: string,
  tabId: string | undefined,
  paneId: string | undefined,
  log: (event: string, extra?: Record<string, unknown>) => void,
): TerminalLeafRef | null {
  if (!tabId || !paneId) return null;
  const panes = usePanesStore.getState();
  const owner = findOtherLeafBoundToSession(panes, sessionId, { tabId, leafId: paneId });
  if (!owner) return null;
  log("init.attach.duplicate-blocked", {
    sessionId,
    ownerTabId: owner.tabId,
    ownerPaneId: owner.leafId,
  });
  panes.setTerminalRestoreBlocked(tabId, paneId, "attach-rejected");
  return owner;
}
