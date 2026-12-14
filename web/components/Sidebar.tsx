import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { isTauriRuntime, waitForTauri } from "@/utils";
import { useWorkspacesStore, useProvidersStore, useSshMachinesStore } from "@/stores";
import type { ActivityView } from "@/stores/useActivityBarStore";
import { historyService } from "@/services";
import ExplorerView from "@/components/sidebar/ExplorerView";
import WorkspaceEnvironmentPanel from "@/components/sidebar/WorkspaceEnvironmentPanel";
import SessionsView from "@/components/sidebar/SessionsView";
import OrchestratorView from "@/components/sidebar/OrchestratorView";
import FileBrowserView from "@/components/sidebar/FileBrowserView";
import DevicesView from "@/components/devices/DevicesView";
import BotContactsView from "@/components/bots/BotContactsView";
import WorkbenchNeedsYouStrip from "@/components/workbench/WorkbenchNeedsYouStrip";
import { usePanelResize } from "@/hooks/usePanelResize";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import {
  clampSidebarWidth,
  MIN_SIDEBAR_WIDTH,
  MAX_SIDEBAR_WIDTH,
  loadSidebarWidth,
  saveSidebarWidth,
} from "@/lib/sidebarWidth";

async function waitForRuntimeReady(): Promise<boolean> {
  return isTauriRuntime() ? waitForTauri() : true;
}

import type { OpenTerminalOptions } from "@/types";

interface SidebarProps {
  activeView: ActivityView;
  onOpenTerminal: (opts: OpenTerminalOptions) => void;
}

export default function Sidebar({
  activeView,
  onOpenTerminal,
}: SidebarProps) {
  const { t } = useTranslation("sidebar");
  const loadWorkspaces = useWorkspacesStore((s) => s.load);
  const loadProviders = useProvidersStore((s) => s.loadProviders);
  const loadSshMachines = useSshMachinesStore((s) => s.load);

  const [sidebarWidth, setSidebarWidth] = useState(loadSidebarWidth);
  const [resizing, setResizing] = useState(false);
  const sidebarRef = useRef<HTMLDivElement>(null);
  const saveWidth = (width: number) => { const value = clampSidebarWidth(width); setSidebarWidth(value); saveSidebarWidth(value); };
  const collapse = () => useActivityBarStore.getState().setSidebarVisible(false);
  const handleResizePointerDown = usePanelResize({ element: sidebarRef, width: sidebarWidth,
    min: MIN_SIDEBAR_WIDTH, max: MAX_SIDEBAR_WIDTH, onCommit: saveWidth, onCollapse: collapse, onDragStateChange: setResizing });

  useEffect(() => {
    waitForRuntimeReady().then(async (ready) => {
      if (!ready) return;
      await loadWorkspaces();
      historyService.list(1).catch(() => {}); // warm up
      loadProviders();
      loadSshMachines().catch(() => {});
    });
  }, [loadProviders, loadSshMachines, loadWorkspaces]);

  return (
    <div
      ref={sidebarRef}
      data-material-surface=""
      className="sidebar @container/sidebar shape-surface relative z-10 flex flex-row overflow-hidden"
      style={{
        width: sidebarWidth,
        height: "100%",
        background: "var(--app-sidebar-bg)",
        borderRight: "1px solid var(--app-border)",
        WebkitAppRegion: "no-drag",
      } as React.CSSProperties}
    >
      {/* 侧边栏主体内容 */}
      <div className="flex-1 flex flex-col overflow-hidden min-w-0">
        {/* 「需要你」常驻条：不随侧栏视图切换消失（docs/118 §7.2） */}
        <WorkbenchNeedsYouStrip onOpenTerminal={onOpenTerminal} />
        {/* 视图内容 — 条件渲染 */}
        {activeView === "explorer" && (
          <ExplorerView onOpenTerminal={onOpenTerminal} />
        )}
        {activeView === "sessions" && (
          <SessionsView onOpenTerminal={onOpenTerminal} />
        )}
        {/* 通讯录：keep-alive（隐藏而不卸载）——挂着才能收到 Bot 经 IM 产生的对话事件 */}
        <div className="min-h-0 flex-1" style={activeView === "contacts" ? undefined : { display: "none" }}>
          <BotContactsView />
        </div>
        {activeView === "files" && (
          <FileBrowserView />
        )}
        {/* activeView === "process" 已禁用（macOS 卡顿排查）
        {activeView === "process" && (
          <ProcessView />
        )}
        */}
        {/* 「设备」：SSH 主机 + 其他电脑上的 CC-Panes（沿用 "ssh" 视图 id） */}
        {activeView === "ssh" && (
          <DevicesView onOpenTerminal={onOpenTerminal} />
        )}
        {activeView === "orchestration" && (
          <OrchestratorView onOpenTerminal={onOpenTerminal} />
        )}
      </div>

      <WorkspaceEnvironmentPanel />

      {/* 右边界 resize sash：绝对定位贴在边框上（.sidebar-sash），静止时不画线，只在 hover/拖拽时显示 */}
      <div
        className="splitview-sash vertical sidebar-sash"
        role="separator" aria-label={t("resizeSidebar")} aria-orientation="vertical" tabIndex={0}
        aria-valuemin={MIN_SIDEBAR_WIDTH} aria-valuemax={MAX_SIDEBAR_WIDTH} aria-valuenow={sidebarWidth}
        data-dragging={resizing ? "true" : undefined}
        style={{ touchAction: "none" }}
        onDoubleClick={collapse}
        onKeyDown={e => { if (e.key === "ArrowLeft" || e.key === "ArrowRight") { e.preventDefault(); saveWidth(sidebarWidth + (e.key === "ArrowRight" ? 10 : -10)); } }}
        onPointerDown={handleResizePointerDown}
      />
    </div>
  );
}
