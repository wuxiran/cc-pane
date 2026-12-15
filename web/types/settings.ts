import type { ThemeSystemPrefs } from "./themeSystemPrefs";
import type { ThemeShape } from "@/theme/themeShapes";
import type { PerformanceSettings } from "./performanceSettings";
import type { ImSettings } from "./imSettings";
import type { AgentBrowser, EgoBrowserStatus } from "./agentBrowser";
export type { AgentBrowser, EgoBrowserStatus } from "./agentBrowser";

export type { PerformanceSettings } from "./performanceSettings";
export { DEFAULT_PERFORMANCE_SETTINGS, PERFORMANCE_LIMITS } from "./performanceSettings";
import type { PrivacySettings } from "./privacySettings";
export type { PrivacySettings } from "./privacySettings";
export { DEFAULT_PRIVACY_SETTINGS } from "./privacySettings";

/** 应用设置 */
export interface AppSettings {
  /** 配置语义版本；由后端用于一次性默认值迁移。 */
  settingsVersion: number;
  proxy: ProxySettings;
  theme: ThemeSettings;
  terminal: TerminalSettings;
  shortcuts: ShortcutSettings;
  general: GeneralSettings;
  localHistory: LocalHistorySettings;
  notification: NotificationSettings;
  update: UpdateSettings;
  tips: TipsSettings;
  screenshot: ScreenshotSettings;
  quickTerminal: QuickTerminalSettings;
  voice: VoiceSettings;
  cliLaunchers: CliLauncherSettings;
  layoutSwitcher: LayoutSwitcherSettings;
  mainWindow: MainWindowSettings;
  webAccess: WebAccessSettings;
  orchestrator: OrchestratorSettings;
  wallpaper: WallpaperSettings;
  im: ImSettings;
  experimental: ExperimentalSettings;
  /** 性能专项（docs/107）：构建并行度 / Codex 轻量 / 门禁 / 台账 / WSL 配额 / 停泊 */
  performance: PerformanceSettings;
  /** Agent Chat 偏好（镜像 cc-panes-core AgentChatSettings）；旧后端 / 测试夹具可能缺失，读取时按默认值。 */
  agentChat?: AgentChatSettings;
  /** 隐私与安全（设置 → 隐私）。全部默认关闭，Dev 构建也一样。 */
  privacy: PrivacySettings;
}

/** Agent Chat 偏好（镜像 cc-panes-core AgentChatSettings）。 */
export interface AgentChatSettings {
  /** 「Codex」始终走 ACP 兼容模式（不尝试原生 App Server）；只影响新会话。默认 false。 */
  codexForceAcp: boolean;
}

/** 实验功能开关（镜像 cc-panes-core ExperimentalSettings）。默认全关；入口组件经 `useExperimentalFeature(id)` 读取，未勾选时不渲染入口。 */
export interface ExperimentalSettings {
  skillMarket: boolean;
}

export type ExperimentalFeatureId = keyof ExperimentalSettings;

/** F1 全局快捷终端设置（镜像 cc-panes-core QuickTerminalSettings）。Quake 式下拉终端：全局热键 toggle，单例置顶窗口，hide 不销毁（PTY 保留）。 */
export interface QuickTerminalSettings {
  /** 是否启用全局热键 toggle 快捷终端 */
  enabled: boolean;
  /** 全局热键（如 "Ctrl+Alt+Q"；dev 默认 "Ctrl+Alt+Shift+Q" 避免与 release 冲突） */
  shortcut: string;
  /** 窗口失焦时自动收起 */
  autoHideOnBlur: boolean;
  /** 窗口高度占主显示器高度比例（clamp [0.15, 0.85]） */
  heightFraction: number;
}

/** IM 渠道类型已抽到 ./imSettings 以遵守行数棘轮。 */
export * from "./imSettings";

/** Local History 全局设置 */
export interface LocalHistorySettings {
  enabled: boolean;
}

/** 壁纸类型已抽到 ./wallpaper 以遵守行数棘轮；本地仍引用 WallpaperSettings 供 AppSettings 用。 */
export * from "./wallpaper";
import type { WallpaperSettings } from "./wallpaper";

/** 代理设置 */
export interface ProxySettings {
  enabled: boolean;
  proxyType: string;
  host: string;
  port: number;
  username: string | null;
  password: string | null;
  noProxy: string | null;
}

/** 主题设置 */
export interface ThemeSettings extends ThemeSystemPrefs {
  mode: string;
  /** Independent surface shape applied to application chrome and controls. */
  shape: ThemeShape;
}

/** 终端设置 */
export type TerminalRendererMode = "auto" | "webgl" | "dom";
export type TerminalThemeMode = "followApp" | "dark" | "light";

export interface TerminalSettings {
  fontSize: number;
  fontFamily: string;
  cursorStyle: string;
  cursorBlink: boolean;
  /** Optional #RRGGBB terminal colors; empty follows theme, minimum contrast is enforced. */
  cursorColor?: string | null;
  cursorAccent?: string | null;
  selectionBackground?: string | null;
  selectionForeground?: string | null;
  /** Global gate. Each task still requires explicit opt-in; never kills a PTY. */
  autoCloseCompletedTasks?: boolean;
  scrollback: number;
  /** 终端主题: followApp 跟随应用, dark 深色终端, light 浅色终端 */
  themeMode: TerminalThemeMode;
  /** 终端渲染器: auto 默认优先 WebGL, webgl 强制尝试, dom 诊断降级 */
  rendererMode: TerminalRendererMode;
  /** 按 CLI 覆盖缓冲模式: strip(剥 alt-screen 保滚动历史) | native(透传)。缺省走内置默认(claude=strip, 其余=native), 见 terminalBufferMode.ts、docs/73 §2.x */
  cliBufferModes?: Record<string, string> | null;
  /** Display the context usage indicator in terminal status surfaces. */
  showContextUsage: boolean;
  /** 启动 Claude 前自动信任已登记的项目与工作空间，不再弹目录信任确认。默认关闭。 */
  autoTrustRegisteredProjects?: boolean;
  /** 终端底部状态栏(整条)的开关。关闭后状态栏整段不渲染,把空间让给终端区。 */
  showStatusBar: boolean;
  /** Enable backend-owned task queues and show their controls in CLI status bars. */
  taskQueueEnabled: boolean;
  /** Show local file and directory paths in terminal output as clickable links. */
  pathLinksEnabled: boolean;
  /** 用户选择的 Shell ID（如 "pwsh", "cmd"），null 表示自动探测 */
  shell: string | null;
  /** 禁用 ConPTY 输出 sanitize（默认 true） */
  disableConptySanitize: boolean | null;
  /** 启用旧版 resume id backfill（扫目录猜测，默认 false；已被确定性绑定取代，仅排障用） */
  resumeIdBackfillEnabled: boolean | null;
  /** 终端会话共享：PTY 托管到独立 daemon，桌面与 Web/移动端附着同一批会话。重启应用生效 */
  daemonEnabled: boolean;
  /** daemon 孤儿会话过期时间（分钟）：无人查看超过该时长的会话按先进先出回收。改动约 60s 内生效，无需重启。历史值 0 会被后端迁移为默认 24h */
  daemonOrphanTtlMinutes: number;
  /** 禁用 daemon 孤儿会话回收（true = 永不回收）。取代旧的"TTL=0 表示永不过期"语义 */
  daemonOrphanReaperDisabled: boolean;
  /** 跨端快照覆盖的差集真杀开闸（默认 false = 只打 would-kill 观察日志）。观察期零误报后方可开启 */
  snapshotApplyKillEnabled: boolean;
  /** 启动时自动认领 daemon 无主会话（严格身份匹配失败时仍会阻断） */
  autoAdoptDaemonSessions: boolean;
  /** 降低会话子进程调度优先级，让 UI 抢得过窗格里的编译任务。默认开启，新会话生效 */
  lowerSessionPriority: boolean;
  /** agent 工作时阻止系统空闲休眠（显示器照常熄屏），全部空闲约 60 秒后释放。默认开启 */
  keepAwakeWhileWorking: boolean;
  /** 会话 CPU 相对权重（1..=9，中性 5）。null 表示不设 */
  sessionCpuWeight: number | null;
  /** 分屏快捷键（Ctrl+\ / Ctrl+-）在终端聚焦时放行给终端（如 SIGQUIT）。默认 false = 分屏优先 */
  splitShortcutPassthrough: boolean;
  /**
   * 终端内联图片（OSC 1337 / iTerm inline image protocol + SIXEL，F7.4）。
   * 默认 false：@xterm/addon-image 为 beta 质量且每终端默认持有 128MB 图片存储，
   * 多窗格内存放大明显；图片不随休眠 VT 重放恢复。开启后前端用保守上限懒加载。
   */
  inlineImagesEnabled: boolean;
}

/** Shell 信息 */
export interface ShellInfo {
  id: string;
  name: string;
  path: string;
}

/** 快捷键设置 */
export interface ShortcutSettings {
  bindings: Record<string, string>;
}

// 通知设置拆到独立文件（本文件触到行数棘轮上限）。
export type {
  NotificationCompleteAction,
  NotificationDelivery,
  NotificationSettings,
} from "./notificationSettings";
import type { NotificationSettings } from "./notificationSettings";

/** 应用版本更新提示设置（镜像 cc-panes-core UpdateSettings） */
export interface UpdateSettings {
  notifyEnabled: boolean;
  skippedVersion: string | null;
  lastNotifiedAt: string | null;
}

/** 低频功能提示设置（镜像 cc-panes-core TipsSettings） */
export interface TipsSettings {
  enabled: boolean;
  lastShownAt: string | null;
  seen: string[];
  tried: string[];
  dismissRun: number;
  sessionCount: number;
}

/** 搜索范围 */
export type SearchScope = "Workspace" | "FullDisk";

/** 通用设置 */
export interface GeneralSettings {
  closeToTray: boolean;
  autoStart: boolean;
  language: string;
  dataDir: string | null;
  /** 记忆库文件路径；空则 `<dataDir>/memory.db`。dev 常指向正式库以共用记忆 */
  memoryDbPath?: string | null;
  searchScope: SearchScope;
  /** 新手引导是否已完成 */
  onboardingCompleted: boolean;
  /** 默认 CLI 工具（自我对话、resume 回退等场景） */
  defaultCliTool: string;
  /** 页面顶部显示的常用启动项 */
  launchFavorites: string[];
  /** 工作空间右键菜单中隐藏非常用启动项 */
  hideNonFavoriteLaunchActions: boolean;
  /** 禁用 WSL 用量统计扫描（不再触碰 \\wsl$ 与 wsl.exe，避免唤醒 WSL VM） */
  disableWslUsageScan: boolean;
  /** 是否在状态栏显示整机 CPU 与内存占用 */
  showSystemResources: boolean;
  /** 托盘菜单显示会话状态（摘要 + 待处理列表） */
  trayShowSessionStatus: boolean;
  /** 托盘菜单待处理会话最多显示条数（1-10） */
  trayMaxPendingEntries: number;
  /** 托盘悬停提示显示状态摘要 */
  trayTooltipSummary: boolean;
  /** 退出前有运行会话时弹确认对话框 */
  trayConfirmQuit: boolean;
  /** Agent 优先用的浏览器（新会话生效）；旧后端无此字段 = builtin */
  agentBrowser?: AgentBrowser;
}

/** 环境检测原始结果（来自 Rust check_environment 命令） */
export interface EnvironmentInfoRaw {
  node: { installed: boolean; version: string | null };
  git?: { installed: boolean; version: string | null };
  wsl?: { installed: boolean; version: string | null; applicable: boolean };
  /** 动态 CLI 工具检测结果 */
  cliTools: import("./terminal").CliToolInfo[];
  /** 本机有哪些包管理器（只判有无）；旧后端没有此字段 = 未知。 */
  packageManagers?: Partial<Record<PackageManagerId, boolean>>;
  egoBrowser?: EgoBrowserStatus;
}

export type PackageManagerId = "brew" | "npm" | "bun" | "curl" | "winget" | "scoop";

/** 环境检测结果（含向后兼容字段） */
export interface EnvironmentInfo extends EnvironmentInfoRaw {
  /** @deprecated 由 normalizeEnvironmentInfo 填充 */
  claude: { installed: boolean; version: string | null };
  /** @deprecated 由 normalizeEnvironmentInfo 填充 */
  codex: { installed: boolean; version: string | null };
}

/** 截图设置 */
export interface ScreenshotSettings {
  shortcut: string;
  retentionDays: number;
}

/** 语音输入设置 */
export interface VoiceSettings {
  enabled: boolean;
  provider: "dashscope" | "mimo" | "custom" | "local";
  dashscopeApiKey: string;
  region: "cn" | "intl";
  model: string;
  mimoApiKey: string;
  mimoBaseUrl: string;
  mimoModel: string;
  /** 自定义 OpenAI 兼容 provider（/v1/audio/transcriptions）；apiKey 可空 = 无鉴权本地服务 */
  customApiKey: string;
  customBaseUrl: string;
  customModel: string;
  /** 录音先转 WAV 再发送（目标服务不支持 WebM 时开启） */
  customPreferWav: boolean;
  /** provider = "local" 时用的本机模型：sense-voice | qwen3-asr */
  localModel: string;
  language: string | null;
  enableItn: boolean;
  maxRecordSeconds: number;
  /** 是否在终端右下角显示语音悬浮按钮（关闭后仍可用快捷键触发录音） */
  showFloatingButton: boolean;
  /** 麦克风优先级：录音用第一个已连接的；deviceId "default" = 系统默认；空 = 系统默认 */
  microphones: VoiceMicrophone[];
  /** 词典：人名、术语，转写时作为上下文提示给服务 */
  customWords: string[];
  /** 去掉「嗯」「呃」「um」「uh」等语气词 */
  removeFillerWords: boolean;
}

export interface VoiceMicrophone {
  deviceId: string;
  label: string;
}

export interface CliLauncherSettings {
  overrides: Record<string, CliLauncherOverride>;
}

export interface CliLauncherOverride {
  command: string;
}

/** 主窗口几何状态。字段全部可空 = 从未记录过，按首启默认（最大化）。 */
export interface MainWindowSettings {
  width: number | null;
  height: number | null;
  x: number | null;
  y: number | null;
  maximized: boolean | null;
}

/** 布局浮窗设置 */
export interface LayoutSwitcherSettings {
  windowX: number | null;
  windowY: number | null;
  pinned: boolean;
}

export interface WebAccessSettings {
  enabled: boolean;
  autoOpen: boolean;
  port: number;
  allowLan: boolean;
  ipWhitelist: string[];
  authEnabled: boolean;
  username: string;
  passwordSalt: string | null;
  passwordHash: string | null;
  lockOnIdleMinutes: number;
  /** 远程只读模式：非回环来源（含 Tailscale Serve 转发）仅允许只读操作 */
  remoteReadOnly: boolean;
  /** 远程只读的例外：已通过密码登录的远程会话允许写入；未配置密码时不生效 */
  remoteAuthenticatedWrite: boolean;
  /** 允许远程来源强制抢占终端写权限（默认关，与 Rust `allow_remote_force_adopt` 同口径） */
  allowRemoteForceAdopt?: boolean;
  allowDevices?: boolean; // 允许其他 CC-Panes 设备凭令牌连接本机（docs/111）
  /** CC-Panes 替用户管 Tailscale 到哪一层（默认 none；密钥只存系统钥匙串，不在设置里） */
  tailscaleCredentialMode?: TailscaleCredentialMode;
}

/** Tailscale 凭证管理层级（与 Rust `TailscaleCredentialMode` 同口径） */
export type TailscaleCredentialMode = "none" | "guided" | "authKey" | "api";

/** Orchestrator（HTTP+MCP server）绑定模式 */
export type OrchestratorBindMode = "auto" | "loopback" | "all";

export interface OrchestratorSettings {
  host?: "desktop" | "auto";
  bindMode: OrchestratorBindMode;
  /** 允许 agent 创建、绑定或显式启动带危险权限参数的 YOLO profile */
  allowMcpYoloProfiles: boolean;
  /**
   * agent 启动任务时界面是否跟随跳到目标布局。默认 false——
   * 关闭时 worker 仍建在目标布局，只是不抢当前视图，改发一条可跳转的提示。
   */
  followAgentLaunch: boolean;
  /** Claude worker 的权限请求先交给 leader 审，2 分钟没回再弹给用户（默认关） */
  leaderReviewsWorkerPermissions?: boolean;
  /** 编排宿主租约强制（docs/123 S1）：默认关；S1 开关都只记日志、不拦截。暂无设置界面。 */
  leaseEnforce?: boolean;
}

/** Orchestrator 运行状态（get_orchestrator_status） */
export interface OrchestratorBindDecision {
  host: string;
  mode: string;
  reason: string;
}

export type OrchestratorLifecycle = "binding" | "ready" | "failed";

export interface OrchestratorStatus {
  coordinated?: boolean;
  host?: "desktop" | "daemon" | "peer";
  epoch?: number;
  port: number | null;
  bind: OrchestratorBindDecision | null;
  lifecycle: OrchestratorLifecycle;
  attempt: number | null;
  lastError: string | null;
  nextRetryAt: number | null;
}

/** Tailscale 探测结果（detect_tailscale_status，只读探测） */
export interface TailscaleStatus {
  installed: boolean;
  backendState: string | null;
  dnsName: string | null;
  tailscaleIps: string[];
}

export interface WebAccessStatus {
  enabled: boolean;
  running: boolean;
  pid: number | null;
  url: string;
  bindHost: string;
  port: number;
  lanRequested: boolean;
  lanActive: boolean;
  authRequired: boolean;
  passwordConfigured: boolean;
}

/** 数据目录信息 */
export interface DataDirInfo {
  currentPath: string;
  defaultPath: string;
  isDefault: boolean;
  sizeBytes: number;
}

export interface UninstallCleanupReport {
  cleaned: string[];
  skipped: string[];
  failed: string[];
}

/** 终端状态
 *
 * 阶段 2 扩充：与 Rust 端 SessionStatus 对齐（详见 cc-panes-core/src/services/terminal_service.rs:309）。
 * 8 个细分状态 + 1 个 legacy `active`（PTY ANSI 推断回退值）。
 */
export type TerminalStatusType =
  | "initializing"
  | "idle"
  | "thinking"
  | "toolRunning"
  | "compacting"
  | "waitingInput"
  | "error"
  | "exited"
  | "active";

/**
 * "正在干活" 状态集合。
 *
 * 用于前端判断 session 是否处于忙碌态（显示脉动 / 不让关 tab / 计入 active 数等）。
 * 包含 legacy `active`（hook 未启用时 PTY 推断的回退值）。
 *
 * **不要直接写 `status === "active"`** —— 阶段 2 之后状态多了 thinking/toolRunning/compacting，
 * 直接判等会漏掉这些 hook 主导的细分状态。统一用 `BUSY_STATUSES.has(status)`。
 */
export const BUSY_STATUSES: ReadonlySet<TerminalStatusType> = new Set([
  "active",
  "thinking",
  "toolRunning",
  "compacting",
]);

/** session 是否处于忙碌态（与 BUSY_STATUSES 对应的便捷函数） */
export function isBusyStatus(status: TerminalStatusType | null | undefined): boolean {
  return status != null && BUSY_STATUSES.has(status);
}

/** OSC 9;4（ConEmu 进度协议）子状态，对应后端 `OscProgressState`（camelCase 序列化）。 */
export type OscProgressState = "running" | "paused" | "error" | "indeterminate";

/**
 * OSC 9;4 兜底徽章载荷（F5）。**独立于 `status`**：status 是 hook 权威的会话
 * 状态机，本字段只驱动徽章动画叠加层，绝不参与状态判定（hook 优先）。
 */
export interface OscProgressBadge {
  state: OscProgressState;
  /** 0-100 百分比；indeterminate/paused/error 下可能无意义（CLI 可省略）。 */
  progress: number;
}

/** 终端状态信息 */
export interface TerminalStatusInfo {
  sessionId: string;
  status: TerminalStatusType;
  lastOutputAt: number;
  pid?: number;
  exitCode?: number;
  currentToolName?: string;
  currentToolUseId?: string;
  currentToolSummary?: string;
  updatedAt: number;
  /** OSC 9;4 进度徽章；undefined/null = 无信号（已清除或 TTL 衰减）。 */
  oscProgress?: OscProgressBadge | null;
  /** 会话资源策略下发结果（0.12.22）；旧后端不返回，必须容忍缺失。 */
  resourcePolicy?: import("./systemStats").ResourcePolicyStatus | null;
  /** Job 内存通知水位越线（W5）；回落后后端清除，字段消失。旧后端不返回。 */
  jobMemoryWarning?: import("./systemStats").JobMemoryWarning | null;
  /** `local` / `wsl` / `ssh`；旧后端不返回。 */
  runtimeKind?: string | null;
  /** WSL 会话的发行版名（W6）；非 WSL / 旧后端不返回。 */
  wslDistro?: string | null;
  /** 重负载门禁排队位次（0.12.22 W8）；undefined/null = 不在排队。 */
  heavyQueue?: HeavyQueueStatus | null;
}

/** 排队位次：1-based position / 队列总长 total。 */
export interface HeavyQueueStatus {
  position: number;
  total: number;
}
