// 会话归属规则：**任一 sessionId 只有一个格子拥有并挂接它**。
//
// 事故（770cae85）：同一 PTY 被两个 tab 同挂——隐藏的那个把会话报成 hidden
// （daemon 源头断流），可见那个一帧都收不到；关掉其中一个又按 user-close 杀掉
// 共享 PTY。根因是各条挂接路径各自判重、口径不一。
//
// 规则（所有挂接路径共用本文件）：
// - 「引用」= 格子的 sessionId 或 savedSessionId 等于该会话；
// - 「拥有者」由 resolveSessionOwner 唯一判定：先看归属登记（claim 过且该格子仍
//   有效），否则是已绑定（leaf.sessionId）该会话的格子；
// - 其他引用它的格子是**指针视图**：不挂 TerminalView，只显示「此会话正在 X 中打开 ·
//   前往」。拥有者关掉后登记自动失效，指针格子重新挂载、认领、挂接——所有权转移；
// - 只有在没有任何格子再引用它时才允许 kill（关闭/删布局/创建回滚同口径）。
//
// 星标镜像与原件同 tabId + leafId，视为同一个格子。
import { collectPanels, findSessionInTab, syncTabTerminalState } from "@/lib/paneTree";
import { collectTerminalLeaves } from "@/lib/paneSessions";
import { eachLayoutTree } from "../paneLayoutHelpers";
import type { PanesDraft, PanesState, TabAcrossLayoutsLocation } from "../panesStoreTypes";
import type { Tab, TerminalPaneLeaf, TerminalStatusInfo } from "@/types";
import { useSessionOwnershipStore } from "../useSessionOwnershipStore";
import { findTabAcrossLayouts, findTabBySessionAcrossLayouts } from "./crossLayoutSearch";
import { eachLayout } from "./layoutTraversal";

/** 某个终端格子的身份。 */
export interface TerminalLeafRef {
  tabId: string;
  leafId: string;
}

export interface SessionOwnerLocation extends TerminalLeafRef {
  layoutId: string;
  layoutName: string;
  tabTitle: string;
}

type AnyPanesState = PanesState | PanesDraft;

export function terminalLeafKey(ref: TerminalLeafRef): string {
  return `${ref.tabId}::${ref.leafId}`;
}

function sameLeaf(a: TerminalLeafRef, b: TerminalLeafRef): boolean {
  return a.tabId === b.tabId && a.leafId === b.leafId;
}

/** 遍历全部布局（含星标）的全部终端格子；fn 返回 true 提前结束。 */
function eachTerminalLeaf(
  state: AnyPanesState,
  fn: (layout: { id: string; name: string }, tab: Tab, leaf: TerminalPaneLeaf) => boolean | void,
): void {
  let stop = false;
  eachLayout((state.layouts ?? []) as PanesState["layouts"], (layout) => {
    if (stop) return;
    const tree = layout.id === state.currentLayoutId ? state.rootPane : layout.rootPane;
    if (!tree) return;
    for (const panel of collectPanels(tree as PanesState["rootPane"])) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal" || !tab.terminalRootPane) continue;
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (fn(layout, tab, leaf) === true) {
            stop = true;
            return;
          }
        }
      }
    }
  });
}

function locationOf(layout: { id: string; name: string }, tab: Tab, leaf: TerminalPaneLeaf): SessionOwnerLocation {
  return {
    tabId: tab.id,
    leafId: leaf.id,
    layoutId: layout.id,
    layoutName: layout.name,
    tabTitle: tab.title,
  };
}

/** 被阻断 / 启动失败的格子不能当拥有者（它挂不出任何画面）。 */
function canOwn(leaf: TerminalPaneLeaf): boolean {
  return !leaf.restoreBlockedReason && !leaf.launchError;
}

/**
 * 判定会话的唯一拥有者。登记项有效 = 那个格子还在、没被阻断，且仍指向该会话
 * （已绑定它、待恢复它，或仍在创建途中尚未绑定任何会话）。
 */
export function resolveSessionOwner(
  state: AnyPanesState,
  sessionId: string,
  owners: Readonly<Record<string, string>> = useSessionOwnershipStore.getState().owners,
): SessionOwnerLocation | null {
  const registered = owners[sessionId];
  let found: SessionOwnerLocation | null = null;
  if (registered) {
    eachTerminalLeaf(state, (layout, tab, leaf) => {
      if (terminalLeafKey({ tabId: tab.id, leafId: leaf.id }) !== registered) return false;
      if (canOwn(leaf) && (!leaf.sessionId || leaf.sessionId === sessionId)) {
        found = locationOf(layout, tab, leaf);
      }
      return true;
    });
    if (found) return found;
  }
  eachTerminalLeaf(state, (layout, tab, leaf) => {
    if (leaf.sessionId !== sessionId || !canOwn(leaf)) return false;
    found = locationOf(layout, tab, leaf);
    return true;
  });
  return found;
}

/**
 * 唯一的认领入口：没有别的有效拥有者时把会话登记给 self 并返回 true；
 * 已归别的格子则返回 false——调用方不得挂接，本格成为指针视图。
 */
export function claimSessionOwnership(
  state: AnyPanesState,
  sessionId: string,
  self: TerminalLeafRef,
): boolean {
  const owner = resolveSessionOwner(state, sessionId);
  if (owner && !sameLeaf(owner, self)) return false;
  useSessionOwnershipStore.getState().setOwner(sessionId, terminalLeafKey(self));
  return true;
}

export function releaseSessionOwnership(sessionId: string, self: TerminalLeafRef): void {
  useSessionOwnershipStore.getState().clearOwner(sessionId, terminalLeafKey(self));
}

/**
 * 该格子是不是指针视图：它引用的会话归另一个格子所有时，返回拥有者位置。
 * 被阻断 / 启动失败的格子照常显示各自的面板，不当指针。
 */
export function findSessionPointer(
  state: AnyPanesState,
  self: TerminalLeafRef,
  leaf: Pick<TerminalPaneLeaf, "sessionId" | "savedSessionId" | "restoreBlockedReason" | "launchError">,
  owners?: Readonly<Record<string, string>>,
): SessionOwnerLocation | null {
  const sessionId = leaf.sessionId ?? leaf.savedSessionId;
  if (!sessionId || !canOwn(leaf as TerminalPaneLeaf)) return null;
  const owner = resolveSessionOwner(state, sessionId, owners);
  return owner && !sameLeaf(owner, self) ? owner : null;
}

/**
 * 除 `excludeTabIds` 之外（以及 `excludeLeaf` 这一格之外）仍被任何格子引用的会话
 * （sessionId 或 savedSessionId）。关闭路径用它做保护集：别的格子还引用着的
 * PTY 不得 kill，也不得 detach（detachOutput 会清掉该会话的**全部**订阅者）。
 */
export function collectSessionsReferencedElsewhere(
  state: AnyPanesState,
  excludeTabIds: ReadonlySet<string>,
  excludeLeaf?: TerminalLeafRef,
): Set<string> {
  const referenced = new Set<string>();
  eachLayout((state.layouts ?? []) as PanesState["layouts"], (layout) => {
    const tree = layout.id === state.currentLayoutId ? state.rootPane : layout.rootPane;
    if (!tree) return;
    for (const panel of collectPanels(tree as PanesState["rootPane"])) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal" || excludeTabIds.has(tab.id)) continue;
        if (!tab.terminalRootPane) {
          if (tab.sessionId) referenced.add(tab.sessionId);
          if (tab.savedSessionId) referenced.add(tab.savedSessionId);
          continue;
        }
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (excludeLeaf && sameLeaf(excludeLeaf, { tabId: tab.id, leafId: leaf.id })) continue;
          if (leaf.sessionId) referenced.add(leaf.sessionId);
          if (leaf.savedSessionId) referenced.add(leaf.savedSessionId);
        }
      }
    }
  });
  return referenced;
}

/** 删除整个布局时仍需保留的会话：其他布局里还有格子引用它们。 */
export function collectSessionsReferencedOutsideLayout(state: AnyPanesState, layoutId: string): Set<string> {
  const referenced = new Set<string>();
  eachLayout((state.layouts ?? []) as PanesState["layouts"], (layout) => {
    if (layout.id === layoutId) return;
    const tree = layout.id === state.currentLayoutId ? state.rootPane : layout.rootPane;
    if (!tree) return;
    for (const panel of collectPanels(tree as PanesState["rootPane"])) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal") continue;
        if (tab.sessionId) referenced.add(tab.sessionId);
        if (tab.savedSessionId) referenced.add(tab.savedSessionId);
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (leaf.sessionId) referenced.add(leaf.sessionId);
          if (leaf.savedSessionId) referenced.add(leaf.savedSessionId);
        }
      }
    }
  });
  return referenced;
}

/**
 * 创建回滚 / 卸载回滚前的守卫：该会话是否仍被别的格子拥有或引用。
 * 是 → 绝不能杀（典型：daemon 的 S→R 冷恢复去重把别的格子已拥有的 R 还给了本格）。
 */
export function isSessionHeldElsewhere(
  state: AnyPanesState,
  sessionId: string,
  self: TerminalLeafRef,
): boolean {
  const owner = resolveSessionOwner(state, sessionId);
  if (owner && !sameLeaf(owner, self)) return true;
  return collectSessionsReferencedElsewhere(state, new Set(), self).has(sessionId);
}

/**
 * 找能显示该会话的 tab，供「聚焦而不是再接管一份」使用：拥有者所在 tab 优先，
 * 其次是已绑定的，再次是待恢复引用（未激活布局里只有 savedSessionId 的格子）。
 * 只剩被阻断的引用时返回 null——调用方应走接管（adoptSession 会复活那个格子）。
 */
export function findTabReferencingSessionAcrossLayouts(
  state: PanesState,
  sessionId: string,
): TabAcrossLayoutsLocation | null {
  const owner = resolveSessionOwner(state, sessionId);
  if (owner) {
    const location = findTabAcrossLayouts(state, owner.tabId);
    if (location) return location;
  }
  const live = findTabBySessionAcrossLayouts(state, sessionId);
  if (live) return live;
  let found: TabAcrossLayoutsLocation | null = null;
  eachLayoutTree(state, (layout, tree) => {
    if (found) return;
    for (const panel of collectPanels(tree)) {
      const tab = panel.tabs.find((candidate) =>
        !findSessionInTab(candidate, sessionId)
        && (
          candidate.contentType === "terminal" && candidate.terminalRootPane
            ? collectTerminalLeaves(candidate.terminalRootPane)
              .some((leaf) => !leaf.sessionId && leaf.savedSessionId === sessionId && canOwn(leaf))
            : !candidate.sessionId && candidate.savedSessionId === sessionId
        ));
      if (tab) {
        found = { layoutId: layout.id, layoutName: layout.name, tree, panel, tab };
        return;
      }
    }
  });
  return found;
}

/**
 * 接管 / 聚焦前让引用该会话的格子能重新挂接：若没有有效拥有者，把第一个引用它的格子
 * 解除阻断、置为待恢复并认领给它（它挂载时会 reattach）。返回该格子所在 tabId。
 * 已有有效拥有者时返回拥有者 tabId，不改任何东西。
 */
export function reviveSessionReference(state: PanesDraft, sessionId: string): string | null {
  const owner = resolveSessionOwner(state, sessionId);
  if (owner) return owner.tabId;
  let revived: { tab: Tab; leaf: TerminalPaneLeaf } | null = null;
  eachTerminalLeaf(state, (_layout, tab, leaf) => {
    if (leaf.sessionId !== sessionId && leaf.savedSessionId !== sessionId) return false;
    revived = { tab, leaf };
    return true;
  });
  if (!revived) return null;
  const { tab, leaf } = revived as { tab: Tab; leaf: TerminalPaneLeaf };
  if (leaf.sessionId !== sessionId) {
    leaf.savedSessionId = sessionId;
    leaf.sessionId = null;
    leaf.restoring = true;
  }
  leaf.restoreBlockedReason = undefined;
  leaf.restoreBlockedSessionId = undefined;
  leaf.launchError = undefined;
  syncTabTerminalState(tab);
  useSessionOwnershipStore.getState().setOwner(sessionId, terminalLeafKey({ tabId: tab.id, leafId: leaf.id }));
  return tab.id;
}

/**
 * restoreLiveDaemonSessions 的实现：把 savedSessionId 仍存活的待恢复格子直接
 * 绑定。同一会话只给一个格子（已有拥有者的、或本轮已给过的跳过——它们成为指针视图）。
 */
export function adoptLiveSavedSessions(
  state: PanesDraft,
  statuses: readonly TerminalStatusInfo[],
): number {
  const liveSessionIds = new Set(
    statuses.filter((status) => status.status !== "exited").map((status) => status.sessionId),
  );
  if (liveSessionIds.size === 0) return 0;
  const claimed = new Set<string>();
  let restored = 0;
  eachLayoutTree(state, (_layout, tree) => {
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal" || !tab.terminalRootPane) continue;
        // A local status snapshot cannot prove ownership on another device.
        if (tab.projectId?.startsWith("device:")) continue;
        let changed = false;
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          const savedSessionId = leaf.savedSessionId;
          if (!leaf.restoring || !savedSessionId || !liveSessionIds.has(savedSessionId)) continue;
          if (claimed.has(savedSessionId)) continue;
          if (!claimSessionOwnership(state, savedSessionId, { tabId: tab.id, leafId: leaf.id })) continue;
          claimed.add(savedSessionId);
          leaf.sessionId = savedSessionId;
          leaf.restoring = false;
          leaf.savedSessionId = undefined;
          leaf.restoreMode = "adopted";
          changed = true;
          restored += 1;
        }
        if (changed) syncTabTerminalState(tab);
      }
    }
  });
  return restored;
}
