import { create } from "zustand";
import type {
  CliTool,
  LaunchAdapterOptions,
  LaunchProviderSelection,
  SshConnectionInfo,
  WslLaunchInfo,
} from "@/types";
import type { GitChangedFile } from "@/services/gitService";

export interface PendingLaunch {
  path: string;
  /** Actual launch directory, independent of workspace ownership/configuration. */
  launchCwd?: string;
  workspaceName?: string;
  providerId: string;
  providerAccountId?: string;
  modelId?: string;
  providerSelection?: LaunchProviderSelection;
  launchProfileId?: string;
  workspacePath?: string;
  cliTool?: CliTool;
  /** 续接已有的 CLI 会话（新标签页「最近会话」）；缺省 = 新开一段。 */
  resumeId?: string;
  ssh?: SshConnectionInfo;
  wsl?: WslLaunchInfo;
  machineName?: string;
  /** 显式指定落位布局；缺省时由 workspaceName 经 findLayoutForWorkspace 推导 */
  targetLayoutId?: string;
  skipMcp?: boolean;
  appendSystemPrompt?: string;
  /** 仅首启注入；重放防护见 usePanesStore.clearTabInitialPrompt */
  initialPrompt?: string;
  /** per-launch YOLO 覆盖：undefined = 跟随 launch profile */
  yolo?: boolean;
  adapterOptions?: LaunchAdapterOptions;
}

/** 启动器打开时的上下文（入口带入的预选项） */
export interface LauncherContext {
  workspaceName?: string;
  projectPath?: string;
  /** 直接预填「手动目录」（不属于任何工作空间，如远程工作空间的占位目录） */
  manualPath?: string;
  targetLayoutId?: string;
  /** 预选的 CLI（首页 Agent 行「启动」）；非法值回落到设置里的默认 CLI。 */
  cliTool?: string;
}

interface DialogState {
  // Settings
  settingsOpen: boolean;
  openSettings: () => void;
  closeSettings: () => void;

  // Journal
  journalOpen: boolean;
  journalWorkspaceName: string;
  openJournal: (workspaceName: string) => void;
  closeJournal: () => void;

  // Local History
  localHistoryOpen: boolean;
  localHistoryProjectPath: string;
  localHistoryFilePath: string;
  openLocalHistory: (projectPath: string, filePath?: string) => void;
  closeLocalHistory: () => void;

  // Git Timeline
  gitTimelineOpen: boolean;
  gitTimelineProjectPath: string;
  gitTimelineInitialFile: GitChangedFile | null;
  openGitTimeline: (projectPath: string, initialFile?: GitChangedFile) => void;
  closeGitTimeline: () => void;

  // Git Conflict Resolution
  gitConflictOpen: boolean;
  gitConflictProjectPath: string;
  gitConflictInitialFile: string | null;
  openGitConflict: (projectPath: string, initialFile?: string) => void;
  closeGitConflict: () => void;

  // Session Cleaner
  sessionCleanerOpen: boolean;
  sessionCleanerProjectPath: string;
  openSessionCleaner: (projectPath: string) => void;
  closeSessionCleaner: () => void;

  // 项目改路径后迁移历史会话
  sessionRelocationOpen: boolean;
  sessionRelocationOldPath: string;
  sessionRelocationNewPath: string;
  openSessionRelocation: (paths: { oldPath: string; newPath: string }) => void;
  closeSessionRelocation: () => void;

  // Todo
  todoOpen: boolean;
  todoScope: string;
  todoScopeRef: string;
  openTodo: (scope: string, scopeRef: string) => void;
  closeTodo: () => void;

  // Plans
  plansOpen: boolean;
  plansProjectPath: string;
  openPlans: (projectPath: string) => void;
  closePlans: () => void;

  // Self Chat
  selfChatOpen: boolean;
  openSelfChat: () => void;
  closeSelfChat: () => void;

  // AI Panel
  aiPanelOpen: boolean;
  openAiPanel: () => void;
  closeAiPanel: () => void;

  // Onboarding
  onboardingOpen: boolean;
  openOnboarding: () => void;
  closeOnboarding: () => void;

  // Workspace Environment
  workspaceEnvironmentOpen: boolean;
  workspaceEnvironmentWorkspaceId: string;
  openWorkspaceEnvironment: (workspaceId: string) => void;
  closeWorkspaceEnvironment: () => void;

  // Pending Launch（Settings → App 跨组件启动传递）
  pendingLaunch: PendingLaunch | null;
  setPendingLaunch: (launch: PendingLaunch) => void;
  clearPendingLaunch: () => void;

  // Worktree Manager（对话框由侧栏树承载，这里只放"请求打开"的意图，
  // 供命令面板/功能提示这类树外入口使用；树消费后自行清空）
  worktreeManagerRequestPath: string | null;
  requestWorktreeManager: (projectPath: string) => void;
  clearWorktreeManagerRequest: () => void;

  // 新建工作空间（对话框同样由侧栏树承载；Explorer 顶部固定入口只发意图，树消费后清空）
  newWorkspaceRequested: boolean;
  requestNewWorkspace: () => void;
  clearNewWorkspaceRequest: () => void;

  // Launcher（全局启动器弹窗）
  launcherOpen: boolean;
  launcherContext: LauncherContext | null;
  openLauncher: (ctx?: LauncherContext) => void;
  closeLauncher: () => void;

  // Tray Quit Confirm（托盘退出确认，对话框挂在 AppDialogs）
  trayQuitConfirmOpen: boolean;
  trayQuitRunningCount: number;
  openTrayQuitConfirm: (runningCount: number) => void;
  closeTrayQuitConfirm: () => void;
}

export const useDialogStore = create<DialogState>((set) => ({
  // Settings
  settingsOpen: false,
  openSettings: () => set({ settingsOpen: true }),
  closeSettings: () => set({ settingsOpen: false }),

  // Journal
  journalOpen: false,
  journalWorkspaceName: "",
  openJournal: (workspaceName) => set({ journalOpen: true, journalWorkspaceName: workspaceName }),
  closeJournal: () => set({ journalOpen: false }),

  // Local History
  localHistoryOpen: false,
  localHistoryProjectPath: "",
  localHistoryFilePath: "",
  openLocalHistory: (projectPath, filePath) =>
    set({ localHistoryOpen: true, localHistoryProjectPath: projectPath, localHistoryFilePath: filePath || "" }),
  closeLocalHistory: () => set({ localHistoryOpen: false, localHistoryFilePath: "" }),

  // Git Timeline
  gitTimelineOpen: false,
  gitTimelineProjectPath: "",
  gitTimelineInitialFile: null,
  openGitTimeline: (projectPath, initialFile) =>
    set({
      gitTimelineOpen: true,
      gitTimelineProjectPath: projectPath,
      gitTimelineInitialFile: initialFile ?? null,
    }),
  closeGitTimeline: () => set({ gitTimelineOpen: false, gitTimelineInitialFile: null }),

  // Git Conflict Resolution
  gitConflictOpen: false,
  gitConflictProjectPath: "",
  gitConflictInitialFile: null,
  openGitConflict: (projectPath, initialFile) =>
    set({
      gitConflictOpen: true,
      gitConflictProjectPath: projectPath,
      gitConflictInitialFile: initialFile ?? null,
    }),
  closeGitConflict: () =>
    set({ gitConflictOpen: false, gitConflictProjectPath: "", gitConflictInitialFile: null }),

  // Session Cleaner
  sessionCleanerOpen: false,
  sessionCleanerProjectPath: "",
  openSessionCleaner: (projectPath) => set({ sessionCleanerOpen: true, sessionCleanerProjectPath: projectPath }),
  closeSessionCleaner: () => set({ sessionCleanerOpen: false }),

  sessionRelocationOpen: false,
  sessionRelocationOldPath: "",
  sessionRelocationNewPath: "",
  openSessionRelocation: ({ oldPath, newPath }) =>
    set({ sessionRelocationOpen: true, sessionRelocationOldPath: oldPath, sessionRelocationNewPath: newPath }),
  closeSessionRelocation: () => set({ sessionRelocationOpen: false }),

  // Todo
  todoOpen: false,
  todoScope: "",
  todoScopeRef: "",
  openTodo: (scope, scopeRef) => set({ todoOpen: true, todoScope: scope, todoScopeRef: scopeRef }),
  closeTodo: () => set({ todoOpen: false }),

  // Plans
  plansOpen: false,
  plansProjectPath: "",
  openPlans: (projectPath) => set({ plansOpen: true, plansProjectPath: projectPath }),
  closePlans: () => set({ plansOpen: false }),

  // Self Chat
  selfChatOpen: false,
  openSelfChat: () => set({ selfChatOpen: true }),
  closeSelfChat: () => set({ selfChatOpen: false }),

  // AI Panel
  aiPanelOpen: false,
  openAiPanel: () => set({ aiPanelOpen: true }),
  closeAiPanel: () => set({ aiPanelOpen: false }),

  // Onboarding
  onboardingOpen: false,
  openOnboarding: () => set({ onboardingOpen: true }),
  closeOnboarding: () => set({ onboardingOpen: false }),

  // Workspace Environment
  workspaceEnvironmentOpen: false,
  workspaceEnvironmentWorkspaceId: "",
  openWorkspaceEnvironment: (workspaceId) =>
    set({
      workspaceEnvironmentOpen: true,
      workspaceEnvironmentWorkspaceId: workspaceId,
    }),
  closeWorkspaceEnvironment: () =>
    set({
      workspaceEnvironmentOpen: false,
      workspaceEnvironmentWorkspaceId: "",
    }),

  // Pending Launch
  pendingLaunch: null,
  setPendingLaunch: (launch) => set({ pendingLaunch: launch }),
  clearPendingLaunch: () => set({ pendingLaunch: null }),

  // Worktree Manager
  worktreeManagerRequestPath: null,
  requestWorktreeManager: (projectPath) => set({ worktreeManagerRequestPath: projectPath }),
  clearWorktreeManagerRequest: () => set({ worktreeManagerRequestPath: null }),

  // 新建工作空间
  newWorkspaceRequested: false,
  requestNewWorkspace: () => set({ newWorkspaceRequested: true }),
  clearNewWorkspaceRequest: () => set({ newWorkspaceRequested: false }),

  // Launcher
  launcherOpen: false,
  launcherContext: null,
  openLauncher: (ctx) => set({ launcherOpen: true, launcherContext: ctx ?? null }),
  closeLauncher: () => set({ launcherOpen: false, launcherContext: null }),

  // Tray Quit Confirm
  trayQuitConfirmOpen: false,
  trayQuitRunningCount: 0,
  openTrayQuitConfirm: (runningCount) =>
    set({ trayQuitConfirmOpen: true, trayQuitRunningCount: runningCount }),
  closeTrayQuitConfirm: () => set({ trayQuitConfirmOpen: false }),
}));
