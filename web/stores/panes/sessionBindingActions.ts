// 会话绑定/恢复 actions：resumeId 绑定、断连重连、daemon 会话收养与锚点接管、
// 引用会话收集。从 usePanesStore.ts 拆出（纯代码移动，逻辑不变）；
// 在 usePanesStore 里 spread 挂载。
import { collectPanels, findPane, generateId, notifyTerminalLayoutChanged, syncTabTerminalState } from "@/lib/paneTree";
import { collectTerminalLeaves, findTerminalPane } from "@/lib/paneSessions";
import { launchProfileIdForLaunch } from "@/lib/launchProfileSnapshot";
import { terminalService, ensureListeners } from "@/services/terminalService";
import { waitForTerminalRestoreBarrierWithDeadline } from "@/services/terminalRestoreBarrier";
import { projectPathsEquivalent } from "@/utils/projectIdentity";
import type { PaneNode, Tab } from "@/types";
import { activateFirstNormalLayout, eachLayoutTree, isNormalLayout } from "../paneLayoutHelpers";
import { useTerminalStatusStore } from "../useTerminalStatusStore";
import type { PanesDraft, PanesState } from "../panesStoreTypes";
import { createTab } from "./createTab";
import { findTabAcrossLayouts } from "./crossLayoutSearch";
import { eachLayout, findLayout } from "./layoutTraversal";
import { adoptLiveSavedSessions, claimSessionOwnership, reviveSessionReference } from "./sessionReferences";
import type { PanesStoreAccess } from "./storeAccess";

export type SessionBindingActions = Pick<
  PanesState,
  | "updateTabAgentResumeId"
  | "markTerminalLaunchFailed"
  | "updateTabClaudeSession"
  | "setTabResumeBinding"
  | "reconnectTab"
  | "restoreLiveDaemonSessions"
  | "getRestorableTabs"
  | "collectReferencedSessionIds"
  | "setBackgroundRestoreSession"
  | "setSessionLeaseReadOnly"
  | "canCreateTerminalSession"
  | "attachSessionToAnchor"
  | "adoptSession"
>;

/** 后台接管落在哪棵树：指定布局 → 当前布局 → 第一个普通布局；当前布局的树以工作副本为准。 */
function backgroundAdoptTarget(
  state: PanesDraft,
  layoutId: string | undefined,
): { rootPane: PanesDraft["rootPane"]; activePaneId: string } | null {
  const layout = findLayout(state.layouts, (item) => item.id === layoutId && isNormalLayout(item))
    ?? findLayout(state.layouts, (item) => item.id === state.currentLayoutId && isNormalLayout(item))
    ?? findLayout(state.layouts, isNormalLayout);
  if (!layout) return null;
  return layout.id === state.currentLayoutId ? state : layout;
}

export function createSessionBindingActions({ set, get }: PanesStoreAccess): SessionBindingActions {
  return {
    updateTabAgentResumeId: (ptySessionId, agentResumeId, resumeIdSource) => {
      let found = false;
      let changed = false;
      set((state) => {
        const update = (node: PaneNode): boolean => {
          if (node.type === "panel") {
            for (const tab of node.tabs) {
              if (tab.contentType === "terminal" && tab.terminalRootPane) {
                for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
                  if (leaf.sessionId === ptySessionId) {
                    if (
                      leaf.resumeId !== agentResumeId
                      || (resumeIdSource && leaf.resumeIdSource !== resumeIdSource)
                    ) {
                      changed = true;
                    }
                    leaf.resumeId = agentResumeId;
                    if (resumeIdSource) leaf.resumeIdSource = resumeIdSource;
                    syncTabTerminalState(tab);
                    return true;
                  }
                }
              } else if (tab.sessionId === ptySessionId) {
                if (
                  tab.resumeId !== agentResumeId
                  || (resumeIdSource && tab.resumeIdSource !== resumeIdSource)
                ) {
                  changed = true;
                }
                tab.resumeId = agentResumeId;
                if (resumeIdSource) tab.resumeIdSource = resumeIdSource;
                return true;
              }
            }
          } else {
            for (const child of node.children) {
              if (update(child)) return true;
            }
          }
          return false;
        };
        eachLayoutTree(state, (_layout, tree) => {
          if (update(tree)) {
            found = true;
          }
        });
      });
      // resumeId 是恢复身份，必须尽快进共享快照——只靠 60s 定时器落盘的话，
      // 异常退出会恢复到旧会话。同值 no-op：daemon 重连会全量重放 identity
      // 事件，不做去重会把重放风暴变成一轮轮无意义的快照写盘。
      if (changed) notifyTerminalLayoutChanged("resume-id.update");
      return found;
    },

    markTerminalLaunchFailed: (ptySessionId, failure) => {
      let found = false;
      set((state) => {
        eachLayoutTree(state, (_layout, tree) => {
          if (found) return;
          for (const panel of collectPanels(tree)) {
            for (const tab of panel.tabs) {
              if (tab.contentType !== "terminal" || !tab.terminalRootPane) continue;
              for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
                if (leaf.sessionId !== ptySessionId) continue;
                leaf.launchFailure = failure;
                // 预发的 resume id 指向一个从未存在的会话：本地也撤掉，
                // 不等后端 history-updated 再清一遍（它仍会来，幂等）。
                leaf.resumeId = undefined;
                leaf.resumeIdSource = undefined;
                leaf.restoreMode = "failed";
                syncTabTerminalState(tab);
                found = true;
                return;
              }
            }
          }
        });
      });
      // 必须立刻进共享快照：异常退出后恢复要据此判 failed 而不是 resumed。
      if (found) notifyTerminalLayoutChanged("launch-failure.update");
      return found;
    },

    updateTabClaudeSession: (ptySessionId, claudeSessionId) => {
      get().updateTabAgentResumeId(ptySessionId, claudeSessionId);
    },

    setTabResumeBinding: (tabId, resumeId, resumeIdSource) => {
      let changed = false;
      set((state) => {
        const location = findTabAcrossLayouts(state, tabId);
        if (!location || location.tab.contentType !== "terminal") return;
        const tab = location.tab;
        if (tab.terminalRootPane) {
          const leaves = collectTerminalLeaves(tab.terminalRootPane);
          const activeLeaf =
            (tab.activeTerminalPaneId
              ? leaves.find((leaf) => leaf.id === tab.activeTerminalPaneId)
              : null) ?? leaves[0];
          if (activeLeaf) {
            changed = activeLeaf.resumeId !== resumeId;
            activeLeaf.resumeId = resumeId;
            activeLeaf.resumeIdSource = resumeId ? resumeIdSource : undefined;
          }
          syncTabTerminalState(tab);
        } else {
          changed = tab.resumeId !== resumeId;
          tab.resumeId = resumeId;
          tab.resumeIdSource = resumeId ? resumeIdSource : undefined;
        }
      });
      // 与 updateTabAgentResumeId 同理：手动绑定/解绑也要立刻进共享快照。
      if (changed) notifyTerminalLayoutChanged("resume-id.update");
    },

    reconnectTab: async (_paneId, tabId, terminalPaneId) => {
      try {
        await ensureListeners();
        await waitForTerminalRestoreBarrierWithDeadline();
        // 屏障完成后立即重读，避免 reconciliation 已认领/阻断该 leaf 后仍按旧快照重建。
        const location = findTabAcrossLayouts(get(), tabId);
        const tab = location?.tab;
        if (!tab || !tab.projectPath) return null;
        const leafId = terminalPaneId ?? tab.activeTerminalPaneId ?? "";
        const terminalLeaf = tab.contentType === "terminal" && tab.terminalRootPane
          ? findTerminalPane(tab.terminalRootPane, leafId)
          : null;
        const leaf = terminalLeaf?.type === "leaf" ? terminalLeaf : null;
        if (leaf?.restoreBlockedReason) return null;
        if (leaf?.sessionId && !leaf.disconnected) return leaf.sessionId;
        const launchId = generateId("launch");
        get().updateTerminalLaunchId(tabId, leafId, launchId);
        const sessionId = await terminalService.createSession({
          launchId,
          projectPath: tab.projectPath,
          launchCwd: leaf?.launchExtras?.launchCwd ?? tab.launchExtras?.launchCwd,
          cols: 80,
          rows: 24,
          workspaceName: leaf?.workspaceName ?? tab.workspaceName,
          providerId: leaf?.providerId ?? tab.providerId,
          providerAccountId: leaf?.providerAccountId ?? tab.providerAccountId,
          modelId: leaf?.modelId ?? tab.modelId,
          providerSelection: leaf?.providerSelection ?? tab.providerSelection,
          launchProfileId: launchProfileIdForLaunch(leaf ?? {}) ?? launchProfileIdForLaunch(tab),
          workspacePath: leaf?.workspacePath ?? tab.workspacePath,
          workspaceSnapshotId: leaf?.workspaceSnapshotId ?? tab.workspaceSnapshotId,
          cliTool: leaf?.cliTool ?? tab.cliTool,
          ssh: leaf?.ssh ?? tab.ssh,
          wsl: leaf?.wsl ?? tab.wsl,
          originLayoutId: location?.layoutId,
          originTabId: tabId,
          originTerminalPaneId: leaf?.id,
        });

        // 更新 tab 的 sessionId 和断连状态
        set((state) => {
          const currentLocation = findTabAcrossLayouts(state, tabId);
          const t = currentLocation?.tab;
          if (!t) return;
          if (t.contentType === "terminal" && t.terminalRootPane) {
            const currentLeaf = findTerminalPane(
              t.terminalRootPane,
              terminalPaneId ?? t.activeTerminalPaneId ?? ""
            );
            if (currentLeaf?.type === "leaf") {
              currentLeaf.sessionId = sessionId;
              currentLeaf.disconnected = false;
            }
            syncTabTerminalState(t);
          } else {
            t.sessionId = sessionId;
            t.disconnected = false;
          }
          // Restore the original SSH tab title after reconnection succeeds.
          if (t.ssh && t.machineName) {
            const name = t.projectPath.split(/[/\\]/).pop() || "Terminal";
            t.title = `[${t.machineName}] ${name}`;
          }
        });
        if (leaf) get().syncTerminalProviderAccount(tabId, leaf.id, launchId);

        return sessionId;
      } catch (error) {
        console.error("[reconnectTab] Failed to reconnect:", error);
        return null;
      }
    },

    restoreLiveDaemonSessions: (statuses) => {
      let restored = 0;
      set((state) => {
        restored = adoptLiveSavedSessions(state, statuses);
      });
      return restored;
    },

    getRestorableTabs: () => {
      set((state) => {
        eachLayoutTree(state, (_layout, tree) => {
          for (const panel of collectPanels(tree)) {
            for (const tab of panel.tabs) {
              if (tab.contentType === "terminal") {
                syncTabTerminalState(tab);
              }
            }
          }
        });
      });

      const result: Array<{ tab: Tab; paneId: string; layoutId: string }> = [];
      eachLayoutTree(get(), (layout, tree) => {
        for (const panel of collectPanels(tree)) {
          for (const tab of panel.tabs) {
            // Keep device tabs in the layout snapshot. Never record them as
            // local PTYs or schedule local background launches for their paths.
            if (tab.contentType === "terminal" && tab.projectPath && !tab.projectId?.startsWith("device:")) {
              result.push({ tab, paneId: panel.id, layoutId: layout.id });
            }
          }
        }
      });
      return result;
    },

    collectReferencedSessionIds: () => {
      const referenced = new Set<string>();
      const state = get();
      // 不用 eachLayoutTree：它跳过星标布局，而星标布局里的 tab 同样引用会话。
      eachLayout(state.layouts, (layout) => {
        const tree = layout.id === state.currentLayoutId ? state.rootPane : layout.rootPane;
        if (!tree) return;
        for (const panel of collectPanels(tree)) {
          for (const tab of panel.tabs) {
            if (tab.contentType !== "terminal") continue;
            if (tab.sessionId) referenced.add(tab.sessionId);
            // tab.savedSessionId 自批5 绞杀后不再物化刷新：有树时该值可能是快照载入的
            // 陈旧拷贝。保护集语义是超集安全（多保护≠误杀），保留读取以覆盖 legacy 形态。
            if (tab.savedSessionId) referenced.add(tab.savedSessionId);
            for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
              if (leaf.sessionId) referenced.add(leaf.sessionId);
              if (leaf.savedSessionId) referenced.add(leaf.savedSessionId);
            }
          }
        }
      });
      return referenced;
    },

    setBackgroundRestoreSession: (tabId, terminalPaneId, savedSessionId) => {
      set((state) => {
        const location = findTabAcrossLayouts(state, tabId);
        const tab = location?.tab;
        if (!tab || tab.contentType !== "terminal" || !tab.terminalRootPane) return;
        const leaf = findTerminalPane(tab.terminalRootPane, terminalPaneId);
        if (leaf?.type !== "leaf") return;
        // 后台已为该 leaf 建好会话：写成"可重连的 savedSession"并保持 restoring，
        // 用户切到该布局时 TerminalView 的 deferred 重恢复会 findLiveSavedSessionId 命中并 reattach（不重建）。
        leaf.savedSessionId = savedSessionId;
        leaf.restoring = true;
        leaf.sessionId = null;
        leaf.restoreBlockedReason = undefined;
        leaf.leaseReadOnly = false;
        syncTabTerminalState(tab);
      });
    },

    setSessionLeaseReadOnly: (sessionId, readOnly) => {
      set((state) => {
        eachLayout(state.layouts, (layout) => {
          const tree = layout.id === state.currentLayoutId ? state.rootPane : layout.rootPane;
          if (!tree) return;
          for (const panel of collectPanels(tree)) {
            for (const tab of panel.tabs) {
              if (tab.contentType !== "terminal" || !tab.terminalRootPane) continue;
              let changed = false;
              for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
                if (leaf.sessionId !== sessionId && leaf.savedSessionId !== sessionId) continue;
                leaf.leaseReadOnly = readOnly;
                changed = true;
              }
              if (changed) syncTabTerminalState(tab);
            }
          }
        });
      });
    },

    canCreateTerminalSession: (
      tabId,
      terminalPaneId,
      expectedSavedSessionId,
      allowLiveExpectedSession = false,
    ) => {
      const location = findTabAcrossLayouts(get(), tabId);
      const tab = location?.tab;
      if (!tab || tab.contentType !== "terminal" || !tab.terminalRootPane) return false;
      const leaf = findTerminalPane(tab.terminalRootPane, terminalPaneId);
      const savedSessionStatus = expectedSavedSessionId
        ? useTerminalStatusStore.getState().statusMap.get(expectedSavedSessionId)
        : undefined;
      return leaf?.type === "leaf"
        && !leaf.sessionId
        && !leaf.restoreBlockedReason
        && leaf.savedSessionId === expectedSavedSessionId
        && (
          allowLiveExpectedSession
          || !savedSessionStatus
          || savedSessionStatus.status === "exited"
        );
    },

    attachSessionToAnchor: (anchor) => {
      // 历史记录缺任一锚点维度时只允许用户显式接管，绝不做启动自动认领。
      if (
        !anchor.layoutId
        || !anchor.tabId
        || !anchor.terminalPaneId
        || !anchor.expectedProjectPath
      ) return false;
      const layoutId = anchor.layoutId;
      const terminalPaneId = anchor.terminalPaneId;
      const expectedProjectPath = anchor.expectedProjectPath;

      let attached = false;
      set((state) => {
        const location = findTabAcrossLayouts(state, anchor.tabId);
        if (!location) return;
        // 锚点带 layoutId 时必须同布局：tab id 理论上全局唯一，但布局快照互相
        // 覆盖过的历史数据里出现过跨布局同 id，宁可不认领。
        if (location.layoutId !== layoutId) return;

        const tab = location.tab;
        if (tab.contentType !== "terminal" || !tab.terminalRootPane) return;

        // 项目身份必须等价。直接比字符串会把 /mnt/d/x 与 D:\x 判成不同项目，
        // 所以走 projectIdentityKey（与 Rust 侧 canonical_project_path 对齐）。
        if (
          !tab.projectPath
          || !projectPathsEquivalent(expectedProjectPath, tab.projectPath)
        ) {
          return;
        }

        const leaves = collectTerminalLeaves(tab.terminalRootPane);
        const leaf = leaves.find((item) => item.id === terminalPaneId);
        if (!leaf) return;
        // 该格子已有活会话或另一个待恢复会话 → 不覆盖。
        if (leaf.sessionId || (leaf.savedSessionId && leaf.savedSessionId !== anchor.sessionId)) return;

        // 归属规则（sessionReferences）：已归别的格子所有 → 拒绝；否则认领给锚点格子。
        // 其他只是引用它（savedSessionId）的格子不阻止挂载——它们成为指针视图。
        if (!claimSessionOwnership(state, anchor.sessionId, { layoutId, tabId: tab.id, leafId: leaf.id })) return;

        leaf.savedSessionId = anchor.sessionId;
        leaf.restoring = true;
        leaf.sessionId = null;
        leaf.restoreMode = "adopted";
        leaf.restoreBlockedReason = undefined;
        leaf.leaseReadOnly = false;
        syncTabTerminalState(tab);
        attached = true;
      });

      return attached;
    },

    adoptSession: (sessionId, meta, placement) => {
      // 已被本实例某个 tab 引用（含未激活布局里待 reattach 的 savedSessionId）
      // → 不重复建，直接把既有 tab 交回给调用方聚焦。一个 PTY 只挂一个格子。
      // 归属规则：已有格子引用它 → 返回拥有者 tab；没有有效拥有者（引用全被阻断/待恢复）
      // 则解除阻断并认领给其中一个格子，让它 reattach。只有完全无人引用才新建 tab。
      let revivedTabId: string | null = null;
      set((state) => {
        revivedTabId = reviveSessionReference(state, sessionId);
      });
      if (revivedTabId) return revivedTabId;

      let adoptedTabId: string | null = null;
      set((state) => {
        const background = placement?.background === true;
        if (!background && !activateFirstNormalLayout(state)) return;
        const target = background ? backgroundAdoptTarget(state, placement?.layoutId) : state;
        if (!target) return;
        const found = findPane(target.rootPane, target.activePaneId);
        const pane = found?.type === "panel" ? found : collectPanels(target.rootPane)[0];
        if (!pane) return;

        const tab = createTab({
          projectId: meta.projectId ?? sessionId,
          launchExtras: meta.launchCwd ? { launchCwd: meta.launchCwd } : undefined,
          projectPath: meta.projectPath,
          workspaceName: meta.workspaceName,
          workspacePath: meta.workspacePath,
          workspaceSnapshotId: meta.workspaceSnapshotId,
          providerId: meta.providerId,
          providerAccountId: meta.providerAccountId,
          modelId: meta.modelId,
          providerSelection: meta.providerSelection,
          launchProfileId: meta.launchProfileId,
          cliTool: meta.cliTool,
          resumeId: meta.resumeId,
          customTitle: meta.customTitle,
          ssh: meta.ssh,
          wsl: meta.wsl,
        });
        const leaf = tab.terminalRootPane;
        if (leaf?.type !== "leaf") return;
        // 与 setBackgroundRestoreSession 同形：写成"可重连的 savedSession"，
        // 由 TerminalView 的恢复路径 reattach 到这条已存在的 PTY，不新建。
        leaf.savedSessionId = sessionId;
        leaf.restoring = true;
        leaf.sessionId = null;
        leaf.restoreMode = "adopted";
        syncTabTerminalState(tab);

        pane.tabs.push(tab);
        if (!background) {
          pane.activeTabId = tab.id;
          state.activePaneId = pane.id;
        } else if (!pane.tabs.some((item) => item.id === pane.activeTabId)) {
          // 原来空着的面板没有可保留的选中
          pane.activeTabId = tab.id;
        }
        adoptedTabId = tab.id;
      });

      if (adoptedTabId) get().autoBindLayoutWorkspaceFromTabs();
      return adoptedTabId;
    },
  };
}
