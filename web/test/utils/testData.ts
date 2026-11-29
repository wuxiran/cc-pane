import type {
  Project,
  Provider,
  Workspace,
  WorkspaceProject,
  AppSettings,
  Memory,
  SkillInfo,
} from "@/types";

let counter = 0;

function nextId(): string {
  counter += 1;
  return `test-${counter}`;
}

/**
 * 创建测试用 Project 数据
 */
export function createTestProject(overrides?: Partial<Project>): Project {
  const id = nextId();
  return {
    id,
    name: `project-${id}`,
    path: `/tmp/test/${id}`,
    createdAt: new Date().toISOString(),
    ...overrides,
  };
}

/**
 * 创建多个测试 Project
 */
export function createTestProjects(count: number): Project[] {
  return Array.from({ length: count }, () => createTestProject());
}

/**
 * 创建测试用 Provider 数据
 */
export function createTestProvider(overrides?: Partial<Provider>): Provider {
  const id = nextId();
  return {
    id,
    name: `provider-${id}`,
    providerType: "anthropic",
    apiKey: "test-key",
    baseUrl: null,
    region: null,
    projectId: null,
    awsProfile: null,
    configDir: null,
    isDefault: false,
    ...overrides,
  };
}

/**
 * 创建测试用 Workspace 数据
 */
export function createTestWorkspace(overrides?: Partial<Workspace>): Workspace {
  const id = nextId();
  return {
    id,
    name: `workspace-${id}`,
    createdAt: new Date().toISOString(),
    projects: [],
    defaultEnvironment: "local",
    ...overrides,
  };
}

/**
 * 创建测试用 WorkspaceProject 数据
 */
export function createTestWorkspaceProject(overrides?: Partial<WorkspaceProject>): WorkspaceProject {
  const id = nextId();
  return {
    id,
    path: `/tmp/test/${id}`,
    ...overrides,
  };
}

/**
 * 创建测试用 AppSettings 数据
 */
export function createTestSettings(overrides?: Partial<AppSettings>): AppSettings {
  return {
    settingsVersion: 1,
    proxy: {
      enabled: false,
      proxyType: "http",
      host: "",
      port: 0,
      username: null,
      password: null,
      noProxy: null,
    },
    theme: { mode: "dark", shape: "soft" },
    terminal: {
      fontSize: 15,
      fontFamily: "monospace",
      cursorStyle: "block",
      cursorBlink: false,
      scrollback: 5000,
      themeMode: "followApp",
      rendererMode: "auto",
      showContextUsage: true,
      showStatusBar: true,
      taskQueueEnabled: true,
      pathLinksEnabled: true,
      shell: null,
      disableConptySanitize: null,
      resumeIdBackfillEnabled: null,
      daemonEnabled: false,
      daemonOrphanTtlMinutes: 1440,
      daemonOrphanReaperDisabled: false,
      snapshotApplyKillEnabled: false,
      autoAdoptDaemonSessions: true,
      lowerSessionPriority: true,
      keepAwakeWhileWorking: true,
      sessionCpuWeight: null,

      splitShortcutPassthrough: false,
      inlineImagesEnabled: false,
    },
    shortcuts: { bindings: {} },
    general: {
      closeToTray: false,
      autoStart: false,
      language: "en",
      dataDir: null,
      searchScope: "Workspace",
      onboardingCompleted: false,
      defaultCliTool: "claude",
      launchFavorites: ["terminal-default", "claude-default", "codex-default"],
      hideNonFavoriteLaunchActions: false,
      disableWslUsageScan: false,
      showSystemResources: true,
      trayShowSessionStatus: true,
      trayMaxPendingEntries: 5,
      trayTooltipSummary: true,
      trayConfirmQuit: true,
    },
    localHistory: {
      enabled: true,
    },
    notification: {
      enabled: true,
      onExit: true,
      onWaitingInput: true,
      onlyWhenUnfocused: true,
    },
    update: {
      notifyEnabled: true,
      skippedVersion: null,
      lastNotifiedAt: null,
    },
    tips: {
      enabled: true,
      lastShownAt: null,
      seen: [],
      tried: [],
      dismissRun: 0,
      sessionCount: 0,
    },
    screenshot: {
      shortcut: "Ctrl+Shift+S",
      retentionDays: 7,
    },
    quickTerminal: {
      enabled: true,
      shortcut: "Ctrl+Alt+Q",
      autoHideOnBlur: true,
      heightFraction: 0.4,
    },
    voice: {
      enabled: false,
      provider: "dashscope",
      dashscopeApiKey: "",
      region: "cn",
      model: "qwen3-asr-flash",
      mimoApiKey: "",
      mimoBaseUrl: "https://api.xiaomimimo.com/v1",
      mimoModel: "mimo-v2.5",
      customApiKey: "",
      customBaseUrl: "http://127.0.0.1:8080/v1",
      customModel: "whisper-1",
      customPreferWav: false,
      localModel: "sense-voice",
      language: null,
      enableItn: false,
      maxRecordSeconds: 60,
      showFloatingButton: true,
      microphones: [],
      customWords: [],
      removeFillerWords: true,
    },
    cliLaunchers: {
      overrides: {},
    },
    layoutSwitcher: {
      windowX: null,
      windowY: null,
      pinned: false,
    },
    mainWindow: { width: null, height: null, x: null, y: null, maximized: null },
    webAccess: {
      enabled: true,
      autoOpen: false,
      port: 18080,
      allowLan: false,
      ipWhitelist: [],
      authEnabled: false,
      username: "admin",
      passwordSalt: null,
      passwordHash: null,
      lockOnIdleMinutes: 30,
      remoteReadOnly: false,
      remoteAuthenticatedWrite: false,
      allowRemoteForceAdopt: false,
    },
    orchestrator: {
      bindMode: "auto",
      allowMcpYoloProfiles: false,
      followAgentLaunch: false,
    },
    wallpaper: {
      enabled: false,
      kind: "none",
      file: null,
      fit: "cover",
      opacity: 1,
      blur: 0,
      dim: 0.35,
      terminalOpacity: 0.85,
      glassBlur: 0,
      video: {
        autoplay: true,
        playbackRate: 1,
        pauseWhenUnfocused: true,
        powerSaver: "auto",
      },
      music: {
        enabled: false,
        file: null,
        volume: 0.5,
        loopPlayback: true,
        autoplay: true,
        pauseWhenUnfocused: false,
        useVideoAudio: false,
      },
    },
    im: {
      enabled: false,
      pushWhenFocused: true,
      channels: [],
    },
    experimental: {
      dramaStudio: false,
      skillMarket: false,
      librarySpace: false,
    },
    performance: {
      buildParallelismEnabled: true,
      buildJobs: null,
      rgThreads: null,
      codexLightweightEnabled: true,
      codexLowSpecMode: false,
      heavyGateEnabled: false,
      heavyGateSlots: null,
      heavyGateTimeoutSecs: 300,
      heavyLedgerEnabled: true,
      wslQuotaEnabled: true,
      wslCpuWeight: 20,
      wslMemoryHighPercent: 0,
      jobMemoryNotifyPercent: 25,
      parkedTerminalLimit: 6,
      parkDelaySecs: 30,
    },
    privacy: {
      channelPurity: false,
      disableTelemetry: false,
      hideAccounts: false,
      redactGateway: false,
    },
    ...overrides,
  };
}

/**
 * 创建测试用 Memory 数据
 */
export function createTestMemory(overrides?: Partial<Memory>): Memory {
  const id = nextId();
  const now = new Date().toISOString();
  return {
    id,
    title: `memory-${id}`,
    content: `Test memory content ${id}`,
    scope: "global",
    category: "fact",
    importance: 3,
    workspace_name: null,
    project_path: null,
    session_id: null,
    tags: [],
    source: "user",
    created_at: now,
    updated_at: now,
    accessed_at: now,
    access_count: 0,
    user_id: null,
    sync_status: "local_only",
    sync_version: 0,
    is_deleted: false,
    ...overrides,
  };
}

/**
 * 创建测试用 SkillInfo 数据
 */
export function createTestSkill(overrides?: Partial<SkillInfo>): SkillInfo {
  const id = nextId();
  return {
    name: `skill-${id}`,
    content: `# Skill ${id}\nTest skill content`,
    filePath: `/tmp/skills/${id}.md`,
    ...overrides,
  };
}

/**
 * 重置计数器（在 beforeEach 中调用）
 */
export function resetTestDataCounter(): void {
  counter = 0;
}
