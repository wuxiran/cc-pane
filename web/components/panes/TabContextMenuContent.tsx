import "@/i18n/tabContextMenuResources";
import { Suspense, useState } from "react";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { terminalForkSource } from "@/services/chatForkService";
// tab 右键菜单：从 TabBar 拆出（行数棘轮约束）。
// 新增「恢复已关闭标签」入口直接读 usePanesStore（与 TabQuickCommandsMenu 直读 store 同形态），
// 避免 Panel → TabBar → 此处的三层 props 透传。
import {
  Columns2,
  Copy,
  CopyPlus,
  GitFork,
  FileDiff,
  LockKeyholeOpen,
  ExternalLink,
  FolderTree,
  Maximize2,
  Minimize2,
  MoreHorizontal,
  PanelBottom,
  PanelRight,
  Pencil,
  Pin,
  RotateCw,
  Send,
  Settings2,
  ShieldCheck,
  Star,
} from "lucide-react";
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import type { Tab } from "@/types";
import type { TFunction } from "i18next";
import CommandMenuItem from "@/components/commands/CommandMenuItem";
import RestoreClosedTabsMenu from "./RestoreClosedTabsMenu";
import SwitchLaunchProfileMenu from "./SwitchLaunchProfileMenu";
import TabQuickCommandsMenu from "./TabQuickCommandsMenu";
import { handleError } from "@/utils/errorHandler";
import CodexMenuItems from "@/components/agentchat/CodexMenuItems";
import TabScheduleMenuItem from "@/components/tabSchedules/TabScheduleMenuItem";
import CompletionMenuItem from "./CompletionMenuItem";
import { useTabPurityProvider } from "./tabPurity";
import { findLeaseReadOnlySessionId, requestLeaseReclaim } from "@/hooks/leaseReclaim";
import { useTerminalStatusStore } from "@/stores/useTerminalStatusStore";

const TerminalForkDialog = lazyWithRetry(() => import("@/components/chatfork/TerminalForkDialog"), "TerminalForkDialog");
const ForkReviewDialog = lazyWithRetry(() => import("@/components/chatfork/ForkReviewDialog"), "ForkReviewDialog");
const WorkbenchTabMenuItems = lazyWithRetry(() => import("./WorkbenchTabMenuItems"), "WorkbenchTabMenuItems");
const CodexHandoffDialog = lazyWithRetry(() => import("@/components/agentchat/CodexHandoffDialog"), "CodexHandoffDialog");
const PurityDialog = lazyWithRetry(() => import("@/components/providers/PurityDialog"), "PurityDialog");


export interface PaneMoveTarget {
  id: string;
  label: string;
}

export interface LayoutMoveTarget {
  id: string;
  label: string;
  panes: PaneMoveTarget[];
}

export interface TabContextMenuProps {
  tab: Tab;
  index: number;
  paneId: string;
  tabs: Tab[];
  /** 触发右键菜单的标签节点。 */
  children: React.ReactNode;
  startRename: (tab: Tab) => void;
  onClose: (tabId: string) => void;
  onTogglePin: (tabId: string) => void;
  onToggleStar: (tabId: string) => void;
  onSplitAndMoveRight: (tabId: string) => void;
  onSplitAndMoveDown: (tabId: string) => void;
  moveTargets: PaneMoveTarget[];
  onMoveTabToPane: (tabId: string, targetPaneId: string) => void;
  layoutMoveTargets: LayoutMoveTarget[];
  onMoveTabToLayoutPane: (tabId: string, targetLayoutId: string, targetPaneId: string) => void;
  onSplitTerminalRight: (tabId: string) => void;
  onSplitTerminalDown: (tabId: string) => void;
  onCloseTerminalPane: (tabId: string) => void;
  onCloseTabsToLeft: (tabId: string) => void;
  onCloseTabsToRight: (tabId: string) => void;
  onCloseOtherTabs: (tabId: string) => void;
  onRevealInExplorer?: (tab: Tab) => void;
  onPopOutTab?: (tabId: string) => void;
  onEditWorkspaceEnvironment?: (tab: Tab) => void;
  canEditWorkspaceEnvironment?: (tab: Tab) => boolean;
  onCloneTab?: (tab: Tab) => void;
  onToggleFullscreen?: (tabId: string) => void;
  isPaneFullscreen?: boolean;
  t: TFunction<"panes">;
}

export default function TabContextMenuContent({
  tab,
  index,
  paneId,
  tabs,
  startRename,
  onClose,
  onTogglePin,
  onToggleStar,
  onSplitAndMoveRight,
  onSplitAndMoveDown,
  moveTargets,
  onMoveTabToPane,
  layoutMoveTargets,
  onMoveTabToLayoutPane,
  onSplitTerminalRight,
  onSplitTerminalDown,
  onCloseTerminalPane,
  onCloseTabsToLeft,
  onCloseTabsToRight,
  onCloseOtherTabs,
  onRevealInExplorer,
  onPopOutTab,
  onEditWorkspaceEnvironment,
  canEditWorkspaceEnvironment,
  onCloneTab,
  onToggleFullscreen,
  isPaneFullscreen,
  t,
  menuOpen,
}: TabContextMenuProps & { menuOpen: boolean }) {
  const [forkOpen, setForkOpen] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [handoffCwd, setHandoffCwd] = useState<string | null>(null);
  const [purityOpen, setPurityOpen] = useState(false);
  const purityProvider = useTabPurityProvider(tab);
  const forkSource = terminalForkSource(tab);
  const leaseReadOnlySessionId = findLeaseReadOnlySessionId(tab);
  // 这一轮以 API 错误结束的会话：「重启会话」提到顶层（平时收在「更多 → 重启并续接」里）。
  const sessionErrored = useTerminalStatusStore(
    (state) => (tab.sessionId ? state.statusMap.get(tab.sessionId)?.status === "error" : false),
  );
  const terminalLeafCount =
    tab.contentType === "terminal" && tab.terminalRootPane
      ? countTerminalLeaves(tab.terminalRootPane)
      : 0;

  return (
    <>
    {handoffCwd && <Suspense fallback={null}><CodexHandoffDialog cwd={handoffCwd} chatId={tab.contentType === "agent-chat" ? tab.id : undefined} onClose={() => setHandoffCwd(null)} /></Suspense>}
    {forkOpen && <Suspense fallback={null}><TerminalForkDialog open={forkOpen} onOpenChange={setForkOpen} tabId={tab.id} /></Suspense>}
    {purityOpen && purityProvider && <Suspense fallback={null}><PurityDialog provider={purityProvider} accountId={tab.providerAccountId} onClose={() => setPurityOpen(false)} /></Suspense>}
    {reviewOpen && <Suspense fallback={null}><ForkReviewDialog open={reviewOpen} onOpenChange={setReviewOpen} forkReviewId={tab.forkReviewId} cwd={tab.projectPath} sourceSessionId={forkSource?.resumeId} /></Suspense>}
      <ContextMenuContent className="w-56 rounded-2xl p-1.5">
        {/* 写租约被另一个实例持有时置顶：这是用户右键这个标签最可能想做的事 */}
        {leaseReadOnlySessionId && (
          <>
            <ContextMenuItem data-testid="tab-menu-reclaim-lease" onSelect={() => requestLeaseReclaim(leaseReadOnlySessionId)}>
              <LockKeyholeOpen /> {t("leaseReclaim.action")}
            </ContextMenuItem>
            <ContextMenuSeparator />
          </>
        )}
        {/* 顶层只留最常用的几项，其余按「拆分 / 移动到 / 更多」收进子菜单。
            原来所有动作平铺在一层（终端标签 20 多项），找一个要从头扫到尾。 */}
        <ContextMenuItem onClick={() => startRename(tab)}>
          <Pencil /> {t("renameTab")}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => onTogglePin(tab.id)}>
          <Pin /> {tab.pinned ? t("unpinTab") : t("pinTab")}
        </ContextMenuItem>
        <CompletionMenuItem tabId={tab.id} />
        {forkSource && !forkSource.ssh && (
          <ContextMenuItem onClick={() => setForkOpen(true)}><GitFork /> {t("forkChat")}</ContextMenuItem>
        )}
        {sessionErrored && forkSource?.cliTool === "claude" && forkSource.resumeId && !forkSource.ssh && !forkSource.wsl && tab.sessionId && (
          <ContextMenuItem
            data-testid="tab-menu-restart-session"
            onClick={() => { void import("@/hooks/relaunchClaudeTerminals").then((m) => m.confirmAndRestartClaudeSession(tab.id, tab.sessionId)).catch((error) => handleError(error, "restart session")); }}
          >
            <RotateCw /> {t("restartSession")}
          </ContextMenuItem>
        )}
        {menuOpen && forkSource?.cliTool === "claude" && forkSource.resumeId && !forkSource.ssh && !forkSource.wsl && tab.sessionId && (
          <SwitchLaunchProfileMenu tab={tab} />
        )}
        <TabScheduleMenuItem tab={tab} />
        {purityProvider && (
          <ContextMenuItem onClick={() => setPurityOpen(true)}><ShieldCheck /> {t("checkChannelPurity")}</ContextMenuItem>
        )}
        {/* 文件标签最常用的两个动作留在顶层：复制路径、在文件树里定位。 */}
        {tab.contentType === "editor" && tab.filePath && (
          <ContextMenuItem onClick={() => { void Promise.resolve().then(() => navigator.clipboard.writeText(tab.filePath!)).catch((error) => handleError(error, "copy file path")); }}>
            <Copy /> {t("copyFilePath")}
          </ContextMenuItem>
        )}
        {/* CCP ID = tabId，message_tab 的稳定地址；与 F1 同一命令（菜单项自动显示当前键位）。 */}
        <CommandMenuItem commandId="copy-ccp-id" ctx={{ paneId, tabId: tab.id }} />

        {tab.contentType === "editor" && tab.filePath && onRevealInExplorer && (
          <ContextMenuItem onClick={() => onRevealInExplorer(tab)}>
            <FolderTree /> {t("revealInExplorer")}
          </ContextMenuItem>
        )}
        <ContextMenuSeparator />

        <ContextMenuSub>
          <ContextMenuSubTrigger><Columns2 /> {t("tabMenuSplit")}</ContextMenuSubTrigger>
          <ContextMenuSubContent className="w-56">
            {/* 窗格级分屏走命令注册中心：菜单项自动显示当前键位，键位改绑后同步变。
                文案保留「面板 · 拆分到右/下」，与终端格子分屏（splitRight/splitDown）区分。 */}
            <CommandMenuItem commandId="split-right" ctx={{ paneId }} label={t("splitPanelRight")} />
            <CommandMenuItem commandId="split-down" ctx={{ paneId }} label={t("splitPanelDown")} />
            {tabs.length > 1 && (
              <>
                <ContextMenuItem onClick={() => onSplitAndMoveRight(tab.id)}>
                  <PanelRight /> {t("splitAndMoveRight")}
                </ContextMenuItem>
                <ContextMenuItem onClick={() => onSplitAndMoveDown(tab.id)}>
                  <PanelBottom /> {t("splitAndMoveDown")}
                </ContextMenuItem>
              </>
            )}
            {tab.contentType === "terminal" && (
              <>
                <ContextMenuSeparator />
                <ContextMenuItem onSelect={() => onSplitTerminalRight(tab.id)}>
                  <PanelRight /> {t("splitRight")}
                </ContextMenuItem>
                <ContextMenuItem onSelect={() => onSplitTerminalDown(tab.id)}>
                  <PanelBottom /> {t("splitDown")}
                </ContextMenuItem>
                <ContextMenuItem inset disabled={terminalLeafCount <= 1} onSelect={() => onCloseTerminalPane(tab.id)}>
                  {t("closeTerminalPane")}
                </ContextMenuItem>
              </>
            )}
          </ContextMenuSubContent>
        </ContextMenuSub>

        <ContextMenuSub>
          <ContextMenuSubTrigger><Send /> {t("tabMenuMoveTo")}</ContextMenuSubTrigger>
          <ContextMenuSubContent className="w-56">
            {menuOpen && <Suspense fallback={null}><WorkbenchTabMenuItems tab={tab} paneId={paneId} section="move" /></Suspense>}
            {moveTargets.length > 0 && (
              <ContextMenuSub>
                <ContextMenuSubTrigger>{t("sendToPane")}</ContextMenuSubTrigger>
                <ContextMenuSubContent>
                  {moveTargets.map((target) => (
                    <ContextMenuItem key={target.id} onClick={() => onMoveTabToPane(tab.id, target.id)}>
                      {target.label}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
            )}
            {layoutMoveTargets.length > 0 && (
              <ContextMenuSub>
                <ContextMenuSubTrigger>{t("sendToLayout")}</ContextMenuSubTrigger>
                <ContextMenuSubContent className="w-56">
                  {layoutMoveTargets.map((layout) => {
                    if (layout.panes.length === 1) {
                      const targetPane = layout.panes[0];
                      return (
                        <ContextMenuItem key={layout.id} onClick={() => onMoveTabToLayoutPane(tab.id, layout.id, targetPane.id)}>
                          {layout.label}
                        </ContextMenuItem>
                      );
                    }
                    return (
                      <ContextMenuSub key={layout.id}>
                        <ContextMenuSubTrigger>{layout.label}</ContextMenuSubTrigger>
                        <ContextMenuSubContent className="w-56">
                          {layout.panes.map((targetPane) => (
                            <ContextMenuItem key={targetPane.id} onClick={() => onMoveTabToLayoutPane(tab.id, layout.id, targetPane.id)}>
                              {targetPane.label}
                            </ContextMenuItem>
                          ))}
                        </ContextMenuSubContent>
                      </ContextMenuSub>
                    );
                  })}
                </ContextMenuSubContent>
              </ContextMenuSub>
            )}
            {tab.contentType === "terminal" && tab.sessionId && onPopOutTab && (
              <ContextMenuItem onClick={() => onPopOutTab(tab.id)}>
                <ExternalLink /> {t("popOutWindow")}
              </ContextMenuItem>
            )}
          </ContextMenuSubContent>
        </ContextMenuSub>

        <ContextMenuSub>
          <ContextMenuSubTrigger><MoreHorizontal /> {t("tabMenuMore")}</ContextMenuSubTrigger>
          <ContextMenuSubContent className="w-56">
            {menuOpen && <Suspense fallback={null}><WorkbenchTabMenuItems tab={tab} paneId={paneId} section="browser" /></Suspense>}
            <ContextMenuItem onClick={() => onToggleStar(tab.id)}>
              <Star /> {tab.starred ? t("unstarTab") : t("starTab")}
            </ContextMenuItem>
            {onToggleFullscreen && (
              <ContextMenuItem onClick={() => onToggleFullscreen(tab.id)}>
                {isPaneFullscreen ? <Minimize2 /> : <Maximize2 />}{" "}
                {isPaneFullscreen ? t("exitFullscreenTab") : t("enterFullscreenTab")}
              </ContextMenuItem>
            )}
            {tab.contentType === "terminal" && tab.projectPath && onCloneTab && (
              <ContextMenuItem onClick={() => onCloneTab(tab)}>
                <CopyPlus /> {t("cloneTerminal")}
              </ContextMenuItem>
            )}
            {/* 切换 Claude 账号后，原位重开本标签内的本机 Claude 会话并续接原对话。 */}
            {forkSource?.cliTool === "claude" && !forkSource.ssh && !forkSource.wsl && tab.sessionId && (
              <ContextMenuItem onClick={() => { void import("@/hooks/relaunchClaudeTerminals").then((m) => m.confirmAndRelaunchClaudeTerminals({ tabId: tab.id })).catch((error) => handleError(error, "relaunch claude tab")); }}>
                <RotateCw /> {t("relaunchClaudeTab")}
              </ContextMenuItem>
            )}
            {(tab.forkReviewId || (forkSource && !forkSource.ssh && !forkSource.wsl)) && <ContextMenuItem onClick={() => setReviewOpen(true)}><FileDiff /> {t("forkReviewTitle", { defaultValue: "Compare fork results" })}</ContextMenuItem>}
            {menuOpen && <CodexMenuItems tab={tab} onHandoff={setHandoffCwd} />}
            {onEditWorkspaceEnvironment && canEditWorkspaceEnvironment?.(tab) ? (
              <ContextMenuItem onClick={() => onEditWorkspaceEnvironment(tab)}>
                <Settings2 /> {t("editWorkspaceEnvironment")}
              </ContextMenuItem>
            ) : null}
            <TabQuickCommandsMenu tab={tab} paneId={paneId} />
          </ContextMenuSubContent>
        </ContextMenuSub>

        <ContextMenuSeparator />
        {tabs.length > 1 && (
          <ContextMenuSub>
            <ContextMenuSubTrigger inset>{t("tabMenuCloseOthers")}</ContextMenuSubTrigger>
            <ContextMenuSubContent className="w-48">
              <ContextMenuItem
                disabled={tabs.slice(0, index).filter((t) => !t.pinned).length === 0}
                onClick={() => onCloseTabsToLeft(tab.id)}
              >
                {t("closeTabsToLeft")}
              </ContextMenuItem>
              <ContextMenuItem
                disabled={tabs.slice(index + 1).filter((t) => !t.pinned).length === 0}
                onClick={() => onCloseTabsToRight(tab.id)}
              >
                {t("closeTabsToRight")}
              </ContextMenuItem>
              <ContextMenuItem
                disabled={tabs.filter((_, i) => i !== index && !tabs[i].pinned).length === 0}
                onClick={() => onCloseOtherTabs(tab.id)}
              >
                {t("closeOtherTabs")}
              </ContextMenuItem>
            </ContextMenuSubContent>
          </ContextMenuSub>
        )}
        {!tab.pinned && (
          <ContextMenuItem variant="destructive" inset onClick={() => onClose(tab.id)}>
            {t("closeTab")}
          </ContextMenuItem>
        )}
        {/* 撤销误关：恢复到本窗格（快照带 resumeId，可 resume 回原对话） */}
        <RestoreClosedTabsMenu paneId={paneId} />
      </ContextMenuContent>
    </>
  );
}

function countTerminalLeaves(node: NonNullable<Tab["terminalRootPane"]>): number {
  if (node.type === "leaf") return 1;
  return node.children.reduce((total, child) => total + countTerminalLeaves(child), 0);
}
