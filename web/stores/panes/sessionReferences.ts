// 「一个 PTY 只挂一个格子」的查询底座。
//
// 事故（770cae85）：tab-99e38cb5 所在布局尚未激活，它的 leaf 只有
// `savedSessionId`（restoring，sessionId 仍为 null）。续接/接管走
// findTabBySessionAcrossLayouts 只认 `leaf.sessionId`，判定「没有标签」，于是
// adoptSession 又建了 tab-c386f262 指向同一 PTY；之后布局激活，两个格子同挂
// 一条会话：隐藏那个把会话报成 hidden（daemon 源头断流），可见那个一帧都收不到；
// 关掉其中一个又按 user-close 杀掉了共享 PTY。
//
// 这里的查询把「待恢复引用」（savedSessionId）也算作占用，并给关闭路径提供
// 「别的格子还在用」的保护集。
import { collectPanels, findSessionInTab, syncTabTerminalState } from "@/lib/paneTree";
import { collectTerminalLeaves } from "@/lib/paneSessions";
import { eachLayoutTree } from "../paneLayoutHelpers";
import type { PanesDraft, PanesState, TabAcrossLayoutsLocation } from "../panesStoreTypes";
import type { TerminalStatusInfo } from "@/types";
import { findTabBySessionAcrossLayouts } from "./crossLayoutSearch";
import { eachLayout } from "./layoutTraversal";

/** 某个终端格子的身份（星标镜像与原件同 tabId + leafId，视为同一格子）。 */
export interface TerminalLeafRef {
  tabId: string;
  leafId: string;
}

function treeOf(state: PanesState | PanesDraft, layoutId: string, rootPane: PanesState["rootPane"] | undefined) {
  return layoutId === state.currentLayoutId ? state.rootPane : rootPane;
}

/**
 * 找引用该会话的 tab：先找已绑定（leaf.sessionId）的，再找待恢复引用
 * （leaf.savedSessionId 且尚未绑定）的。接管 / 续接前必须用它判重，
 * 否则未激活布局里等待 reattach 的格子会被当成「没有标签」。
 */
export function findTabReferencingSessionAcrossLayouts(
  state: PanesState,
  sessionId: string,
): TabAcrossLayoutsLocation | null {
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
              .some((leaf) => !leaf.sessionId && leaf.savedSessionId === sessionId)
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
 * 该会话是否已**实际绑定**在另一个格子上（leaf.sessionId === sessionId）。
 * 含星标布局；同 tabId + leafId 的镜像不算「另一个」。
 */
export function findOtherLeafBoundToSession(
  state: PanesState,
  sessionId: string,
  self: TerminalLeafRef,
): TerminalLeafRef | null {
  let found: TerminalLeafRef | null = null;
  eachLayout(state.layouts, (layout) => {
    if (found) return;
    const tree = treeOf(state, layout.id, layout.rootPane);
    if (!tree) return;
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal" || !tab.terminalRootPane) continue;
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (leaf.sessionId !== sessionId) continue;
          if (tab.id === self.tabId && leaf.id === self.leafId) continue;
          found = { tabId: tab.id, leafId: leaf.id };
          return;
        }
      }
    }
  });
  return found;
}

/**
 * 除 `excludeTabIds` 之外（以及 `excludeLeaf` 这一格之外）仍被任何格子引用的会话
 * （sessionId 或 savedSessionId）。关闭路径用它做保护集：别的格子还显示着的
 * PTY 不得 kill，也不得 detach（detachOutput 会清掉该会话的**全部**订阅者）。
 */
export function collectSessionsReferencedElsewhere(
  state: PanesState,
  excludeTabIds: ReadonlySet<string>,
  excludeLeaf?: TerminalLeafRef,
): Set<string> {
  const referenced = new Set<string>();
  eachLayout(state.layouts, (layout) => {
    const tree = treeOf(state, layout.id, layout.rootPane);
    if (!tree) return;
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal" || excludeTabIds.has(tab.id)) continue;
        if (!tab.terminalRootPane) {
          if (tab.sessionId) referenced.add(tab.sessionId);
          if (tab.savedSessionId) referenced.add(tab.savedSessionId);
          continue;
        }
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (excludeLeaf && tab.id === excludeLeaf.tabId && leaf.id === excludeLeaf.leafId) continue;
          if (leaf.sessionId) referenced.add(leaf.sessionId);
          if (leaf.savedSessionId) referenced.add(leaf.savedSessionId);
        }
      }
    }
  });
  return referenced;
}

/**
 * restoreLiveDaemonSessions 的实现：把 savedSessionId 仍存活的待恢复格子直接
 * 标成已认领。同一会话只认领给**一个**格子——已经绑定在别处的、或本轮已认领
 * 过的，跳过（留给挂载期去重守卫处理，绝不两格同挂）。
 */
export function adoptLiveSavedSessions(
  state: PanesDraft,
  statuses: readonly TerminalStatusInfo[],
): number {
  const liveSessionIds = new Set(
    statuses.filter((status) => status.status !== "exited").map((status) => status.sessionId),
  );
  if (liveSessionIds.size === 0) return 0;
  const bound = new Set<string>();
  eachLayoutTree(state, (_layout, tree) => {
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal" || !tab.terminalRootPane) continue;
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          if (leaf.sessionId) bound.add(leaf.sessionId);
        }
      }
    }
  });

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
          if (bound.has(savedSessionId)) continue;
          bound.add(savedSessionId);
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
