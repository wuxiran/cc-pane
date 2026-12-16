// TerminalView 挂接路径与归属规则（stores/panes/sessionReferences.ts）的接口。
//
// 每条挂接路径（init 的 attach / 冷恢复创建、激活时的 deferred 恢复）在把 PTY 绑到
// 本格之前都必须先 claimViewSession：会话已归别的格子所有时不挂接，本格成为指针视图
// （TerminalTabContent 渲染「此会话正在 X 中打开 · 前往」）。拥有者关闭后登记失效，
// 指针格子重新挂载、再次认领——所有权转移。
//
// 身份 = 布局 + tabId + leafId + **挂载实例**。同一格子 remount（分屏 / 移动标签）时
// 旧实例的创建请求可能晚到，并经 daemon S→R 去重拿到新实例已绑定的同一个 R：
// 旧实例既不能认领（已卸载），回滚也绝不能杀任何存活挂载已绑定 / 认领的会话。
import { useContext, useEffect, useRef } from "react";
import { LayoutIdContext } from "@/contexts/LayoutVisibilityContext";
import { usePanesStore } from "@/stores";
import {
  claimSessionOwnership,
  mayRollbackKillSession,
  releaseSessionOwnership,
  resolveSessionOwner,
  terminalLeafKey,
} from "@/stores/panes/sessionReferences";
import {
  isMountLive,
  markMountDead,
  markMountLive,
  nextMountInstance,
} from "@/stores/useSessionOwnershipStore";

type Log = (event: string, extra?: Record<string, unknown>) => void;

/** 一个 TerminalView 挂载实例在归属规则里的身份。 */
export interface OwnershipView {
  layoutId: string | null;
  tabId: string;
  leafId: string;
  instance: string;
}

/**
 * 本组件实例的归属身份：挂载期间登记为存活实例，卸载即注销。
 * 无 tabId / paneId（镜像、独立窗口外的旧路径）时为 null——不参与归属。
 */
export function useOwnershipView(tabId: string | undefined, paneId: string | undefined): { current: OwnershipView | null } {
  const layoutId = useContext(LayoutIdContext);
  const instanceRef = useRef<string | null>(null);
  instanceRef.current ??= nextMountInstance();
  const viewRef = useRef<OwnershipView | null>(null);
  const instance = instanceRef.current;
  viewRef.current = tabId && paneId ? { layoutId, tabId, leafId: paneId, instance } : null;
  // 必须在 init / deferred-restore 的 hook 之前调用：同组件 effect 按声明顺序执行，
  // 挂接路径启动时本实例已登记为存活；卸载（cleanup）即注销。
  useEffect(() => {
    const view = viewRef.current;
    if (view) markMountLive(instance, terminalLeafKey(usePanesStore.getState(), view));
    return () => markMountDead(instance);
  }, [instance, layoutId, tabId, paneId]);
  return viewRef;
}

/** true = 本格拥有该会话，可以挂接；false = 归别处所有（或本实例已卸载），本格不挂接。 */
export function claimViewSession(sessionId: string, view: OwnershipView | null, log: Log): boolean {
  if (!view) return true;
  const state = usePanesStore.getState();
  if (claimSessionOwnership(state, sessionId, view, view.instance)) return true;
  const owner = resolveSessionOwner(state, sessionId);
  log("session.ownership.pointer", {
    sessionId,
    ownerLayoutId: owner?.layoutId ?? null,
    ownerTabId: owner?.tabId ?? null,
    ownerPaneId: owner?.leafId ?? null,
    stale: !isMountLive(view.instance),
  });
  return false;
}

/**
 * 创建返回的会话已归别的格子所有（S→R 去重）：本格改为引用它（待恢复形态），
 * 由归属规则渲染成指针视图；不绑定、不杀。已卸载的实例不改树（格子已归新实例管）。
 */
export function pointViewAtOwnedSession(sessionId: string, view: OwnershipView): void {
  if (!isMountLive(view.instance)) return;
  usePanesStore.getState().setBackgroundRestoreSession(view.tabId, view.leafId, sessionId);
}

/**
 * 回滚 kill 守卫：任何格子（含本格的新挂载实例）仍绑定 / 引用 / 认领该会话时绝不能杀。
 * sharedRestore = 这次创建带 expectedSavedSessionId（daemon 会把同一个 R 去重给同格子的新实例）。
 */
export function mayKillCreatedSession(sessionId: string, view: OwnershipView | null, sharedRestore = false): boolean {
  if (!view) return true;
  return mayRollbackKillSession(usePanesStore.getState(), sessionId, view, view.instance, sharedRestore);
}

/** 只释放本实例的认领。 */
export function releaseViewSession(sessionId: string | null | undefined, view: OwnershipView | null): void {
  if (!sessionId || !view) return;
  releaseSessionOwnership(usePanesStore.getState(), sessionId, view, view.instance);
}
