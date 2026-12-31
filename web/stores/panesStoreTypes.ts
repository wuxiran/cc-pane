import type { Draft } from "immer";

import type {
  AutoSplitDirection,
  CliTool,
  LayoutEntry,
  LayoutSnapshotPayload,
  LaunchExtras,
  PaneNode,
  Panel,
  SplitDirection,
  SshConnectionInfo,
  Tab,
  TerminalPaneNode,
  TerminalRestoreBlockedReason,
  TerminalStatusInfo,
  WslLaunchInfo,
} from "@/types";
import type { LayoutPresetId } from "@/types/pane";
import type { DestroyReason } from "@/lib/tabLifecycle/destroyPipeline";
import type { TabViewState } from "@/lib/tabLifecycle/tabViewState";
import type { BrowserTabActions } from "./browserTabActions";
import type { ReviewTabActions } from "./reviewTabActions";

export interface CreateTabOptions {
  projectId: string;
  projectPath: string;
  /** One-shot identity already used when the caller created the PTY before opening the tab. */
  launchId?: string;
  sessionId?: string;
  /**
   * 调用方预分配的出生锚点（tab id + terminal-pane id）。
   *
   * 后端在创建 PTY 时就把这两个 id 写进了不可变出生凭证——前端必须原样采用，
   * 自己 `generateId` 会让凭证锚点与真实窗格对不上，该会话重启后无法自动接管
   * （凭证 `ON CONFLICT DO NOTHING`，事后补不回来）。
   */
  tabId?: string;
  terminalPaneId?: string;
  resumeId?: string;
  workspaceName?: string;
  providerId?: string;
  providerAccountId?: string;
  modelId?: string;
  providerSelection?: Tab["providerSelection"];
  launchProfileId?: string;
  /** 复制 / 撤销关闭沿用的启动运行配置快照（新启动不传，建好会话后再拍）。 */
  launchProfileSnapshot?: Tab["launchProfileSnapshot"];
  workspacePath?: string;
  workspaceSnapshotId?: string;
  cliTool?: CliTool;
  customTitle?: string;
  /** customTitle 视作用户命名（侧栏优先显示它，而不是 CLI 标题 / 首条输入）；分叉用 */
  titleRenamed?: boolean;
  ssh?: SshConnectionInfo;
  wsl?: WslLaunchInfo;
  machineName?: string;
  parentTabId?: string;
  /** Durable fork baseline and origin record, independent of runtime session IDs. */
  forkReviewId?: string;
  targetLayoutId?: string;
  launchExtras?: LaunchExtras;
}

export interface AdoptSessionMeta {
  launchCwd?: string;
  projectPath: string;
  projectId?: string;
  workspaceName?: string;
  workspacePath?: string;
  workspaceSnapshotId?: string;
  providerId?: string;
  providerAccountId?: string;
  modelId?: string;
  providerSelection?: Tab["providerSelection"];
  launchProfileId?: string;
  cliTool?: CliTool;
  resumeId?: string;
  customTitle?: string;
  ssh?: SshConnectionInfo;
  wsl?: WslLaunchInfo;
}

/** 接管落位：默认进当前布局并激活；background 时放进指定布局，不改动任何选中。 */
export interface AdoptSessionPlacement {
  background?: boolean;
  /** 仅 background 时生效；缺省或已不存在时用第一个普通布局。 */
  layoutId?: string;
}

export interface SessionAnchor {
  sessionId: string;
  layoutId?: string;
  tabId: string;
  terminalPaneId?: string;
  expectedProjectPath?: string;
}

export interface TabAcrossLayoutsLocation {
  layoutId: string;
  layoutName: string;
  tree: PaneNode;
  panel: Panel;
  tab: Tab;
}

export interface PaneAcrossLayoutsLocation {
  layoutId: string;
  tree: PaneNode;
  pane: PaneNode;
}

export type LayoutDraft = Draft<LayoutEntry>;
export type PaneNodeDraft = Draft<PaneNode>;
export type PanelDraft = Draft<Panel>;
export type TabDraft = Draft<Tab>;

export interface DraftTabAcrossLayoutsLocation {
  layoutId: string;
  layoutName: string;
  tree: PaneNodeDraft;
  panel: PanelDraft;
  tab: TabDraft;
}

export interface StarredTabShortcut {
  layoutId: string;
  layoutName: string;
  paneId: string;
  tab: Tab;
}

export interface CloseTabBySessionIdResult {
  closed: number;
}

/** removeTabsInternal 的调用方选项。 */
export interface RemoveTabsInternalOptions {
  /**
   * 已由调用方保护、不得 kill 的会话集合（snapshot-apply 差集复核用）。
   * 树操作阶段不读——只在回收管线（destroyPipeline.commitResourceDestroy）消费。
   */
  protectSessionIds?: ReadonlySet<string>;
}

export interface ClosedTabSnapshot {
  /** 关闭前的标签 id：撤销会建出新 id，标签上的定时要靠它改绑过来（docs/127）。 */
  tabId?: string;
  /** 关闭前各终端格的 id（按树的顺序）：定时可以指定某一格，重开时要对得上。 */
  terminalLeafIds?: string[];
  projectId: string;
  projectPath: string;
  title: string;
  resumeId?: string;
  workspaceName?: string;
  providerId?: string;
  providerAccountId?: string;
  modelId?: string;
  providerSelection?: Tab["providerSelection"];
  launchProfileId?: string;
  launchProfileSnapshot?: Tab["launchProfileSnapshot"];
  workspacePath?: string;
  workspaceSnapshotId?: string;
  launchClaude?: boolean;
  cliTool?: CliTool;
  ssh?: SshConnectionInfo;
  wsl?: WslLaunchInfo;
  machineName?: string;
  /**
   * 以下三个是「标签在布局里的身份」，不是创建参数（docs/78）。
   * 不存它们的话，撤销出来的标签会丢掉置顶/星标状态与父子关系——
   * 用户看到的是「恢复了，但不是原来那个」。
   */
  pinned?: boolean;
  starred?: boolean;
  parentTabId?: string;
  /** Durable fork baseline and origin record, independent of runtime session IDs. */
  forkReviewId?: string;
  /**
   * 启动附加项（yolo / skipMcp / appendSystemPrompt / adapterOptions）。
   * initialPrompt 在存快照时就已剥掉——撤销出来的会话不得重放首启 prompt。
   */
  launchExtras?: LaunchExtras;
  /**
   * 分屏结构（docs/78 批4）。只有多格 tab 才存：单格由 addTab 自然重建。
   * 存的是**已过重置清单**的树（resetTerminalTreeForRelaunch），里面绝无
   * 活会话字段——撤销恢复的是「布局与启动身份」，不是死掉的 PTY。
   */
  terminalRootPane?: TerminalPaneNode;
  /**
   * 非终端标签的撤销（docs/78）。缺省 = terminal（历史快照兼容）。
   * browser 存 URL、editor 存 filePath。
   */
  contentType?: "terminal" | "browser" | "editor";
  browserUrl?: string;
  browserManualTitle?: string;
  browserPageTitle?: string;
  browserFaviconUrl?: string;
  filePath?: string;
  /**
   * 组件级视图状态（docs/78 批4 的 onPersist）：editor 光标等。
   * 与上面的字段分工——那些是标签数据（组件没挂载也读得到），这个只活在
   * 组件实例里，由组件上报到 lib/tabLifecycle/tabViewState。
   */
  viewState?: TabViewState;
}

export interface PanesState extends BrowserTabActions, ReviewTabActions {
  rootPane: PaneNode;
  activePaneId: string;
  layouts: LayoutEntry[];
  currentLayoutId: string;
  closedTabs: ClosedTabSnapshot[];
  poppedOutTabs: Set<string>;
  allPanels: () => Panel[];
  allPanelsAcrossLayouts: () => Panel[];
  activePane: () => Panel | null;
  findPaneById: (paneId: string) => PaneNode | null;
  findPaneAcrossLayouts: (paneId: string) => PaneAcrossLayoutsLocation | null;
  findTabAcrossLayouts: (tabId: string) => TabAcrossLayoutsLocation | null;
  findTabBySessionAcrossLayouts: (sessionId: string) => TabAcrossLayoutsLocation | null;
  /** 同上，但未绑定的待恢复引用（leaf.savedSessionId）也算——接管/续接判重用。 */
  findTabReferencingSessionAcrossLayouts: (sessionId: string) => TabAcrossLayoutsLocation | null;
  createLayout: (name?: string) => string;
  renameLayout: (id: string, name: string) => void;
  deleteLayout: (id: string) => void;
  switchLayout: (id: string) => void;
  switchLayoutByIndex: (index: number) => void;
  reorderLayouts: (fromIndex: number, toIndex: number) => void;
  /** 按给定 id 序列整体改写布局顺序（布局条按显示顺序拖拽用）；必须是现有布局的一个排列，否则忽略。 */
  setLayoutOrder: (layoutIds: readonly string[]) => void;
  ensureStarredLayout: () => string;
  listLayouts: () => LayoutEntry[];
  bindLayoutWorkspace: (layoutId: string, workspaceName: string) => void;
  unbindLayoutWorkspace: (layoutId: string) => void;
  autoBindLayoutWorkspaceFromTabs: () => void;
  split: (paneId: string, direction: SplitDirection) => void;
  splitRight: (paneId: string) => void;
  splitDown: (paneId: string) => void;
  resizePanes: (paneId: string, sizes: number[]) => void;
  applyLayoutPreset: (preset: LayoutPresetId) => void;
  /**
   * 布局内临时放大（zoom，tmux 式）：非空时 SplitContainer 把不含该 pane 的支
   * 挤到 0 宽（保持挂载，终端不死）。不持久化——重开应用不恢复 zoom 态。
   */
  zoomedPaneId: string | null;
  /** 关闭窗格：走统一销毁出口（reason "close-pane"，pinned 豁免），空壳收编。 */
  closePane: (paneId: string) => void;
  /** 所有 split 节点尺寸归一为均分（递归整棵树）。 */
  equalizePaneSizes: () => void;
  /** 布局内临时放大/还原（单 pane 布局 no-op）。 */
  togglePaneZoom: (paneId: string) => void;
  /**
   * 拖拽落边分屏：把 tab 落到 targetPane 旁的新窗格。target === from 时
   * 退化为拆自己（splitAndMoveTab）；否则先 split 再 moveTab（源空壳自动收编）。
   */
  splitAndDropTab: (
    targetPaneId: string,
    fromPaneId: string,
    tabId: string,
    direction: SplitDirection,
  ) => void;
  /** layoutId 省略 = 当前布局。传入时往该布局的树里写，不切换当前布局。 */
  addTab: (paneId: string, opts: CreateTabOptions, layoutId?: string) => void;
  togglePinTab: (paneId: string, tabId: string) => void;
  toggleStarTab: (tabId: string) => void;
  starredTabs: () => StarredTabShortcut[];
  openStarredTab: (tabId: string) => boolean;
  renameTab: (paneId: string, tabId: string, newTitle: string) => void;
  reorderTabs: (paneId: string, fromIndex: number, toIndex: number) => void;
  moveTab: (fromPaneId: string, toPaneId: string, tabId: string, toIndex?: number) => void;
  moveTabToLayoutPane: (
    fromPaneId: string,
    toLayoutId: string,
    tabId: string,
    toPaneId?: string,
    toIndex?: number,
  ) => void;
  splitAndMoveTab: (paneId: string, tabId: string, direction: SplitDirection) => void;
  /** layoutId 省略 = 当前布局。传入时在该布局里分屏，不切换当前布局。 */
  openSessionBesidePane: (
    paneId: string,
    direction: AutoSplitDirection,
    opts: CreateTabOptions,
    layoutId?: string,
  ) => void;
  /**
   * 唯一逐-tab 销毁出口（docs/78）：资源回收（destroyPipeline.commitResourceDestroy）+ 树 splice + closedTabs +
   * poppedOut/fullscreen 附属清理；资源回收由 destroyPipeline.commitResourceDestroy 执行。
   * 幂等——找不到的 tabId 静默跳过。
   */
  removeTabsInternal: (
    tabIds: string[],
    reason: DestroyReason,
    opts?: RemoveTabsInternalOptions,
  ) => void;
  /** 「关一格」：关掉分屏 tab 里的一个终端 leaf（最后一格不关，调用方改走 removeTabsInternal）。 */
  removeTerminalLeafInternal: (
    tabId: string,
    terminalPaneId: string,
    reason: DestroyReason,
  ) => void;
  /**
   * 纯树操作、**零销毁语义**：只收「tab 已全部搬走」的空 pane（moveTab 系专用）。
   * 非空 pane 一律 no-op + dev 告警——这是硬守卫，防止搬空 pane 的路径
   * 沾上杀会话副作用后拖动标签误杀会话。
   */
  removeEmptyPane: (paneId: string) => void;
  selectTab: (paneId: string, tabId: string) => void;
  setActivePane: (paneId: string) => void;
  updateTabSession: (
    paneId: string,
    tabId: string,
    sessionId: string,
    terminalPaneId?: string,
  ) => void;
  /** Persist the launch identity that will be used for the next PTY creation. */
  updateTerminalLaunchId: (tabId: string, terminalPaneId: string, launchId: string) => void;
  /** 会话建好后，把后端解析出的「实际用的账号」记到 leaf 上，之后落盘 / 恢复 / 续接回到同一个账号。 */
  syncTerminalProviderAccount: (tabId: string, terminalPaneId: string, launchId: string) => void;
  /** 拍下 leaf 本次启动实际用的运行配置快照（缺省 leaf = 当前活动格；launchId 变了就丢弃）。 */
  captureTerminalLaunchProfileSnapshot: (tabId: string, terminalPaneId?: string, launchId?: string) => Promise<void>;
  /** Agent Chat 等非终端标签：记下启动时的运行配置快照。 */
  setTabLaunchProfileSnapshot: (tabId: string, snapshot: Tab["launchProfileSnapshot"]) => void;
  setTerminalLaunchError: (
    tabId: string,
    terminalPaneId: string,
    error: import("@/types").TerminalLaunchError,
  ) => void;
  retryTerminalLaunch: (tabId: string, terminalPaneId: string) => void;
  removeTerminalLaunch: (tabId: string, terminalPaneId: string) => void;
  setActiveTerminalPane: (tabId: string, terminalPaneId: string) => void;
  splitTerminalPane: (tabId: string, terminalPaneId: string, direction: SplitDirection) => void;
  resizeTerminalPanes: (tabId: string, terminalPaneId: string, sizes: number[]) => void;
  openProject: (opts: CreateTabOptions) => void;
  openProjectInPane: (paneId: string, opts: CreateTabOptions) => void;
  nextTab: (paneId: string) => void;
  prevTab: (paneId: string) => void;
  switchToTab: (paneId: string, index: number) => void;
  minimizeTab: (paneId: string, tabId: string) => void;
  restoreTab: (paneId: string, tabId: string) => void;
  /** 恢复指定快照；缺省恢复最近关闭的标签。快照已不在栈中时不动作。 */
  reopenClosedTab: (paneId: string, snapshot?: ClosedTabSnapshot) => void;
  openMemoryManager: (projectPath: string, title: string) => void;
  openWorkspaceMemoryManager: (workspaceName: string, title: string) => void;
  openFileExplorer: (projectPath: string, title: string, options?: { paneId?: string; layoutId?: string }) => void;
  /**
   * 打开编辑器标签。`layoutId` 缺省 = 当前布局；MCP 调用方所在布局由调用者传入，
   * 避免标签落进用户此刻正看着的布局。返回标签最终所在布局 id（Files 视图分支返回 null）。
   */
  openEditor: (
    projectPath: string,
    filePath: string,
    title: string,
    layoutId?: string,
    /** forcePaneTab：无视 Files 视图分支，强制落成分屏区 tab（分屏区内的新建入口用） */
    options?: { forcePaneTab?: boolean; paneId?: string },
  ) => string | null;
  closeEditorTabsByPath: (filePath: string) => void;
  listEditorTabsAcrossLayouts: () => Array<{
    filePath: string;
    projectPath: string;
    title: string;
    dirty: boolean;
    pinned: boolean;
    active: boolean;
  }>;
  setTabDirty: (paneId: string, tabId: string, dirty: boolean) => void;
  markTabPoppedOut: (tabId: string) => void;
  markTabReclaimed: (tabId: string) => void;
  isTabPoppedOut: (tabId: string) => boolean;
  updateTabAgentResumeId: (
    ptySessionId: string,
    agentResumeId: string,
    resumeIdSource?: string,
  ) => boolean;
  /**
   * 后端判定该 PTY 的启动失败（如 WSL 缺原生 CLI）：按 sessionId 找到 leaf，写入持久化的
   * `launchFailure`、把 restoreMode 置 `failed`。返回是否命中 leaf。
   */
  markTerminalLaunchFailed: (
    ptySessionId: string,
    failure: import("@/types").TerminalLaunchFailure,
  ) => boolean;
  /**
   * resume 目标已不存在（CLI 报 "No conversation found" 等）：撤掉该 PTY 所在 leaf
   * 上**仍等于** `deadResumeId` 的 resume id，下次启动/重启即干净新建，而不是每次
   * 重启都 `--resume` 同一个死 id。leaf 已换成别的 id 时不动。返回被撤销的位置
   * （旧式无分屏树的标签 terminalPaneId 为 null），未撤销返回 null。
   */
  retireDeadResumeId: (
    ptySessionId: string,
    deadResumeId: string,
  ) => { tabId: string; terminalPaneId: string | null } | null;
  setTabResumeBinding: (
    tabId: string,
    resumeId: string | undefined,
    resumeIdSource?: string,
  ) => void;
  updateTabClaudeSession: (ptySessionId: string, claudeSessionId: string) => void;
  setTabDisconnected: (
    paneId: string,
    tabId: string,
    disconnected: boolean,
    terminalPaneId?: string,
  ) => void;
  reconnectTab: (paneId: string, tabId: string, terminalPaneId?: string) => Promise<string | null>;
  closeTabBySessionId: (sessionId: string) => CloseTabBySessionIdResult;
  restoreLiveDaemonSessions: (statuses: TerminalStatusInfo[]) => number;
  exportLayoutSnapshotPayload: () => LayoutSnapshotPayload;
  applyLayoutSnapshotPayload: (payload: LayoutSnapshotPayload) => boolean;
  clearRestoring: (paneId: string, tabId: string, terminalPaneId?: string) => void;
  clearTabInitialPrompt: (tabId: string) => void;
  getRestorableTabs: () => Array<{ tab: Tab; paneId: string; layoutId: string }>;
  setBackgroundRestoreSession: (
    tabId: string,
    terminalPaneId: string,
    savedSessionId: string,
  ) => void;
  /** 收集可「重启并续接」的本机 Claude 会话（跳过星标镜像；传 tabId 只收该标签）。 */
  collectClaudeRelaunchTargets: (options?: { tabId?: string }) => TerminalRelaunchTarget[];
  /** 摘掉 leaf 的 sessionId 准备 kill，返回旧 sessionId；状态不符返回 null。 */
  beginTerminalRelaunch: (
    tabId: string,
    terminalPaneId: string,
    expectedSessionId?: string,
  ) => string | null;
  /**
   * kill 完成后提交（递增 launchAttempt 原位重开）或回滚（接回旧 sessionId）。
   * 传 launchProfileId = 改用这份运行配置重开；回滚时不生效。
   */
  finishTerminalRelaunch: (
    tabId: string,
    terminalPaneId: string,
    previousSessionId: string,
    succeeded: boolean,
    launchProfileId?: string,
  ) => void;
  /** Detach a blocked legacy-daemon session before explicitly cold-restoring it. */
  beginTerminalColdRestore: (tabId: string, terminalPaneId: string) => string | null;
  /** Commit or roll back the explicit cold restore after the old PTY kill resolves. */
  finishTerminalColdRestore: (
    tabId: string,
    terminalPaneId: string,
    previousSessionId: string,
    succeeded: boolean,
  ) => void;
  setTerminalRestoreBlocked: (
    tabId: string,
    terminalPaneId: string,
    reason: TerminalRestoreBlockedReason | undefined,
    /** 被拦下的候选会话 id，供阻断面板提供手动接管出口 */
    sessionId?: string,
  ) => void;
  setSessionLeaseReadOnly: (sessionId: string, readOnly: boolean) => void;
  canCreateTerminalSession: (
    tabId: string,
    terminalPaneId: string,
    expectedSavedSessionId?: string,
    allowLiveExpectedSession?: boolean,
  ) => boolean;
  adoptSession: (sessionId: string, meta: AdoptSessionMeta, placement?: AdoptSessionPlacement) => string | null;
  attachSessionToAnchor: (anchor: SessionAnchor) => boolean;
  collectReferencedSessionIds: () => Set<string>;
}

export type PanesDraft = Draft<PanesState>;

/** 「重启并续接」的一个目标格子。 */
export interface TerminalRelaunchTarget {
  layoutId: string;
  tabId: string;
  terminalPaneId: string;
  sessionId: string;
  resumeId?: string;
  title: string;
}
