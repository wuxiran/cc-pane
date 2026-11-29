import { create } from "zustand";
import { settingsService } from "@/services";
import { broadcastSettingsChanged } from "@/services/settingsWindowService";
import type { AppSettings } from "@/types";
import { DEFAULT_PERFORMANCE_SETTINGS } from "@/types/performanceSettings";
import { DEFAULT_PRIVACY_SETTINGS } from "@/types/settings";
import { handleErrorSilent } from "@/utils";
import { getDefaultSidebarFavoriteLaunchActionIds } from "@/components/sidebar/launchMenu";
import { DEFAULT_CCCHAN_SETTINGS } from "./useCCChanStore";
import type { CCChanSettings } from "@/ccchan/types";
import type { CliLauncherSettings, ExperimentalSettings, ImSettings, LayoutSwitcherSettings, OrchestratorSettings, WallpaperSettings, WebAccessSettings } from "@/types";
import { canonicalThemeShape, DEFAULT_THEME_SHAPE } from "@/theme/themeShapes";
import { registerExperimentalGate } from "@/lib/experimentalGate";
import { stripRetiredShortcutBindings } from "./retiredShortcuts";

const defaultCloseToTray = () => {
  if (typeof navigator === "undefined") {
    return true;
  }
  return !/Linux/i.test(navigator.userAgent);
};

/** 托盘待处理列表条数域：与设置页 Select 的 1-10 选项同口径。 */
// 供 settingsDraft 等与其它默认值同一出处取用（真源在 types/performanceSettings.ts）。
export { DEFAULT_PERFORMANCE_SETTINGS };
export const TRAY_MAX_PENDING_ENTRIES_MIN = 1;
export const TRAY_MAX_PENDING_ENTRIES_MAX = 10;
export const TRAY_MAX_PENDING_ENTRIES_DEFAULT = 5;

export function normalizeTrayMaxPendingEntries(value?: number | null): number {
  if (!Number.isFinite(value)) return TRAY_MAX_PENDING_ENTRIES_DEFAULT;
  return Math.min(
    TRAY_MAX_PENDING_ENTRIES_MAX,
    Math.max(TRAY_MAX_PENDING_ENTRIES_MIN, Math.round(value as number)),
  );
}

interface SettingsState {
  settings: AppSettings | null;
  loading: boolean;
  loadSettings: () => Promise<void>;
  saveSettings: (newSettings: AppSettings) => Promise<void>;
  /**
   * 终端字号的高频入口（Ctrl+滚轮缩放）。
   * 立刻更新内存态让终端跟手，落盘防抖——滚轮一次能触发几十个事件，
   * 每个都走 saveSettings 会把 IPC 和磁盘打满。
   */
  setTerminalFontSize: (size: number) => void;
  getDefaults: () => AppSettings;
}

export const TERMINAL_FONT_SIZE_MIN = 10;
export const TERMINAL_FONT_SIZE_MAX = 32;
export const TERMINAL_FONT_SIZE_DEFAULT = 15;

export function normalizeTerminalFontSize(size?: number | null): number {
  if (!Number.isFinite(size)) return TERMINAL_FONT_SIZE_DEFAULT;
  return Math.min(
    TERMINAL_FONT_SIZE_MAX,
    Math.max(TERMINAL_FONT_SIZE_MIN, Math.round(size as number)),
  );
}

export {
  TERMINAL_SCROLLBACK_MIN,
  TERMINAL_SCROLLBACK_MAX,
  TERMINAL_SCROLLBACK_DEFAULT,
  normalizeTerminalScrollback,
} from "@/lib/terminalScrollback";
import { TERMINAL_SCROLLBACK_DEFAULT } from "@/lib/terminalScrollback";

const FONT_SIZE_PERSIST_DEBOUNCE_MS = 400;
let fontSizePersistTimer: ReturnType<typeof setTimeout> | null = null;

type AppSettingsWithCCChan = AppSettings & { ccchan: CCChanSettings };

const DEFAULT_LAYOUT_SWITCHER_SETTINGS: LayoutSwitcherSettings = {
  windowX: null,
  windowY: null,
  pinned: false,
};

const DEFAULT_WEB_ACCESS_SETTINGS: WebAccessSettings = {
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
};

const DEFAULT_CLI_LAUNCHER_SETTINGS: CliLauncherSettings = {
  overrides: {},
};

const DEFAULT_ORCHESTRATOR_SETTINGS: OrchestratorSettings = {
  bindMode: "auto",
  allowMcpYoloProfiles: false,
  followAgentLaunch: false,
};

const DEFAULT_LOCAL_HISTORY_SETTINGS = {
  enabled: true,
};

const DEFAULT_UPDATE_SETTINGS = {
  notifyEnabled: true,
  skippedVersion: null,
  lastNotifiedAt: null,
};

const DEFAULT_TIPS_SETTINGS = {
  enabled: true,
  lastShownAt: null,
  seen: [],
  tried: [],
  dismissRun: 0,
  sessionCount: 0,
};

export const DEFAULT_IM_SETTINGS: ImSettings = {
  enabled: false,
  pushWhenFocused: true,
  channels: [],
};

/** 实验功能默认值与 Rust `default_experimental_flag` 同口径：Dev 全开、Release 全关
 * （客户装上即看不到入口，要自己去「设置 → 实验功能」勾）。这里只兜 settings 尚未
 * 从后端加载 / 老配置缺键的窄窗口，真源仍是后端合并后的 settings.experimental。 */
export const EXPERIMENTAL_DEFAULT_ON = import.meta.env.DEV;

export const DEFAULT_EXPERIMENTAL_SETTINGS: ExperimentalSettings = {
  dramaStudio: EXPERIMENTAL_DEFAULT_ON,
  skillMarket: EXPERIMENTAL_DEFAULT_ON,
  librarySpace: EXPERIMENTAL_DEFAULT_ON,
};

export { DEFAULT_PRIVACY_SETTINGS };

export const DEFAULT_WALLPAPER_SETTINGS: WallpaperSettings = {
  enabled: false,
  kind: "none",
  file: null,
  fit: "cover",
  opacity: 1,
  blur: 0,
  dim: 0.35,
  terminalOpacity: 0.85,
  // 非 0：壁纸激活时面板底变半透明，配合面板已有的 backdropFilter 产生轻磨砂
  // 垫层，改善亮色壁纸上的文字对比度（clamp 与滑杆范围均为 0–24，8 在域内）。
  glassBlur: 8,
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
};

function withCCChanSettings(settings: AppSettings): AppSettingsWithCCChan {
  const maybeWithCCChan = settings as Partial<AppSettingsWithCCChan>;
  const maybeSettings = settings as Partial<AppSettings>;
  return {
    ...settings,
    shortcuts: { ...settings.shortcuts, bindings: stripRetiredShortcutBindings(maybeSettings.shortcuts?.bindings) },
    theme: {
      ...settings.theme,
      shape: canonicalThemeShape(maybeSettings.theme?.shape),
    },
    terminal: {
      ...settings.terminal,
      taskQueueEnabled: typeof maybeSettings.terminal?.taskQueueEnabled === "boolean"
        ? maybeSettings.terminal.taskQueueEnabled
        : true,
    },
    general: {
      ...settings.general,
      // 托盘设置后于老配置引入：缺键时补默认（与 Rust serde default 同口径），
      // 避免老用户升级后 UI 读到 undefined。
      trayShowSessionStatus: maybeSettings.general?.trayShowSessionStatus ?? true,
      trayMaxPendingEntries: normalizeTrayMaxPendingEntries(
        maybeSettings.general?.trayMaxPendingEntries,
      ),
      trayTooltipSummary: maybeSettings.general?.trayTooltipSummary ?? true,
      trayConfirmQuit: maybeSettings.general?.trayConfirmQuit ?? true,
    },
    cliLaunchers: {
      ...DEFAULT_CLI_LAUNCHER_SETTINGS,
      ...maybeSettings.cliLaunchers,
      overrides: {
        ...DEFAULT_CLI_LAUNCHER_SETTINGS.overrides,
        ...maybeSettings.cliLaunchers?.overrides,
      },
    },
    layoutSwitcher: {
      ...DEFAULT_LAYOUT_SWITCHER_SETTINGS,
      ...settings.layoutSwitcher,
    },
    webAccess: {
      ...DEFAULT_WEB_ACCESS_SETTINGS,
      ...settings.webAccess,
    },
    orchestrator: {
      ...DEFAULT_ORCHESTRATOR_SETTINGS,
      ...maybeSettings.orchestrator,
    },
    localHistory: {
      ...DEFAULT_LOCAL_HISTORY_SETTINGS,
      ...maybeSettings.localHistory,
    },
    update: {
      ...DEFAULT_UPDATE_SETTINGS,
      ...maybeSettings.update,
    },
    tips: {
      ...DEFAULT_TIPS_SETTINGS,
      ...maybeSettings.tips,
      seen: maybeSettings.tips?.seen ?? [],
      tried: maybeSettings.tips?.tried ?? [],
    },
    // wallpaper 是三层嵌套结构：老配置升级后 settings.wallpaper 或其 video/music
    // 子块可能是 undefined，必须逐层合并默认，否则读 settings.wallpaper.video.* 直接崩
    wallpaper: {
      ...DEFAULT_WALLPAPER_SETTINGS,
      ...maybeSettings.wallpaper,
      video: {
        ...DEFAULT_WALLPAPER_SETTINGS.video,
        ...maybeSettings.wallpaper?.video,
      },
      music: {
        ...DEFAULT_WALLPAPER_SETTINGS.music,
        ...maybeSettings.wallpaper?.music,
      },
    },
    im: {
      ...DEFAULT_IM_SETTINGS,
      ...maybeSettings.im,
      channels: maybeSettings.im?.channels ?? [],
    },
    experimental: {
      ...DEFAULT_EXPERIMENTAL_SETTINGS,
      ...maybeSettings.experimental,
    },
    performance: {
      ...DEFAULT_PERFORMANCE_SETTINGS,
      ...maybeSettings.performance,
    },
    privacy: {
      ...DEFAULT_PRIVACY_SETTINGS,
      ...maybeSettings.privacy,
    },
    ccchan: {
      ...DEFAULT_CCCHAN_SETTINGS,
      ...maybeWithCCChan.ccchan,
    },
  };
}

export const useSettingsStore = create<SettingsState>((set, get) => ({
  settings: null,
  loading: false,

  loadSettings: async () => {
    set({ loading: true });
    try {
      const settings = await settingsService.getSettings();
      set({ settings: withCCChanSettings(settings) });
    } catch (e) {
      handleErrorSilent(e, "load settings");
    } finally {
      set({ loading: false });
    }
  },

  saveSettings: async (newSettings) => {
    try {
      const normalized = withCCChanSettings(newSettings);
      await settingsService.updateSettings(normalized);
      set({ settings: normalized });
      broadcastSettingsChanged();
    } catch (e) {
      handleErrorSilent(e, "save settings");
      throw e;
    }
  },

  setTerminalFontSize: (size) => {
    const current = get().settings;
    if (!current) return;
    const clamped = normalizeTerminalFontSize(size);
    if (current.terminal.fontSize === clamped) return;

    // 先更内存：TerminalView 的字号 effect 订阅的就是这里，改完立刻跟手
    const next = { ...current, terminal: { ...current.terminal, fontSize: clamped } };
    set({ settings: next });

    // 再防抖落盘。停手 400ms 才写一次，快捷键连按过程中零 IPC。
    if (fontSizePersistTimer) clearTimeout(fontSizePersistTimer);
    fontSizePersistTimer = setTimeout(() => {
      fontSizePersistTimer = null;
      const latest = get().settings;
      if (!latest) return;
      void settingsService
        .updateSettings(withCCChanSettings(latest))
        .catch((e) => handleErrorSilent(e, "persist terminal font size"));
    }, FONT_SIZE_PERSIST_DEBOUNCE_MS);
  },

  getDefaults: () => withCCChanSettings({
    settingsVersion: 1,
    proxy: {
      enabled: false,
      proxyType: "http",
      host: "",
      port: 7890,
      username: null,
      password: null,
      noProxy: "localhost,127.0.0.1",
    },
    theme: {
      mode: "dark",
      shape: DEFAULT_THEME_SHAPE,
    },
    terminal: {
      fontSize: 15,
      fontFamily: '"Maple Mono NF CN", "Maple Mono", "Cascadia Code", "Cascadia Mono", "JetBrains Mono", Consolas, "Sarasa Mono SC", "Microsoft YaHei UI", "PingFang SC", monospace',
      cursorStyle: "block",
      cursorBlink: false,
      autoCloseCompletedTasks: false,
      scrollback: TERMINAL_SCROLLBACK_DEFAULT,
      themeMode: "followApp",
      rendererMode: "auto",
      showContextUsage: true,
      autoTrustRegisteredProjects: false,
      showStatusBar: true,
      taskQueueEnabled: true,
      pathLinksEnabled: true,
      shell: null,
      disableConptySanitize: null,
      resumeIdBackfillEnabled: null,
      daemonEnabled: true,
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
    shortcuts: {
      bindings: {
        "toggle-sidebar": "Ctrl+B",
        "toggle-fullscreen": "F11",
        "new-tab": "Ctrl+T",
        "close-tab": "Ctrl+W",
        "reopen-closed-tab": "Ctrl+Shift+T",
        settings: "Ctrl+,",
        "command-palette": "Ctrl+K",
        "shortcut-cheatsheet": "Ctrl+/",
        "terminal-zoom-in": "Ctrl+=",
        "terminal-zoom-out": "Ctrl+-",
        "terminal-zoom-reset": "Ctrl+0",
        "terminal-rebuild-display": "Ctrl+Shift+R",
        "toggle-layouts": "Ctrl+Alt+L",
        "split-right": "Ctrl+\\",
        "split-down": "Ctrl+-",
        "focus-pane-left": "Alt+Left",
        "focus-pane-right": "Alt+Right",
        "focus-pane-up": "Alt+Up",
        "focus-pane-down": "Alt+Down",
        "next-tab": "Ctrl+Tab",
        "prev-tab": "Ctrl+Shift+Tab",
        "voice-input": "Ctrl+Alt+M",
        "switch-tab-1": "Ctrl+1",
        "switch-tab-2": "Ctrl+2",
        "switch-tab-3": "Ctrl+3",
        "switch-tab-4": "Ctrl+4",
        "switch-tab-5": "Ctrl+5",
        "switch-tab-6": "Ctrl+6",
        "switch-tab-7": "Ctrl+7",
        "switch-tab-8": "Ctrl+8",
        "switch-tab-9": "Ctrl+9",
        "switch-layout-1": "Alt+1",
        "switch-layout-2": "Alt+2",
        "switch-layout-3": "Alt+3",
        "switch-layout-4": "Alt+4",
        "switch-layout-5": "Alt+5",
        "switch-layout-6": "Alt+6",
        "switch-layout-7": "Alt+7",
        "switch-layout-8": "Alt+8",
        "switch-layout-9": "Alt+9",
        "toggle-right-dock": "Ctrl+Alt+B",
        "focus-dock-view-1": "Ctrl+Alt+1",
        "focus-dock-view-2": "Ctrl+Alt+2",
        "focus-dock-view-3": "Ctrl+Alt+3",
        "focus-dock-view-4": "Ctrl+Alt+4",
        "focus-dock-view-5": "Ctrl+Alt+5",
        "focus-dock-view-6": "Ctrl+Alt+6",
        "focus-dock-view-7": "Ctrl+Alt+7",
        "focus-dock-view-8": "Ctrl+Alt+8",
        "focus-dock-view-9": "Ctrl+Alt+9",
      },
    },
    general: {
      closeToTray: defaultCloseToTray(),
      autoStart: false,
      language: "zh-CN",
      dataDir: null,
      searchScope: "Workspace",
      onboardingCompleted: false,
      defaultCliTool: "claude",
      launchFavorites: getDefaultSidebarFavoriteLaunchActionIds(),
      // 默认收起非常用启动项：新用户初次登录只见收藏的 3 条（终端 / claude / codex），
      // 侧边栏"隐藏非常用菜单"开关可随时展开全部 7 个 CLI × 环境变体，
      // 避免一上来就是 ~30 条密密麻麻的长列表。老用户的已存设置不受影响。
      hideNonFavoriteLaunchActions: true,
      disableWslUsageScan: false,
      showSystemResources: true,
      trayShowSessionStatus: true,
      trayMaxPendingEntries: TRAY_MAX_PENDING_ENTRIES_DEFAULT,
      trayTooltipSummary: true,
      trayConfirmQuit: true,
    },
    localHistory: DEFAULT_LOCAL_HISTORY_SETTINGS,
    notification: {
      enabled: true,
      onExit: true,
      onWaitingInput: true,
      onlyWhenUnfocused: true,
    },
    update: DEFAULT_UPDATE_SETTINGS,
    tips: DEFAULT_TIPS_SETTINGS,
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
    cliLaunchers: DEFAULT_CLI_LAUNCHER_SETTINGS,
    layoutSwitcher: DEFAULT_LAYOUT_SWITCHER_SETTINGS,
    mainWindow: { width: null, height: null, x: null, y: null, maximized: null },
    webAccess: DEFAULT_WEB_ACCESS_SETTINGS,
    orchestrator: DEFAULT_ORCHESTRATOR_SETTINGS,
    wallpaper: DEFAULT_WALLPAPER_SETTINGS,
    im: DEFAULT_IM_SETTINGS,
    experimental: DEFAULT_EXPERIMENTAL_SETTINGS,
    performance: DEFAULT_PERFORMANCE_SETTINGS,
    privacy: DEFAULT_PRIVACY_SETTINGS,
  }),
}));

// 实验功能门禁的真实判定：settings store 一加载就注册，供不能直接依赖本模块的
// store（useActivityBarStore）在 action 里查询。settings 未加载 → 一律关。
registerExperimentalGate(
  (id) => useSettingsStore.getState().settings?.experimental?.[id] === true,
);
