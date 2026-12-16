// TerminalView 挂接路径与归属规则（stores/panes/sessionReferences.ts）的接口。
//
// 每条挂接路径（init 的 attach / 冷恢复创建、激活时的 deferred 恢复）在把 PTY 绑到
// 本格之前都必须先 claimViewSession：会话已归别的格子所有时不挂接，本格成为指针视图
// （TerminalTabContent 渲染「此会话正在 X 中打开 · 前往」）。拥有者关闭后登记失效，
// 指针格子重新挂载、再次认领——所有权转移。
//
// 创建回滚 / 卸载回滚的 kill 也必须先过 mayKillCreatedSession：daemon 的 S→R 冷恢复
// 去重会把别的格子已拥有的 R 还给本格，那时杀 R 等于杀掉别人正在用的终端。
import { usePanesStore } from "@/stores";
import {
  claimSessionOwnership,
  isSessionHeldElsewhere,
  releaseSessionOwnership,
  resolveSessionOwner,
} from "@/stores/panes/sessionReferences";

type Log = (event: string, extra?: Record<string, unknown>) => void;

/** true = 本格拥有该会话，可以挂接；false = 归别处所有，本格是指针视图。 */
export function claimViewSession(
  sessionId: string,
  tabId: string | undefined,
  paneId: string | undefined,
  log: Log,
): boolean {
  if (!tabId || !paneId) return true;
  const state = usePanesStore.getState();
  if (claimSessionOwnership(state, sessionId, { tabId, leafId: paneId })) return true;
  const owner = resolveSessionOwner(state, sessionId);
  log("session.ownership.pointer", {
    sessionId,
    ownerTabId: owner?.tabId ?? null,
    ownerPaneId: owner?.leafId ?? null,
  });
  return false;
}

/**
 * 创建返回的会话已归别的格子所有（S→R 去重）：本格改为引用它（待恢复形态），
 * 由归属规则渲染成指针视图；不绑定、不杀。
 */
export function pointViewAtOwnedSession(sessionId: string, tabId: string, paneId: string): void {
  usePanesStore.getState().setBackgroundRestoreSession(tabId, paneId, sessionId);
}

/** 回滚 kill 守卫：别的格子仍拥有或引用该会话时绝不能杀。 */
export function mayKillCreatedSession(sessionId: string, tabId?: string, paneId?: string): boolean {
  if (!tabId || !paneId) return true;
  return !isSessionHeldElsewhere(usePanesStore.getState(), sessionId, { tabId, leafId: paneId });
}

export function releaseViewSession(sessionId: string | null | undefined, tabId?: string, paneId?: string): void {
  if (!sessionId || !tabId || !paneId) return;
  releaseSessionOwnership(sessionId, { tabId, leafId: paneId });
}
