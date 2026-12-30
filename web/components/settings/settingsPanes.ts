// 设置分区（pane）注册表：每个分区的图标、标题、所属页面与搜索条目。
// 从 settingsRegistry 拆出（行数棘轮）；页面/分组与查询函数仍在 settingsRegistry。
// 搜索条目的 targetSectionId 必须是页面里真实存在的 data-settings-section 锚点，
// `${paneId}-root` 由 SettingsPaneContent 外层提供。
import { GHOSTTY_ENGINE_ENABLED } from "@/components/panes/terminal/engine/engineAvailability";
import {
  Activity,
  Bell,
  Cable,
  Camera,
  Cat,
  Compass,
  FlaskConical,
  Gauge,
  Globe,
  HardDrive,
  Image,
  Info,
  Keyboard,
  LibraryBig,
  ListChecks,
  MessagesSquare,
  Mic,
  Palette,
  PanelsTopLeft,
  Send,
  ServerCog,
  Settings,
  Shapes,
  Shield,
  SlidersHorizontal,
  SquareTerminal,
  Terminal,
  Trash2,
  Wifi,
  Wrench,
} from "lucide-react";
import type { SettingsPaneDefinition } from "./settingsRegistry";

export const SETTINGS_PANES: readonly SettingsPaneDefinition[] = [
  // ── 应用 ──
  { id: "general", icon: Settings, titleKey: "general", page: "general", searchEntries: [
    { id: "startup", titleKey: "autoStart", keywordsKey: "searchKeywords.general", targetSectionId: "general-root" },
    { id: "history", titleKey: "localHistoryEnabled", descriptionKey: "localHistoryEnabledDesc", targetSectionId: "general-files" },
    { id: "update-notify", titleKey: "updateNotifyEnabled", descriptionKey: "updateNotifyEnabledDesc", targetSectionId: "general-root" },
    { id: "feature-tips", titleKey: "featureTipsEnabled", descriptionKey: "featureTipsEnabledDesc", targetSectionId: "general-root" },
    { id: "language", titleKey: "language", targetSectionId: "general-root" },
    { id: "data", titleKey: "dataDir", descriptionKey: "dataDirDesc", targetSectionId: "general-data" },
    { id: "tray", titleKey: "traySectionTitle", descriptionKey: "trayShowSessionStatusDesc", targetSectionId: "general-tray" },
  ] },
  { id: "theme", icon: Palette, titleKey: "theme.title", page: "appearance", searchEntries: [
    { id: "color", titleKey: "theme.colorTitle", descriptionKey: "theme.colorDescription", keywordsKey: "searchKeywords.theme", targetSectionId: "theme-color" },
  ] },
  { id: "theme-shape", icon: Shapes, titleKey: "theme.shapeTabTitle", page: "appearance", searchEntries: [
    { id: "shape", titleKey: "theme.shapeTitle", descriptionKey: "theme.shapeDescription", keywordsKey: "searchKeywords.themeShape", targetSectionId: "theme-shape" },
    { id: "density", titleKey: "theme.density.title", descriptionKey: "theme.density.description", keywordsKey: "searchKeywords.themeDensity", targetSectionId: "theme-density" },
  ] },
  { id: "wallpaper", icon: Image, titleKey: "wallpaper", descriptionKey: "wallpaperDesc", page: "appearance", availability: "tauri", searchEntries: [
    { id: "media", titleKey: "wallpaperImage", descriptionKey: "wallpaperImageHint", keywordsKey: "searchKeywords.wallpaper", targetSectionId: "wallpaper-root" },
    { id: "sliders", titleKey: "wallpaperOpacity", descriptionKey: "wallpaperTerminalOpacityHint", targetSectionId: "wallpaper-sliders" },
  ] },
  { id: "modules", icon: PanelsTopLeft, titleKey: "modules.title", descriptionKey: "modules.description", page: "appearance", searchEntries: [
    { id: "placement", titleKey: "modules.title", descriptionKey: "modules.description", keywordsKey: "searchKeywords.modules", targetSectionId: "modules-root" },
  ] },
  { id: "terminal", icon: Terminal, titleKey: "terminal", page: "terminal", searchEntries: [
    { id: "font", titleKey: "fontSize", descriptionKey: "fontFamilyCjkHint", keywordsKey: "searchKeywords.font", targetSectionId: "terminal-font" },
    { id: "theme", titleKey: "terminalTheme", targetSectionId: "terminal-root" },
    { id: "renderer", titleKey: "rendererMode", descriptionKey: "rendererHint", targetSectionId: "terminal-root" },
    ...(GHOSTTY_ENGINE_ENABLED
      ? [{ id: "engine", titleKey: "terminalEngine", descriptionKey: "terminalEngineHint", targetSectionId: "terminal-engine" }]
      : []),
    { id: "system-resources", titleKey: "showSystemResources", targetSectionId: "terminal-system-resources" },
    { id: "path-links", titleKey: "pathLinksEnabled", descriptionKey: "pathLinksEnabledHint", targetSectionId: "terminal-path-links" },
    { id: "inline-images", titleKey: "inlineImagesEnabled", descriptionKey: "inlineImagesEnabledHint", keywordsKey: "searchKeywords.inlineImages", targetSectionId: "terminal-inline-images" },
    { id: "context-usage", titleKey: "showContextUsage", descriptionKey: "showContextUsageHint", targetSectionId: "terminal-context-usage" },
    { id: "auto-trust", titleKey: "autoTrustRegisteredProjects", descriptionKey: "autoTrustRegisteredProjectsHint", targetSectionId: "terminal-auto-trust" },
    { id: "status-bar", titleKey: "showStatusBar", descriptionKey: "showStatusBarHint", targetSectionId: "terminal-status-bar" },
    { id: "task-queue", titleKey: "taskQueueEnabled", descriptionKey: "taskQueueEnabledHint", targetSectionId: "terminal-task-queue" },
    { id: "split-passthrough", titleKey: "splitShortcutPassthrough", descriptionKey: "splitShortcutPassthroughHint", targetSectionId: "terminal-split-passthrough" },
    { id: "shell", titleKey: "shellAutoDetect", targetSectionId: "terminal-shell" },
  ] },
  { id: "quick-terminal", icon: SquareTerminal, titleKey: "quickTerminalTitle", descriptionKey: "quickTerminalDesc", page: "terminal", searchEntries: [
    { id: "quick-terminal", titleKey: "quickTerminalTitle", descriptionKey: "quickTerminalDesc", keywordsKey: "searchKeywords.quickTerminal", targetSectionId: "quick-terminal-root" },
  ] },
  { id: "shortcuts", icon: Keyboard, titleKey: "shortcuts", descriptionKey: "shortcutsHint", page: "terminal", searchEntries: [
    { id: "bindings", titleKey: "shortcutsTitle", descriptionKey: "shortcutsHint", keywordsKey: "searchKeywords.shortcuts", targetSectionId: "shortcuts-list" },
    { id: "navigation", titleKey: "navShortcutsTitle", descriptionKey: "navShortcutsHint", keywordsKey: "searchKeywords.navShortcuts", targetSectionId: "shortcuts-navigation" },
  ] },
  { id: "ccchan", icon: Cat, titleKey: "ccchanTitle", descriptionKey: "ccchanDescription", page: "ccchan", searchEntries: [
    { id: "companion", titleKey: "ccchanTitle", keywordsKey: "searchKeywords.ccchan", targetSectionId: "ccchan-root" },
  ] },

  // ── AI 与工具 ──
  { id: "ai-defaults", icon: SlidersHorizontal, titleKey: "paneTitles.aiDefaults", page: "ai-tools", searchEntries: [
    { id: "cli", titleKey: "defaultCliTool", descriptionKey: "defaultCliToolDesc", targetSectionId: "ai-defaults-root" },
    { id: "agent-browser", titleKey: "agentBrowser", descriptionKey: "agentBrowserDesc", targetSectionId: "ai-defaults-root" },
  ] },
  { id: "cli-launchers", icon: Cable, titleKey: "cliLaunchers", descriptionKey: "cliLaunchersDesc", page: "ai-tools", searchEntries: [
    { id: "commands", titleKey: "cliLaunchersTitle", descriptionKey: "cliLaunchersDesc", targetSectionId: "cli-launchers-root" },
    { id: "account-dirs", titleKey: "accountDirs.title", descriptionKey: "accountDirs.description", targetSectionId: "cli-account-dirs" },
  ] },
  { id: "agent-chat", icon: MessagesSquare, titleKey: "agentChat.title", descriptionKey: "agentChat.description", page: "ai-tools", searchEntries: [
    { id: "codex-acp", titleKey: "agentChat.codexForceAcp", descriptionKey: "agentChat.codexForceAcpDesc", keywordsKey: "searchKeywords.agentChat", targetSectionId: "agent-chat-root" },
  ] },
  { id: "browser", icon: Compass, titleKey: "browserImport.title", descriptionKey: "browserImport.description", page: "ai-tools", availability: "tauri", searchEntries: [
    { id: "import", titleKey: "browserImport.importTitle", descriptionKey: "browserImport.importHint", keywordsKey: "browserImport.keywords", targetSectionId: "browser-import-sources" },
  ] },
  { id: "quick-commands", icon: LibraryBig, titleKey: "quickCommands.title", descriptionKey: "quickCommands.description", page: "ai-tools", layout: "wide", searchEntries: [
    { id: "library", titleKey: "quickCommands.title", descriptionKey: "quickCommands.description", keywordsKey: "searchKeywords.quickCommands", targetSectionId: "quick-commands-root" },
  ] },
  // 隐私与安全：开关全部默认关闭，打开后相关入口才出现。
  { id: "privacy", icon: Shield, titleKey: "privacy.title", descriptionKey: "privacy.description", page: "privacy", availability: "tauri", searchEntries: [
    { id: "channel-purity", titleKey: "privacy.channelPurity", descriptionKey: "privacy.channelPurityDesc", keywordsKey: "searchKeywords.privacy", targetSectionId: "privacy-root" },
    { id: "redact-gateway", titleKey: "privacy.redactGateway", descriptionKey: "privacy.redactGatewayDesc", keywordsKey: "searchKeywords.privacy", targetSectionId: "privacy-root" },
  ] },

  // ── 通知与输入 ──
  { id: "notification", icon: Bell, titleKey: "notification", descriptionKey: "notificationDescription", page: "notifications", searchEntries: [
    { id: "events", titleKey: "notificationTitle", keywordsKey: "searchKeywords.notification", targetSectionId: "notification-controls" },
  ] },
  { id: "im-bridge", icon: Send, titleKey: "imBridge", descriptionKey: "imBridgeDescription", page: "notifications", availability: "tauri", searchEntries: [
    { id: "channels", titleKey: "imBridgeTitle", descriptionKey: "imBridgeDescription", keywordsKey: "searchKeywords.imBridge", targetSectionId: "im-bridge-root" },
  ] },
  { id: "voice", icon: Mic, titleKey: "voice", descriptionKey: "voiceDesc", page: "voice-screenshot", searchEntries: [
    { id: "input", titleKey: "voiceTitle", descriptionKey: "voiceDesc", keywordsKey: "searchKeywords.voice", targetSectionId: "voice-root" },
    { id: "provider", titleKey: "voiceTranscribeWith", descriptionKey: "voiceTranscribeWithDesc", targetSectionId: "voice-transcription" },
    { id: "microphone", titleKey: "voiceMicrophone", descriptionKey: "voiceMicrophoneDesc", targetSectionId: "voice-input" },
    { id: "dictionary", titleKey: "voiceDictionary", descriptionKey: "voiceDictionaryDesc", targetSectionId: "voice-dictionary" },
    { id: "options", titleKey: "voiceShowFloatingButton", descriptionKey: "voiceMaxRecordSecondsDesc", targetSectionId: "voice-advanced" },
  ] },
  { id: "screenshot", icon: Camera, titleKey: "screenshot", descriptionKey: "screenshotDesc", page: "voice-screenshot", availability: "non-mac", searchEntries: [
    { id: "capture", titleKey: "screenshotTitle", descriptionKey: "screenshotDesc", keywordsKey: "searchKeywords.screenshot", targetSectionId: "screenshot-root" },
  ] },

  // ── 连接 ──
  { id: "proxy", icon: Globe, titleKey: "proxy", page: "proxy", searchEntries: [
    { id: "connection", titleKey: "proxyTitle", keywordsKey: "searchKeywords.proxy", targetSectionId: "proxy-root" },
    { id: "server", titleKey: "enableProxy", descriptionKey: "excludeListHint", targetSectionId: "proxy-server" },
  ] },
  // 远程访问：本机、Web 服务、登录认证、网络与远程、Tailscale、已授权客户端、Web 服务控制。
  { id: "web-access", icon: Wifi, titleKey: "webAccessTitle", descriptionKey: "webAccessDescription", page: "remote-access", searchEntries: [
    { id: "remote", titleKey: "webAccessTitle", keywordsKey: "searchKeywords.webAccess", targetSectionId: "web-access-root" },
    { id: "device", titleKey: "deviceAccess.local.title", descriptionKey: "deviceAccess.local.os", keywordsKey: "searchKeywords.deviceInfo", targetSectionId: "web-access-device" },
    { id: "server", titleKey: "webAccessSection.startupEnabled", descriptionKey: "webAccessSection.autoOpenHint", targetSectionId: "web-access-server" },
    { id: "auth", titleKey: "webAccessSection.authEnabled", descriptionKey: "webAccessSection.authEnabledHint", targetSectionId: "web-access-auth" },
    { id: "network", titleKey: "webAccessSection.allowLan", descriptionKey: "webAccessSection.ipWhitelistHint", targetSectionId: "web-access-network" },
    { id: "tailscale", titleKey: "webAccessSection.tailscale.title", descriptionKey: "webAccessSection.tailscale.description", keywordsKey: "searchKeywords.tailscale", targetSectionId: "web-access-tailscale" },
    { id: "clients", titleKey: "deviceAccess.clientsTitle", descriptionKey: "deviceAccess.clientsDescription", keywordsKey: "searchKeywords.deviceClients", targetSectionId: "web-access-clients" },
    { id: "service", titleKey: "webAccessGroups.service", descriptionKey: "webAccessSection.restartHint", keywordsKey: "searchKeywords.webService", targetSectionId: "web-access-service" },
  ] },
  // 后台能力依赖终端会话共享，所以 daemon 开关放在同一页、排在最前。
  { id: "terminal-daemon", icon: HardDrive, titleKey: "terminalDaemon", page: "background-services", searchEntries: [
    { id: "daemon", titleKey: "terminalDaemon", descriptionKey: "terminalDaemonHint", targetSectionId: "terminal-daemon-root" },
    { id: "orphan-reaper", titleKey: "daemonOrphanReaperDisabled", descriptionKey: "daemonOrphanReaperDisabledHint", targetSectionId: "terminal-daemon-root" },
  ] },
  { id: "background-services", icon: ServerCog, titleKey: "paneTitles.backgroundServices", page: "background-services", availability: "tauri", searchEntries: [
    { id: "background", titleKey: "backgroundCapabilities.services.title", descriptionKey: "backgroundCapabilities.services.description", keywordsKey: "searchKeywords.backgroundServices", targetSectionId: "web-access-background", desktopOnly: true },
    { id: "background-controls", titleKey: "backgroundCapabilities.controls.title", descriptionKey: "backgroundCapabilities.controls.description", keywordsKey: "searchKeywords.backgroundControls", targetSectionId: "web-access-background-controls", desktopOnly: true },
    { id: "orchestrator", titleKey: "webAccessSection.orchestrator.title", descriptionKey: "webAccessSection.orchestrator.description", keywordsKey: "searchKeywords.orchestrator", targetSectionId: "web-access-orchestrator" },
    { id: "mcp", titleKey: "deviceAccess.mcpTitle", descriptionKey: "sharedMcp.selfHint", keywordsKey: "searchKeywords.deviceMcp", targetSectionId: "web-access-mcp" },
  ] },

  // ── 高级 ──
  { id: "performance", icon: Gauge, titleKey: "performance.title", descriptionKey: "performance.description", page: "performance", searchEntries: [
    { id: "build", titleKey: "performance.buildGroup", descriptionKey: "performance.buildParallelismEnabledHint", keywordsKey: "searchKeywords.performance", targetSectionId: "performance-build" },
    { id: "codex", titleKey: "performance.codexGroup", descriptionKey: "performance.codexLightweightEnabledHint", targetSectionId: "performance-codex" },
    { id: "heavy-gate", titleKey: "performance.heavyGateGroup", descriptionKey: "performance.heavyGateEnabledHint", targetSectionId: "performance-heavy-gate" },
    { id: "heavy-ledger", titleKey: "performance.heavyLedgerGroup", descriptionKey: "performance.heavyLedgerEnabledHint", targetSectionId: "performance-heavy-ledger" },
    { id: "session-priority", titleKey: "lowerSessionPriority", descriptionKey: "lowerSessionPriorityHint", targetSectionId: "performance-session-policy" },
    { id: "keep-awake", titleKey: "performance.keepAwake", descriptionKey: "performance.keepAwakeHint", targetSectionId: "performance-session-policy" },
    { id: "session-cpu-weight", titleKey: "performance.sessionCpuWeight", descriptionKey: "performance.sessionCpuWeightHint", targetSectionId: "performance-session-policy" },
    { id: "wsl-quota", titleKey: "performance.wslQuotaGroup", descriptionKey: "performance.wslQuotaEnabledHint", targetSectionId: "performance-wsl-quota" },
    { id: "parking", titleKey: "performance.parkingGroup", descriptionKey: "performance.parkedTerminalLimitHint", targetSectionId: "performance-parking" },
  ] },
  { id: "performance-records", icon: Activity, titleKey: "performanceRecords", descriptionKey: "performanceRecordsDescription", page: "performance", availability: "tauri", searchEntries: [
    { id: "records", titleKey: "performanceRecords", descriptionKey: "performanceRecordsDescription", targetSectionId: "performance-records-root" },
  ] },
  { id: "advanced-options", icon: Wrench, titleKey: "paneTitles.advancedOptions", page: "performance", searchEntries: [
    { id: "memory-db", titleKey: "memoryDbPath", descriptionKey: "memoryDbPathDesc", targetSectionId: "advanced-options-root" },
    { id: "wsl-usage-scan", titleKey: "disableWslUsageScan", descriptionKey: "disableWslUsageScanDesc", targetSectionId: "advanced-options-root" },
  ] },
  { id: "disk-cleanup", icon: Trash2, titleKey: "diskCleanup.title", descriptionKey: "diskCleanup.description", page: "disk-cleanup", availability: "tauri", layout: "wide", searchEntries: [
    { id: "scan", titleKey: "diskCleanup.title", descriptionKey: "diskCleanup.description", keywordsKey: "searchKeywords.diskCleanup", targetSectionId: "disk-cleanup-scan" },
  ] },
  // 没有实验项时整页隐藏（侧栏与搜索都不出现），见 experimentalFeatures.ts。
  { id: "experimental", icon: FlaskConical, titleKey: "experimental.title", descriptionKey: "experimental.description", page: "experimental", availability: "experimental", searchEntries: [
    { id: "features", titleKey: "experimental.title", descriptionKey: "experimental.description", keywordsKey: "searchKeywords.experimental", targetSectionId: "experimental-root" },
  ] },
  { id: "about", icon: Info, titleKey: "about", page: "about", searchEntries: [
    { id: "application", titleKey: "aboutTitle", keywordsKey: "searchKeywords.about", targetSectionId: "about-root" },
  ] },
  // 上手清单 + 重新查看新手引导：全应用唯一的新手引导入口。
  { id: "setup-guide", icon: ListChecks, titleKey: "setupGuide.title", descriptionKey: "setupGuide.description", page: "about", searchEntries: [
    { id: "workflow-checklist", titleKey: "setupGuide.title", descriptionKey: "setupGuide.description", keywordsKey: "searchKeywords.setupGuide", targetSectionId: "setup-guide-root" },
    { id: "restart-onboarding", titleKey: "onboarding:restartOnboarding", descriptionKey: "onboarding:restartOnboardingDesc", targetSectionId: "setup-guide-onboarding" },
  ] },
];
