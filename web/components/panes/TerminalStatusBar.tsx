import { EyeOff, FileDiff, FolderOpen, MessageSquareText, RefreshCw, Terminal } from "lucide-react";
import { requestTerminalRepairDisplay } from "./terminalFitEvents";
import { useTranslation } from "react-i18next";
import ContextUsageIndicator from "@/components/ContextUsageIndicator";
import LaunchProfileBadge from "@/components/LaunchProfileBadge";
import StatusIndicator from "@/components/StatusIndicator";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { collectPanels } from "@/lib/paneTree";
import { isTauriRuntime } from "@/services/runtime";
import {
  useFullscreenStore,
  usePanesStore,
  useSettingsStore,
  useTerminalStatusStore,
} from "@/stores";
import type { LaunchEffort } from "@/types";
import { isTranscriptSupportedCliTool } from "@/types/agentTranscript";
import type { TerminalViewMode } from "./AgentChatView";
import LaunchEnvIndicator from "./LaunchEnvIndicator";
import MagpieRouteIndicator from "./MagpieRouteIndicator";
import ProviderAlertIndicator from "./ProviderAlertIndicator";
import RateLimitIndicator from "./RateLimitIndicator";
import RedactionIndicator from "./RedactionIndicator";
import SessionCostIndicator from "./SessionCostIndicator";
import TaskQueuePopover from "./TaskQueuePopover";

import "@/i18n/sessionReviewResources";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

interface TerminalStatusBarProps {
  terminalContext: ActiveTerminalContext;
  projectPath: string;
  /** WSL paths have no verified host-repository mapping for code review. */
  wsl?: boolean;
  effort?: LaunchEffort;
  enabled?: boolean;
  /** 所属窗格（Panel）id：用于焦点渐进展示；缺省时始终全亮（独立渲染场景） */
  paneId?: string;
  /** per-leaf Terminal|Chat 互切；未传则不渲染切换器。 */
  viewMode?: TerminalViewMode;
  onViewModeChange?: (mode: TerminalViewMode) => void;
  /** agent resume id；缺失时 Chat 按钮禁用。 */
  resumeId?: string | null;
}

function compactProjectPath(path: string): string {
  const parts = path.split(/[/\\]/).filter(Boolean);
  if (parts.length <= 2) return path;
  return `.../${parts.slice(-2).join("/")}`;
}

export default function TerminalStatusBar({
  terminalContext,
  projectPath,
  wsl = false,
  effort,
  enabled = true,
  paneId,
  viewMode = "terminal",
  onViewModeChange,
  resumeId = null,
}: TerminalStatusBarProps) {
  const { t } = useTranslation("panes");
  const { t: reviewT } = useTranslation("review");
  const openReview = () => {
    usePanesStore.getState().openReviewTab(projectPath, {
      paneId, checkpointChatId: terminalContext.sessionId ? `cli:${terminalContext.sessionId}` : undefined,
      cliSessionId: terminalContext.sessionId ?? undefined,
    });
  };
  const statusInfo = useTerminalStatusStore((state) => (
    terminalContext.sessionId
      ? state.statusMap.get(terminalContext.sessionId)
      : undefined
  ));
  const showContextUsage = useSettingsStore(
    (state) => state.settings?.terminal.showContextUsage ?? true,
  );
  const showStatusBar = useSettingsStore(
    (state) => state.settings?.terminal.showStatusBar ?? true,
  );
  const taskQueueEnabled = useSettingsStore(
    (state) => state.settings?.terminal.taskQueueEnabled ?? true,
  );
  const saveSettings = useSettingsStore((state) => state.saveSettings);

  // 焦点渐进展示：非焦点窗格整条降为 opacity 0.55，hover/聚焦由 CSS 恢复到 1——
  // 只动透明度不动高度，绝不产生布局跳动。门控与焦点环同款：多窗格才有
  // 「哪格有焦点」的歧义（collectPanels(rootPane).length > 1）；单窗格永远全亮，
  // 全屏中的那一格也永远全亮。状态条是应用 chrome，不是 xterm 内部渲染。
  const dimmedByFocus = usePanesStore((state) =>
    paneId !== undefined
      && state.activePaneId !== paneId
      && collectPanels(state.rootPane).length > 1,
  );
  const isFullscreenPane = useFullscreenStore(
    (state) => state.isFullscreen && state.fullscreenPaneId === paneId,
  );
  const dimmed = dimmedByFocus && !isFullscreenPane;

  const handleToggleStatusBar = () => {
    const current = useSettingsStore.getState().settings;
    if (!current) return;
    void saveSettings({
      ...current,
      terminal: { ...current.terminal, showStatusBar: !showStatusBar },
    });
  };

  if (!showStatusBar) {
    // 关掉时整段不渲染：没有空条占位，终端区直接吃掉这段高度。
    return null;
  }
  const cliLabel = terminalContext.cliTool && terminalContext.cliTool !== "none"
    ? terminalContext.cliTool
    : null;
  const chatSupported = isTranscriptSupportedCliTool(terminalContext.cliTool);
  const chatEnabled = Boolean(chatSupported && resumeId && resumeId !== "new" && onViewModeChange);
  const showViewToggle = Boolean(onViewModeChange && chatSupported);

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          data-testid="terminal-status-bar"
          data-pane-statusbar={dimmed ? "dimmed" : "full"}
          className="flex h-7 min-w-0 shrink-0 select-none items-center gap-2 border-t px-2 text-[length:var(--text-micro)]"
          style={{
            background: "var(--app-menubar)",
            borderColor: "var(--app-border)",
            color: "var(--app-text-secondary)",
          }}
        >
          <StatusIndicator
            status={statusInfo?.status ?? null}
            toolName={statusInfo?.currentToolName}
            oscProgress={statusInfo?.oscProgress}
            size={7}
          />
          {statusInfo?.oscProgress && statusInfo.oscProgress.state !== "indeterminate" ? (
            <span
              className="shrink-0 tabular-nums"
              style={{ color: "var(--app-text-tertiary)" }}
              data-testid="osc-progress-text"
            >
              {statusInfo.oscProgress.progress}%
            </span>
          ) : null}
          {cliLabel ? (
            <span className="shrink-0 font-medium" style={{ color: "var(--app-text-primary)" }}>
              {cliLabel}
            </span>
          ) : null}
          {terminalContext.modelId ? (
            <span className="max-w-28 shrink truncate" title={terminalContext.modelId}>
              {terminalContext.modelId}
            </span>
          ) : null}
          {effort ? (
            <span className="shrink-0" style={{ color: "var(--app-status-warning)" }}>
              {effort}
            </span>
          ) : null}
          <LaunchProfileBadge session={terminalContext} mode="terminal" className="max-w-32" />
          <LaunchEnvIndicator terminalContext={terminalContext} enabled={enabled} />
          {showContextUsage && (
            <ContextUsageIndicator terminalContext={terminalContext} enabled={enabled} />
          )}
          <ProviderAlertIndicator terminalContext={terminalContext} />
          <SessionCostIndicator terminalContext={terminalContext} enabled={enabled} />
          <RateLimitIndicator terminalContext={terminalContext} />
          {isTauriRuntime() ? (
            <RedactionIndicator terminalContext={terminalContext} enabled={enabled} />
          ) : null}
          {isTauriRuntime() ? (
            <MagpieRouteIndicator terminalContext={terminalContext} enabled={enabled} />
          ) : null}
          {taskQueueEnabled && isTauriRuntime() && terminalContext.sessionId && cliLabel ? (
            <TaskQueuePopover sessionId={terminalContext.sessionId} />
          ) : null}
          <span className="min-w-0 flex-1" />
          {terminalContext.sessionId ? <Tooltip><TooltipTrigger asChild><button type="button" aria-label={t("terminalRepairDisplay")} data-testid="terminal-repair-display" className="shrink-0 rounded p-1 hover:bg-[var(--app-hover)]" onClick={() => requestTerminalRepairDisplay(terminalContext.sessionId!)}><RefreshCw className="size-3.5" /></button></TooltipTrigger><TooltipContent>{t("terminalRepairDisplay")}</TooltipContent></Tooltip> : null}
          {!terminalContext.ssh && !wsl && <Tooltip><TooltipTrigger asChild><button type="button" aria-label={reviewT("title")} className="shrink-0 rounded p-1 hover:bg-[var(--app-hover)]" onClick={openReview}><FileDiff className="size-3.5" /></button></TooltipTrigger><TooltipContent>{reviewT("title")}</TooltipContent></Tooltip>}
          {showViewToggle ? (
            <div
              className="flex shrink-0 overflow-hidden rounded border"
              style={{ borderColor: "var(--app-border)" }}
              data-testid="terminal-view-mode-toggle"
              role="group"
              aria-label="view mode"
            >
              <button
                type="button"
                className="flex items-center gap-0.5 px-1.5 py-0.5"
                style={{
                  background: viewMode === "terminal" ? "var(--app-active-bg)" : "transparent",
                  color: viewMode === "terminal" ? "var(--app-text-primary)" : "var(--app-text-tertiary)",
                }}
                aria-pressed={viewMode === "terminal"}
                onClick={() => onViewModeChange?.("terminal")}
                data-testid="view-mode-terminal"
              >
                <Terminal className="size-3" aria-hidden="true" />
                {t("viewModeTerminal")}
              </button>
              <button
                type="button"
                className="flex items-center gap-0.5 px-1.5 py-0.5 disabled:opacity-40"
                style={{
                  background: viewMode === "chat" ? "var(--app-active-bg)" : "transparent",
                  color: viewMode === "chat" ? "var(--app-text-primary)" : "var(--app-text-tertiary)",
                }}
                aria-pressed={viewMode === "chat"}
                disabled={!chatEnabled}
                title={chatEnabled ? t("chatOpenHistory") : t("chatNoResumeId")}
                onClick={() => chatEnabled && onViewModeChange?.("chat")}
                data-testid="view-mode-chat"
              >
                <MessageSquareText className="size-3" aria-hidden="true" />
                {t("viewModeChat")}
              </button>
            </div>
          ) : null}
          <span
            className="flex min-w-0 max-w-[42%] items-center gap-1"
            title={projectPath}
          >
            <FolderOpen className="size-3 shrink-0" aria-hidden="true" />
            <span className="truncate">{compactProjectPath(projectPath)}</span>
          </span>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-44">
        {showViewToggle ? (
          <ContextMenuItem
            disabled={!chatEnabled}
            onSelect={() => chatEnabled && onViewModeChange?.("chat")}
          >
            <MessageSquareText /> {t("chatOpenHistory")}
          </ContextMenuItem>
        ) : null}
        <ContextMenuItem onSelect={handleToggleStatusBar}>
          <EyeOff /> {t("statusBarHide")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}
