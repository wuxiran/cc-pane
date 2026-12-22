// 全局 Dialog 挂载点：所有由 useDialogStore 驱动的弹窗集中在此。
import { Suspense, useEffect, useState } from "react";
import { openSettingsWindow, usesSettingsWindow } from "@/services/settingsWindowService";
import { handleErrorSilent } from "@/utils";
import { lazyWithRetry } from "@/lib/lazyRetry";
import JournalPanel from "@/components/JournalPanel";
import LocalHistoryPanel from "@/components/LocalHistoryPanel";
import ConflictResolveDialog from "@/components/git/ConflictResolveDialog";
import SessionCleanerPanel from "@/components/SessionCleanerPanel";
import SessionRelocationDialog from "@/components/sidebar/SessionRelocationDialog";
import TodoPanel from "@/components/TodoPanel";
import PlansPanel from "@/components/PlansPanel";
import SelfChatPanel from "@/components/SelfChatPanel";
import AiPanelDialog from "@/components/aipanel/AiPanelDialog";
import RecentFilesPicker from "@/components/RecentFilesPicker";
import CommandPalette from "@/components/CommandPalette";
import type { OpenTerminalOptions } from "@/types";
import ShortcutCheatsheet from "@/components/ShortcutCheatsheet";
import TerminalPathLinkDialog from "@/components/panes/TerminalPathLinkDialog";
import LeaseReclaimDialog from "@/components/panes/LeaseReclaimDialog";
import TrayQuitConfirmDialog from "@/components/tray/TrayQuitConfirmDialog";
import UsageStatsDialog from "@/components/statusbar/UsageStatsDialog";
import { useDialogStore } from "@/stores";

// 桌面设置在独立窗口里，只有 Web 壳和建窗失败时才用到，不进入口 chunk。
const SettingsPanel = lazyWithRetry(() => import("@/components/SettingsPanel"), "SettingsPanel");
const GitTimelinePanel = lazyWithRetry(() => import("@/components/GitTimelinePanel"), "GitTimelinePanel");

interface AppDialogsProps {
  recentFilesOpen: boolean;
  onCloseRecentFiles: () => void;
  onOpenTerminal?: (opts: OpenTerminalOptions) => void;
}

export default function AppDialogs({ recentFilesOpen, onCloseRecentFiles, onOpenTerminal }: AppDialogsProps) {
  const settingsOpen = useDialogStore((s) => s.settingsOpen);
  const journalOpen = useDialogStore((s) => s.journalOpen);
  const journalWorkspaceName = useDialogStore((s) => s.journalWorkspaceName);
  const localHistoryOpen = useDialogStore((s) => s.localHistoryOpen);
  const localHistoryProjectPath = useDialogStore((s) => s.localHistoryProjectPath);
  const localHistoryFilePath = useDialogStore((s) => s.localHistoryFilePath);
  const gitTimelineOpen = useDialogStore((s) => s.gitTimelineOpen);
  const gitTimelineProjectPath = useDialogStore((s) => s.gitTimelineProjectPath);
  const gitTimelineInitialFile = useDialogStore((s) => s.gitTimelineInitialFile);
  const gitConflictOpen = useDialogStore((s) => s.gitConflictOpen);
  const gitConflictProjectPath = useDialogStore((s) => s.gitConflictProjectPath);
  const gitConflictInitialFile = useDialogStore((s) => s.gitConflictInitialFile);
  const sessionCleanerOpen = useDialogStore((s) => s.sessionCleanerOpen);
  const sessionCleanerProjectPath = useDialogStore((s) => s.sessionCleanerProjectPath);
  const todoOpen = useDialogStore((s) => s.todoOpen);
  const todoScope = useDialogStore((s) => s.todoScope);
  const todoScopeRef = useDialogStore((s) => s.todoScopeRef);
  const plansOpen = useDialogStore((s) => s.plansOpen);
  const plansProjectPath = useDialogStore((s) => s.plansProjectPath);
  const selfChatOpen = useDialogStore((s) => s.selfChatOpen);

  // 桌面设置用独立窗口；建窗失败时退回弹窗，不让入口失效。
  const [settingsWindowFailed, setSettingsWindowFailed] = useState(false);
  const useWindow = usesSettingsWindow() && !settingsWindowFailed;
  useEffect(() => {
    if (!settingsOpen || !useWindow) return;
    openSettingsWindow()
      .then(() => useDialogStore.getState().closeSettings())
      .catch((error) => {
        handleErrorSilent(error, "open settings window");
        setSettingsWindowFailed(true);
      });
  }, [settingsOpen, useWindow]);

  return (
    <>
      {settingsOpen && !useWindow && (
        <Suspense fallback={null}>
      <SettingsPanel
        open
        onOpenChange={(open) => open ? useDialogStore.getState().openSettings() : useDialogStore.getState().closeSettings()}
      />
        </Suspense>
      )}
      <JournalPanel
        open={journalOpen}
        onOpenChange={(open) => open ? useDialogStore.getState().openJournal(journalWorkspaceName) : useDialogStore.getState().closeJournal()}
        workspaceName={journalWorkspaceName}
      />
      <LocalHistoryPanel
        open={localHistoryOpen}
        onOpenChange={(open) => open ? useDialogStore.getState().openLocalHistory(localHistoryProjectPath, localHistoryFilePath) : useDialogStore.getState().closeLocalHistory()}
        projectPath={localHistoryProjectPath}
        filePath={localHistoryFilePath}
        onOpenFileHistory={(filePath, worktreePath) => {
          useDialogStore.getState().openLocalHistory(worktreePath || localHistoryProjectPath, filePath);
        }}
      />
      {gitTimelineOpen && (
        <Suspense fallback={null}>
          <GitTimelinePanel
            open
            onOpenChange={(open) => open
              ? useDialogStore.getState().openGitTimeline(gitTimelineProjectPath, gitTimelineInitialFile ?? undefined)
              : useDialogStore.getState().closeGitTimeline()}
            projectPath={gitTimelineProjectPath}
            initialFile={gitTimelineInitialFile}
          />
        </Suspense>
      )}
      <ConflictResolveDialog
        open={gitConflictOpen}
        onOpenChange={(open) => open
          ? useDialogStore.getState().openGitConflict(gitConflictProjectPath, gitConflictInitialFile ?? undefined)
          : useDialogStore.getState().closeGitConflict()}
        projectPath={gitConflictProjectPath}
        initialFile={gitConflictInitialFile}
      />
      <SessionCleanerPanel
        open={sessionCleanerOpen}
        onOpenChange={(open) => open ? useDialogStore.getState().openSessionCleaner(sessionCleanerProjectPath) : useDialogStore.getState().closeSessionCleaner()}
        projectPath={sessionCleanerProjectPath}
      />
      <SessionRelocationDialog />
      <TodoPanel
        open={todoOpen}
        onOpenChange={(open) => open ? useDialogStore.getState().openTodo(todoScope, todoScopeRef) : useDialogStore.getState().closeTodo()}
        scope={todoScope}
        scopeRef={todoScopeRef}
      />
      <PlansPanel
        open={plansOpen}
        onOpenChange={(open) => open ? useDialogStore.getState().openPlans(plansProjectPath) : useDialogStore.getState().closePlans()}
        projectPath={plansProjectPath}
      />
      <SelfChatPanel
        open={selfChatOpen}
        onOpenChange={(open) => open ? useDialogStore.getState().openSelfChat() : useDialogStore.getState().closeSelfChat()}
      />
      <AiPanelDialog />
      <TerminalPathLinkDialog />
      {/* 终端「抢回写权限」确认（标签右键 / 终端区右键 / 只读横幅按钮触发） */}
      <LeaseReclaimDialog />
      {/* 托盘退出确认（tray-action/confirm-quit 触发，确认后回调 Rust 退出） */}
      <TrayQuitConfirmDialog />
      {/* 详细使用统计（状态栏用量预览「更多」） */}
      <UsageStatsDialog />

      {/* 最近文件选择器（Ctrl+E） */}
      <RecentFilesPicker open={recentFilesOpen} onClose={onCloseRecentFiles} />

      {/* 命令面板（Ctrl+K，终端聚焦时放行给终端） */}
      <CommandPalette onOpenTerminal={onOpenTerminal} />

      {/* 快捷键速查表（Ctrl+/，从命令注册中心生成） */}
      <ShortcutCheatsheet />
    </>
  );
}
