/** Orchestrator IPC event listeners and launch-task placement. */
import { useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { toastErr, toastInfo } from "@/lib/feedback";
import i18n from "@/i18n";
import { nextLaunchId } from "@/components/panes/terminalLaunchIdentity";
import {
  usePanesStore,
  useActivityBarStore,
  useFileBrowserStore,
  useEditorTabsStore,
  useSettingsStore,
  useTerminalStatusStore,
} from "@/stores";
import { waitForTerminalRestoreBarrier } from "@/services/terminalRestoreBarrier";
import { terminalService } from "@/services/terminalService";
import { isTauriRuntime } from "@/services/runtime";
import { buildPanesQueryPayload } from "./orchestratorPanesQuery";
import { listenCanvasCommands } from "./orchestratorCanvasCommand";
import { listenCloseTab } from "./orchestratorCloseTab";
import { listenSwitchProfile } from "./orchestratorSwitchProfile";
import { resolveWorkspaceLaunchLayout } from "@/utils/layoutWorkspace";
import {
  notifyOpenedInOtherLayout,
  resolveBrowserPlacement,
  resolveCallerPlacement,
} from "./orchestratorOpenRouting";
import type { CliTool } from "@/types";
import type { OrchestratorLaunchPayload } from "./orchestratorLaunchPayload";
import { isQuietLaunch, placeWithoutFocus } from "./orchestratorLaunchFocus";

function registerAsyncListener(
  pending: Promise<UnlistenFn>,
  unlisteners: UnlistenFn[],
  isDisposed: () => boolean,
): void {
  void pending.then((unlisten) => {
    if (isDisposed()) unlisten();
    else unlisteners.push(unlisten);
  }).catch((error: unknown) => console.error("[Orchestrator] Failed to register event listener:", error));
}

function focusExistingLaunch(payload: OrchestratorLaunchPayload): boolean {
  const panes = usePanesStore.getState();
  const existing = [
    payload.sessionId?.trim() ? panes.findTabBySessionAcrossLayouts(payload.sessionId.trim()) : null,
    payload.tabId?.trim() ? panes.findTabAcrossLayouts(payload.tabId.trim()) : null,
  ].find((location) => location != null);
  if (!existing) return false;
  console.info("[Orchestrator] Ignoring duplicate launch-task event:", { sessionId: payload.sessionId, tabId: payload.tabId, existingTabId: existing.tab.id });
  if (!isQuietLaunch(payload) && existing.layoutId === panes.currentLayoutId) panes.selectTab(existing.panel.id, existing.tab.id);
  return true;
}

export function useOrchestratorListener() {
  useEffect(() => {
    if (!isTauriRuntime()) return;

    const unlisteners: UnlistenFn[] = [];
    let disposed = false;
    const webview = getCurrentWebview();
    const register = (pending: Promise<UnlistenFn>) => registerAsyncListener(pending, unlisteners, () => disposed);

    const pending = new Set<string>();
    const launchListener = webview
      .listen<OrchestratorLaunchPayload>(
        "orchestrator-launch-task",
        async (event) => {
          const {
            sessionId,
            projectPath,
            projectId,
            workspaceName,
            providerId,
            providerAccountId,
            modelId,
            providerSelection,
            launchProfileId,
            workspacePath,
            title,
            paneId: targetPaneId,
            layoutId: targetLayoutId,
            layoutName: targetLayoutName,
            cliTool: rawCliTool,
            wsl,
            ssh,
          } = event.payload;

          console.info(
            "[Orchestrator] Received launch-task event:",
            event.payload
          );

          if (!projectPath?.trim()) {
            console.warn("[Orchestrator] Ignoring launch-task without projectPath:", event.payload);
            toastErr(i18n.t("orchestratorLaunchProjectPathMissing", { ns: "panes" }));
            return;
          }

          const fromDaemon = event.payload.daemonLaunch === true;
          if (fromDaemon && !sessionId?.trim()) return;
          if (fromDaemon) {
            if (pending.has(sessionId)) return;
            pending.add(sessionId);
            try {
              await waitForTerminalRestoreBarrier();
              if (disposed || !(await terminalService.adoptSession(sessionId))) return;
              if (disposed) {
                if (!usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId)) {
                  await terminalService.releaseSession(sessionId);
                }
                return;
              }
            } catch (error) {
              console.warn("[Orchestrator] Could not adopt pending launch", error);
              return;
            } finally {
              pending.delete(sessionId);
            }
          }
          const acknowledge = (tabId: string) => {
            if (fromDaemon) void invoke("report_orchestrator_launch", { sessionId, tabId })
              .catch((error: unknown) => console.warn("[Orchestrator] Launch acknowledgement failed", error));
          };
          if (focusExistingLaunch(event.payload)) {
            const existing = usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId);
            if (existing) acknowledge(existing.tab.id);
            else if (fromDaemon) await terminalService.releaseSession(sessionId);
            return;
          }

          const placement = event.payload.placement;
          // silent 与重连补播（replayed）都只落位：不切布局 / 视图、不改选中、不弹落位提示。
          const silent = isQuietLaunch(event.payload);
          const followAgentLaunch =
            useSettingsStore.getState().settings?.orchestrator?.followAgentLaunch === true;

          const requestedLayoutName = targetLayoutName?.trim();
          const requestedLayoutId = targetLayoutId?.trim();
          let latestPanesStore = usePanesStore.getState();
          let hasExplicitLayout = false;
          let autoRoutedLayout = false;
          let targetLayout: string | undefined;

          if (requestedLayoutId && latestPanesStore.listLayouts().some((layout) => layout.id === requestedLayoutId)) {
            hasExplicitLayout = true;
            targetLayout = requestedLayoutId;
          } else if (requestedLayoutName) {
            const existingLayout = latestPanesStore
              .listLayouts()
              .find((layout) => layout.name.trim() === requestedLayoutName);
            const layoutId = existingLayout?.id ?? latestPanesStore.createLayout(requestedLayoutName);
            hasExplicitLayout = true;
            latestPanesStore = usePanesStore.getState();
            if (!existingLayout && workspaceName?.trim()) {
              latestPanesStore.bindLayoutWorkspace(layoutId, workspaceName);
            }
            targetLayout = layoutId;
          }

          latestPanesStore = usePanesStore.getState();

          const parentSessionId = event.payload.parentSessionId;
          let parentTabId: string | undefined;
          let parentPaneId: string | undefined;
          if (parentSessionId) {
            const parentLocation = latestPanesStore.findTabBySessionAcrossLayouts(parentSessionId);
            if (parentLocation) {
              if (!hasExplicitLayout) {
                targetLayout = parentLocation.layoutId;
              }
              if (parentLocation.layoutId === (targetLayout ?? latestPanesStore.currentLayoutId)) {
                parentTabId = parentLocation.tab.id;
                parentPaneId = parentLocation.panel.id;
              }
            }
          }

          // Explicit layout > parent session > workspace routing; only record an
          // auto-routed target here and decide whether to switch below.
          if (!hasExplicitLayout && !parentPaneId && workspaceName?.trim()) {
            const boundLayout = resolveWorkspaceLaunchLayout(
              latestPanesStore.listLayouts(),
              latestPanesStore.currentLayoutId,
              workspaceName,
            );
            if (boundLayout) {
              targetLayout = boundLayout.id;
              autoRoutedLayout = boundLayout.id !== latestPanesStore.currentLayoutId;
            }
          }

          const resolvedCliTool = (rawCliTool || "claude") as CliTool;
          const tabOpts = {
            projectId,
            launchId: nextLaunchId(),
            projectPath,
            sessionId,
            tabId: event.payload.tabId,
            terminalPaneId: event.payload.terminalPaneId,
            resumeId: event.payload.resumeId,
            workspaceName,
            providerId,
            providerAccountId,
            modelId,
            providerSelection,
            launchProfileId,
            workspacePath,
            cliTool: resolvedCliTool,
            launchExtras: event.payload.launchCwd ? { launchCwd: event.payload.launchCwd } : undefined,
            wsl,
            ssh,
            customTitle: title,
            parentTabId,
          };

          const wantsTab = placement === "tab" || placement === "background";

          let explicitPaneId: string | undefined;
          if (targetPaneId) {
            const targetPaneLocation = latestPanesStore.findPaneAcrossLayouts(targetPaneId);
            if (targetPaneLocation) {
              targetLayout = targetPaneLocation.layoutId;
              if (targetPaneLocation.pane.type === "panel") {
                explicitPaneId = targetPaneLocation.pane.id;
              }
            }
          }

          const resolvedLayoutId = targetLayout ?? latestPanesStore.currentLayoutId;
          if (
            !silent
            && resolvedLayoutId !== latestPanesStore.currentLayoutId
            && (followAgentLaunch || hasExplicitLayout || autoRoutedLayout)
          ) {
            latestPanesStore.switchLayout(resolvedLayoutId);
            latestPanesStore = usePanesStore.getState();
          }

          const writeLayoutId =
            resolvedLayoutId === latestPanesStore.currentLayoutId ? undefined : resolvedLayoutId;

          if (!writeLayoutId && !silent) {
            const activityBar = useActivityBarStore.getState();
            if (activityBar.appViewMode !== "panes") {
              activityBar.setAppViewMode("panes");
            }
          }

          const targetLayoutEntry = latestPanesStore
            .listLayouts()
            .find((layout) => layout.id === resolvedLayoutId);
          const fallbackPaneId = targetLayoutEntry?.activePaneId ?? targetLayoutEntry?.rootPane.id;

          const place = () => {
            if (explicitPaneId || targetPaneId) {
              const paneId = explicitPaneId ?? parentPaneId ?? fallbackPaneId;
              if (paneId) latestPanesStore.addTab(paneId, tabOpts, writeLayoutId);
            } else if (parentPaneId && !wantsTab) {
              latestPanesStore.openSessionBesidePane(parentPaneId, "auto", tabOpts, writeLayoutId);
            } else {
              const basePaneId = parentPaneId ?? fallbackPaneId;
              if (basePaneId) latestPanesStore.addTab(basePaneId, tabOpts, writeLayoutId);
            }
          };
          if (silent) placeWithoutFocus(place);
          else place();
          // PTY 由后端派发时建好，不走 TerminalView 的建会话链路：落位后在这里拍运行配置快照。
          const landed = sessionId ? usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId) : null;
          if (landed) {
            acknowledge(landed.tab.id);
            void usePanesStore.getState().captureTerminalLaunchProfileSnapshot(landed.tab.id, tabOpts.terminalPaneId);
          } else if (fromDaemon) {
            await terminalService.releaseSession(sessionId);
          }

          if (writeLayoutId && !silent && targetLayoutEntry) {
            toastInfo(
              i18n.t("orchestratorLaunchedInLayout", {
                ns: "panes",
                layout: targetLayoutEntry.name,
              }),
              {
                action: {
                  label: i18n.t("orchestratorLaunchedInLayoutGoto", { ns: "panes" }),
                  onClick: () => {
                    usePanesStore.getState().switchLayout(writeLayoutId);
                    useActivityBarStore.getState().setAppViewMode("panes");
                  },
                },
              },
            );
          }

          const notice = event.payload.notice?.trim();
          if (notice) {
            toastInfo(notice);
          }
        }
      );
    register(launchListener);
    void launchListener.then(() => {
      if (!disposed) return invoke("report_orchestrator_launch");
    }).catch((error: unknown) => console.warn("[Orchestrator] Could not request pending launches", error));

    register(webview
      .listen<{ path: string }>("orchestrator-open-folder", (event) => {
        console.info(
          "[Orchestrator] Received open-folder event:",
          event.payload
        );
        useFileBrowserStore.getState().navigateTo(event.payload.path);
        const activity = useActivityBarStore.getState();
        if (activity.appViewMode !== "files") {
          activity.toggleFilesMode();
        }
      }));

    register(webview
      .listen<{
        filePath: string;
        projectPath: string;
        title: string;
        callerSessionId?: string;
      }>(
        "orchestrator-open-file",
        (event) => {
          const { filePath, projectPath, title } = event.payload;
          console.info(
            "[Orchestrator] Received open-file event:",
            event.payload
          );
          const caller = resolveCallerPlacement(event.payload.callerSessionId);
          const landedLayoutId = usePanesStore
            .getState()
            .openEditor(projectPath, filePath, title, caller?.layoutId);
          notifyOpenedInOtherLayout(landedLayoutId, title);
        }
      ));

    register(webview
      .listen<{ filePath: string }>("orchestrator-close-file", (event) => {
        console.info(
          "[Orchestrator] Received close-file event:",
          event.payload
        );
        usePanesStore.getState().closeEditorTabsByPath(event.payload.filePath);
        const store = useEditorTabsStore.getState();
        const tab = store.tabs.find(
          (t) => t.filePath === event.payload.filePath
        );
        if (tab) {
          store.closeTab(tab.id);
        }
      }));

    register(webview
      .listen<{
        requestId?: string;
        tabId: string;
        url: string;
        title?: string;
        paneId?: string;
        reuse?: boolean;
        callerSessionId?: string;
      }>("orchestrator-open-browser-tab", async (event) => {
        const panes = usePanesStore.getState();
        const { layoutId, paneId, landedLayoutId } = resolveBrowserPlacement(event.payload);
        const activity = useActivityBarStore.getState();
        if (landedLayoutId === panes.currentLayoutId && activity.appViewMode !== "panes") {
          activity.setAppViewMode("panes");
        }
        const actualTabId = usePanesStore.getState().openBrowser(
          event.payload.url,
          event.payload.title,
          event.payload.tabId,
          { paneId, reuse: event.payload.reuse !== false, layoutId },
        );
        notifyOpenedInOtherLayout(landedLayoutId, event.payload.title || event.payload.url);
        if (event.payload.requestId) {
          await invoke("respond_orchestrator_query", {
            requestId: event.payload.requestId,
            data: JSON.stringify({ tabId: actualTabId }),
          }).catch((e: unknown) =>
            console.error("[Orchestrator] respond browser tab failed:", e)
          );
        }
      }));

    register(webview
      .listen<{ tabId: string }>("orchestrator-close-browser-tab", (event) => {
        if (typeof event.payload.tabId !== "string" || !event.payload.tabId.trim()) return;
        const tabId = event.payload.tabId;
        const store = usePanesStore.getState();
        const matches = store.allPanelsAcrossLayouts().flatMap((panel) => panel.tabs)
          .filter((tab) => tab.id === tabId);
        // Snapshot forks can contain same-ID tabs of different types. The shared
        // removal path closes every copy, so never admit an ambiguous identity.
        if (!matches.length || matches.some((tab) => tab.contentType !== "browser" && tab.contentType !== "dsh")) return;
        store.removeTabsInternal([tabId], "backend-close");
      }));

    register(webview
      .listen<{ requestId: string }>(
        "orchestrator-query-open-files",
        async (event) => {
          console.info(
            "[Orchestrator] Received query-open-files event:",
            event.payload
          );
          const store = useEditorTabsStore.getState();
          const files = store.tabs.map((t) => ({
            filePath: t.filePath,
            projectPath: t.projectPath,
            title: t.title,
            dirty: t.dirty,
            pinned: t.pinned ?? false,
            active: t.id === store.activeTabId,
          }));
          files.push(...usePanesStore.getState().listEditorTabsAcrossLayouts());
          const data = JSON.stringify({ files, total: files.length });
          await invoke("respond_orchestrator_query", {
            requestId: event.payload.requestId,
            data,
          }).catch((e: unknown) =>
            console.error("[Orchestrator] respond query failed:", e)
          );
        }
      ));

    register(webview
      .listen<{ requestId: string }>(
        "orchestrator-query-panes",
        async (event) => {
          console.info(
            "[Orchestrator] Received query-panes event:",
            event.payload
          );
          const panesStore = usePanesStore.getState();
          const data = JSON.stringify(buildPanesQueryPayload({
            layouts: panesStore.listLayouts(),
            currentLayoutId: panesStore.currentLayoutId,
            liveness: useTerminalStatusStore.getState().statusMap,
          }));
          await invoke("respond_orchestrator_query", {
            requestId: event.payload.requestId,
            data,
          }).catch((e: unknown) =>
            console.error("[Orchestrator] respond query-panes failed:", e)
          );
        }
      ));

    register(listenCanvasCommands(webview));
    register(listenCloseTab(webview));
    register(listenSwitchProfile(webview));

    return () => {
      disposed = true;
      for (const unlisten of unlisteners.splice(0)) {
        unlisten();
      }
    };
  }, []);
}
