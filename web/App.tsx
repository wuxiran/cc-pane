import { useEffect } from "react";
import { usePluginRuntime } from "@/plugins/usePluginRuntime";
import AutomationsDialog from "@/components/automations/AutomationsDialog";
import TabSchedulesDialogHost from "@/components/tabSchedules/TabSchedulesDialogHost";
import PopupTerminalWindow from "@/components/PopupTerminalWindow";
import ErrorBoundary from "@/components/ErrorBoundary";
import WebAuthGate from "@/components/WebAuthGate";
import AppShell from "@/components/layout/AppShell";
import AuxiliaryRoute from "@/components/layout/AuxiliaryRoute";
import { useKeyboardShortcuts } from "@/hooks/useKeyboardShortcuts";
import { useNavHistory } from "@/hooks/useNavHistory";
import { useTodoReminders } from "@/hooks/useTodoReminders";
import { useWorkspaceWatcher } from "@/hooks/useWorkspaceWatcher";
import { useOrchestratorListener } from "@/hooks/useOrchestratorListener";
import { useGithubMergeConfirm } from "@/hooks/useGithubMergeConfirm";
import { useAiPanelListener } from "@/hooks/useAiPanelListener";
import { useOrphanSessionReconciler } from "@/hooks/useOrphanSessionReconciler";
import { usePhoneSessionTabs } from "@/hooks/usePhoneSessionTabs";
import { useHiddenSessionReporter } from "@/hooks/useHiddenSessionReporter";
import { useTabAttentionWiring } from "@/hooks/useTabAttentionWiring";
import { useTabResourceBadgeWiring } from "@/hooks/useTabResourceBadgeWiring";
import useOrchestratorSync from "@/hooks/useOrchestratorSync";
import useLayoutSwitcherSync from "@/hooks/useLayoutSwitcherSync";
import { useLayoutScopeSync } from "@/hooks/useLayoutScopeSync";
import { useLaunchWarnings } from "@/hooks/useLaunchWarnings";
import {
  useSessionLayoutPersistence,
  useSharedLayoutSnapshotSync,
  useStartupTerminalRestoreBarrier,
} from "@/hooks/useSessionLayoutPersistence";
import { useTerminalResumeIdBridge } from "@/hooks/useTerminalSessionRestore";
import { useAppLifecycleEarly } from "@/hooks/useAppLifecycleEarly";
import { useAppLifecycleLate } from "@/hooks/useAppLifecycleLate";
import { useCCChanActions } from "@/hooks/useCCChanActions";
import { useNotifyPopupBridge } from "@/hooks/useNotifyPopupBridge";
import { useSystemAppearance } from "@/hooks/useSystemAppearance";
import { useSettingsWindowBridge } from "@/hooks/useSettingsWindowBridge";
import { useTrayActions } from "@/hooks/useTrayActions";
import { useShortcutRegistrations } from "@/hooks/useShortcutRegistrations";
import { useOpenTerminal } from "@/hooks/useOpenTerminal";
import { useWorkbenchScheduleRunner } from "@/hooks/useWorkbenchScheduleRunner";
import { useTabSchedules } from "@/hooks/useTabSchedules";
import { useQuickCommandsSync } from "@/hooks/useQuickCommandsSync";
import { useQuickTerminalSessionSync } from "@/hooks/useQuickTerminalSessionSync";
import { usePipeEventListener } from "@/hooks/usePipeEventListener";
import { useChatScreenshotAttachments } from "@/hooks/useChatScreenshotAttachments";
import LauncherDialog from "@/components/launcher/LauncherDialog";
import MacPermissionsDialog from "@/components/settings/MacPermissionsDialog";
import DshLinkDialog from "@/components/dsh/DshLinkDialog";
import WorktreeSetupDialog from "@/components/worktree/WorktreeSetupDialog";
import { useDensityStore } from "@/stores/useDensityStore";
import { startPerformanceSampling } from "@/services/performanceService";
import { startUiHeartbeat } from "@/services/uiHeartbeat";
import { loadCliInjectionProfiles } from "@/stores/useCliInjectionProfilesStore";

export default function App() {
  // CLI 注入能力描述（docs/110 单源）：每个窗口启动时拉一次，失败保持静态兜底。
  useEffect(() => {
    void loadCliInjectionProfiles();
  }, []);
  // 弹出窗口路由：mode=popup 时渲染纯终端视图（tabData 通过 IPC 获取）
  const params = new URLSearchParams(window.location.search);
  if (params.get("mode") === "popup") {
    return <PopupTerminalWindow />;
  }
  if (params.get("mode") === "layout-switcher") {
    return <ErrorBoundary><AuxiliaryRoute mode="layout-switcher" /></ErrorBoundary>;
  }
  if (params.get("mode") === "settings") {
    return <ErrorBoundary><AuxiliaryRoute mode="settings" /></ErrorBoundary>;
  }
  if (params.get("mode") === "mobile-prototype") {
    return (
      <ErrorBoundary>
        <WebAuthGate>
          <AuxiliaryRoute mode="mobile-prototype" />
        </WebAuthGate>
      </ErrorBoundary>
    );
  }

  return (
    <ErrorBoundary>
      <WebAuthGate>
        <MainApp />
      </WebAuthGate>
    </ErrorBoundary>
  );
}

function MainApp() {
  useEffect(startPerformanceSampling, []);
  useEffect(startUiHeartbeat, []);
  useSystemAppearance();
  useSettingsWindowBridge();
  useLayoutScopeSync();
  useSessionLayoutPersistence();
  useSharedLayoutSnapshotSync();
  const terminalRestoreReady = useStartupTerminalRestoreBarrier();

  // UI 密度根部同步：store 当前档写到 <html data-density>（模块加载时已应用一次，
  // 此 effect 兜底订阅后续变更，与主题 data-theme 的应用方式一致）。
  const uiDensity = useDensityStore((s) => s.density);
  useEffect(() => {
    document.documentElement.dataset.density = uiDensity;
  }, [uiDensity]);

  // 注册全局快捷键
  useKeyboardShortcuts();
  // 前进 / 后退（鼠标侧键、⌘[ / ⌘]、Alt+← / →）
  useNavHistory();
  useChatScreenshotAttachments();

  // Todo 提醒轮询
  useTodoReminders();

  // 监听外部工作空间变更（文件系统 watcher）
  useWorkspaceWatcher();

  // 监听 Orchestrator 编排事件（自我对话 Claude 启动新任务）
  useOrchestratorListener();

  // gh_pr_merge 前的用户确认（不确认就拒绝合并）
  useGithubMergeConfirm();

  // 接收 MCP 会话驱动的 AI 面板更新与关闭事件。
  useAiPanelListener();

  // 孤儿终端会话对账回收（仅桌面端；daemon TTL 兜底覆盖 app 关闭时段）
  useOrphanSessionReconciler();
  // 手机上开 / 续接的会话自动落成桌面标签
  usePhoneSessionTabs();
  useHiddenSessionReporter();
  useTabAttentionWiring();
  usePluginRuntime();
  useTabResourceBadgeWiring();

  // fix(M4) review: Orchestrator 同步提升到 App 顶层，全局只挂一次。
  useOrchestratorSync();

  // 编排通信事件全局订阅：转发给界面插件（host.layout.onPipeEvent），一次性事件不因视图切换而丢失。
  usePipeEventListener();

  // Layout switcher 浮窗与主窗布局状态同步。
  useLayoutSwitcherSync();

  // 灵动岛窗口的数据来自主窗口 store（开启时才挂订阅）。

  // 启动非致命警告（如所选启动配置因 CLI/环境不匹配被回落）toast 提示。
  useLaunchWarnings();

  // 以下生命周期 hook 的调用顺序保持原 App.tsx 中 effect 的注册顺序，勿随意调整：
  // 通知音/全局 API/terminal-exit → resumeId 桥接 → 初始化/主题/历史/Ctrl+E/popup → 快捷键注册 → 打开终端
  useAppLifecycleEarly();
  useTerminalResumeIdBridge();
  const { recentFilesOpen, closeRecentFiles } = useAppLifecycleLate();
  useShortcutRegistrations();
  useQuickCommandsSync();
  // 系统托盘事件分发（tray-action / 通知偏好变更），独立于上面的生命周期序列。
  useTrayActions();
  useCCChanActions();

  // 独立通知卡片窗口：代办查看 / 弹出终端，上报会话可见性（桌面端才有，web 下空转）。
  useNotifyPopupBridge();
  // 镜像「哪条会话住在快捷终端窗口里」（F1.4）：通知定位回退与「在主窗口打开」都靠它。
  // 独立订阅，不参与上面的生命周期顺序，放这里避免打乱那条序列。
  useQuickTerminalSessionSync();
  const handleOpenTerminal = useOpenTerminal();
  // 工作台卡片定时：后端到点后由这里发进会话 / 开新会话
  useWorkbenchScheduleRunner(handleOpenTerminal);

  // 标签定时任务：同步列表，到点把话发进对应标签
  useTabSchedules();

  if (!terminalRestoreReady) return null;

  return (
    <>
      <AppShell
        onOpenTerminal={handleOpenTerminal}
        recentFilesOpen={recentFilesOpen}
        onCloseRecentFiles={closeRecentFiles}
      />
      {/* 全局唯一启动器弹窗（产物走 pendingLaunch，由上面的 useOpenTerminal 消费） */}
      <LauncherDialog />
      <AutomationsDialog />
      <TabSchedulesDialogHost />
      {/* worktree 建好后执行 .ccpanes/worktree.json 的 setup 前的确认（docs/116） */}
      <WorktreeSetupDialog />
      {/* macOS 缺完全磁盘访问 / 辅助功能时启动弹一次（设置 → 隐私与安全 里常驻同一块） */}
      <MacPermissionsDialog />
      {/* 探测到用户自己的 DeepSeek Harness 环境且没决定过时问一次（docs/91 §12） */}
      <DshLinkDialog />
    </>
  );
}
