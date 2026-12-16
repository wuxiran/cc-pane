// 应用外壳：五区骨架 TitleBar → ActivityBar | Sidebar | Main → StatusBar。
// 区域用明度分层划分（深色：主区最暗、外壳略浮，浮起面最亮；亮色：外壳灰、主区白），
// 各区组件自绘背景但统一取对应 --app-* token；分区容器与边框归本壳所有。
import { AppToaster } from "@/components/ui/toast";
import { TOASTER_OFFSET_MAIN } from "@/lib/feedback";
import { TooltipProvider } from "@/components/ui/tooltip";
import TitleBar from "@/components/TitleBar";
import ActivityBar from "@/components/ActivityBar";
import StatusBar from "@/components/StatusBar";
import BorderlessFloatingButton from "@/components/BorderlessFloatingButton";
import ImportConfirmDialog from "@/components/resources/ImportConfirmDialog";
import OnboardingGuide from "@/components/OnboardingGuide";
import MainViewSwitcher from "@/components/layout/MainViewSwitcher";
import AppDialogs from "@/components/layout/AppDialogs";
import ResponsiveRightDock from "@/components/layout/ResponsiveRightDock";
import OrchestratorAlertBanner from "@/components/OrchestratorAlertBanner";
import StorageFallbackBanner from "@/components/StorageFallbackBanner";
import NotificationCenter from "@/components/notifications/NotificationCenter";
import UpdateDialog from "@/components/update/UpdateDialog";
import FeatureTips from "@/components/tips/FeatureTips";
import PluginSlot from "@/plugins/PluginSlot";
import { useWorkspacesStore } from "@/stores";
import { useFollowActiveTerminalContext } from "@/hooks/useFollowActiveTerminalContext";
import { useSuppressChromeContextMenu } from "@/hooks/useSuppressChromeContextMenu";
import type { OpenTerminalOptions } from "@/types";

interface AppShellProps {
  onOpenTerminal: (opts: OpenTerminalOptions) => void;
  recentFilesOpen: boolean;
  onCloseRecentFiles: () => void;
}

export default function AppShell({ onOpenTerminal, recentFilesOpen, onCloseRecentFiles }: AppShellProps) {
  const selectedWorkspace = useWorkspacesStore((s) => s.selectedWorkspace);
  useFollowActiveTerminalContext();
  // chrome 区域不弹 WebView 原生右键菜单；终端/输入框/前端自处理的右键放行
  useSuppressChromeContextMenu();


  return (
    <TooltipProvider delayDuration={300}>
      <div
        className="app h-full flex flex-col relative z-[1]"
        data-shape-surface="app-shell"
      >
        {/* 全局 toast：底部居中， 避开右下通知中心栈，offset 抬到 StatusBar（28px）上方 */}
        <AppToaster offset={TOASTER_OFFSET_MAIN.bottom} />
        {/* MCP 编排器故障走右下通知中心，此组件只负责发通知、不占通栏。 */}
        <OrchestratorAlertBanner />

        {/* 统一通知中心固定在右下角（update 卡 + 通知栈 + 历史面板），与 bottom-center 的全局 toast 不重叠。 */}
        <NotificationCenter onOpenTerminal={onOpenTerminal} />
        <FeatureTips />

        <div className="shrink-0">
          <TitleBar
            workspaceName={selectedWorkspace()?.alias || selectedWorkspace()?.name}
          />
        </div>
        {/* 主库/记忆库退回内存库：常驻告警，确认前不消失（退出即丢数据）。 */}
        <StorageFallbackBanner />
        {/* 主区域：ActivityBar | Sidebar/Todo | 主内容区 */}
        <div className="min-w-0 flex-1 flex overflow-hidden relative z-[1]">
          <div className="h-full shrink-0">
            <ActivityBar />
          </div>
          <div className="min-h-0 min-w-0 flex-1 flex">
            <MainViewSwitcher onOpenTerminal={onOpenTerminal} />
          </div>
          <div className="h-full shrink-0">
            <ResponsiveRightDock onOpenTerminal={onOpenTerminal} />
          </div>
        </div>
        <div className="shrink-0">
          <StatusBar />
        </div>

        {/* 无边框浮动按钮组（窗口置顶 + 退出无边框） */}
        <BorderlessFloatingButton />

        {/* 一键导入确认弹窗（deep-link ccpanes://…） */}
        <ImportConfirmDialog onOpenTerminal={onOpenTerminal} />

        {/* 应用内更新弹框（状态栏 / 首页 / 关于页 / 托盘的更新入口都汇流到这里） */}
        <UpdateDialog />

        {/* Dialog 组件 */}
        <AppDialogs recentFilesOpen={recentFilesOpen} onCloseRecentFiles={onCloseRecentFiles} onOpenTerminal={onOpenTerminal} />

        {/* 界面插件的全窗口浮层（docs/101） */}
        <PluginSlot name="app.overlay" />

        {/* 新手引导 */}
        <OnboardingGuide onOpenTerminal={onOpenTerminal} />
      </div>
    </TooltipProvider>
  );
}
