import type { ParseKeys } from "i18next";
import type { SettingsPaneId } from "./settingsPaneIds";
import type { LucideIcon } from "lucide-react";
import {
  Bell,
  Bot,
  Cat,
  FlaskConical,
  Gauge,
  Globe,
  Info,
  Mic,
  MonitorSmartphone,
  Palette,
  ServerCog,
  Settings,
  Shield,
  Terminal,
  Trash2,
} from "lucide-react";
import { hasSettingsExperimentalFeatures } from "./experimentalFeatures";
import { SETTINGS_PANES } from "./settingsPanes";

export { SETTINGS_PANES } from "./settingsPanes";

export type SettingsGroupId =
  | "application"
  | "ai"
  | "notify-input"
  | "connection"
  | "advanced";

export type SettingsPageId =
  | "general"
  | "appearance"
  | "terminal"
  | "ccchan"
  | "ai-tools"
  | "privacy"
  | "notifications"
  | "voice-screenshot"
  | "proxy"
  | "remote-access"
  | "background-services"
  | "performance"
  | "disk-cleanup"
  | "experimental"
  | "about";

export type { SettingsPaneId } from "./settingsPaneIds";

type SettingsTranslationKey = ParseKeys<"settings">;

export interface SettingsSearchEntry {
  id: string;
  titleKey: string;
  descriptionKey?: string;
  keywordsKey?: string;
  desktopOnly?: boolean;
  targetSectionId: string;
}

export interface SettingsPaneDefinition {
  id: SettingsPaneId;
  icon: LucideIcon;
  titleKey: SettingsTranslationKey;
  descriptionKey?: SettingsTranslationKey;
  page: SettingsPageId;
  searchEntries: readonly SettingsSearchEntry[];
  /** tauri：仅桌面端；non-mac：macOS 不显示；experimental：有实验项时才显示。 */
  availability?: "tauri" | "non-mac" | "experimental";
  layout?: "default" | "wide";
}

export interface SettingsPageDefinition {
  id: SettingsPageId;
  icon: LucideIcon;
  titleKey: SettingsTranslationKey;
  group: SettingsGroupId;
  paneIds: readonly SettingsPaneId[];
}

export interface SettingsEnvironment {
  isMac: boolean;
  isTauri: boolean;
}

export const SETTINGS_GROUPS: ReadonlyArray<{
  id: SettingsGroupId;
  titleKey: SettingsTranslationKey;
}> = [
  { id: "application", titleKey: "groups.application" },
  { id: "ai", titleKey: "groups.ai" },
  { id: "notify-input", titleKey: "groups.notifyInput" },
  { id: "connection", titleKey: "groups.connection" },
  { id: "advanced", titleKey: "groups.advanced" },
];

// 侧栏顺序 = 数组顺序；每个页面的图标在侧栏里唯一（settingsRegistry.test 守护）。
export const SETTINGS_PAGES: readonly SettingsPageDefinition[] = [
  // 应用
  { id: "general", icon: Settings, titleKey: "pages.general.title", group: "application", paneIds: ["general"] },
  // 外观一站式：颜色/形态/壁纸/模块入口收到同一个 Page，「改外观只去一个地方」
  { id: "appearance", icon: Palette, titleKey: "pages.appearance.title", group: "application", paneIds: ["theme", "theme-shape", "wallpaper", "modules"] },
  { id: "terminal", icon: Terminal, titleKey: "pages.terminal.title", group: "application", paneIds: ["terminal", "quick-terminal", "shortcuts"] },
  { id: "ccchan", icon: Cat, titleKey: "ccchanTitle", group: "application", paneIds: ["ccchan"] },
  // AI 与工具
  { id: "ai-tools", icon: Bot, titleKey: "pages.aiTools.title", group: "ai", paneIds: ["ai-defaults", "cli-launchers", "agent-chat", "browser", "quick-commands"] },
  { id: "privacy", icon: Shield, titleKey: "privacy.title", group: "ai", paneIds: ["privacy"] },
  // 通知与输入
  { id: "notifications", icon: Bell, titleKey: "pages.notifications.title", group: "notify-input", paneIds: ["notification", "im-bridge"] },
  { id: "voice-screenshot", icon: Mic, titleKey: "pages.voiceScreenshot.title", group: "notify-input", paneIds: ["voice", "screenshot"] },
  // 连接
  { id: "proxy", icon: Globe, titleKey: "pages.proxy.title", group: "connection", paneIds: ["proxy"] },
  { id: "remote-access", icon: MonitorSmartphone, titleKey: "pages.remoteAccess.title", group: "connection", paneIds: ["web-access"] },
  { id: "background-services", icon: ServerCog, titleKey: "pages.backgroundServices.title", group: "connection", paneIds: ["terminal-daemon", "background-services"] },
  // 高级
  { id: "performance", icon: Gauge, titleKey: "performance.title", group: "advanced", paneIds: ["performance", "performance-records", "advanced-options"] },
  { id: "disk-cleanup", icon: Trash2, titleKey: "diskCleanup.title", group: "advanced", paneIds: ["disk-cleanup"] },
  { id: "experimental", icon: FlaskConical, titleKey: "experimental.title", group: "advanced", paneIds: ["experimental"] },
  { id: "about", icon: Info, titleKey: "pages.about.title", group: "advanced", paneIds: ["about", "setup-guide"] },
];

export function isSettingsPaneAvailable(
  pane: SettingsPaneDefinition,
  environment: SettingsEnvironment,
): boolean {
  if (pane.availability === "tauri") return environment.isTauri;
  if (pane.availability === "non-mac") return !environment.isMac;
  if (pane.availability === "experimental") return hasSettingsExperimentalFeatures();
  return true;
}

export function getVisibleSettingsPanes(
  environment: SettingsEnvironment,
): SettingsPaneDefinition[] {
  const panes = SETTINGS_PANES.filter((pane) => isSettingsPaneAvailable(pane, environment));
  if (environment.isTauri) return panes;
  return panes.map((pane) => ({
    ...pane,
    searchEntries: pane.searchEntries.filter((entry) => !entry.desktopOnly),
  }));
}

export function getVisibleSettingsPages(
  panes: readonly SettingsPaneDefinition[],
): SettingsPageDefinition[] {
  const visiblePaneIds = new Set(panes.map((pane) => pane.id));
  return SETTINGS_PAGES.filter((page) =>
    page.paneIds.some((paneId) => visiblePaneIds.has(paneId))
  );
}

export function getSettingsPage(id: SettingsPageId): SettingsPageDefinition {
  const page = SETTINGS_PAGES.find((candidate) => candidate.id === id);
  if (!page) throw new Error(`Unknown settings page: ${id}`);
  return page;
}

export function getSettingsPageForPane(paneId: SettingsPaneId): SettingsPageDefinition {
  const page = SETTINGS_PAGES.find((candidate) => candidate.paneIds.includes(paneId));
  if (!page) throw new Error(`No settings page contains pane: ${paneId}`);
  return page;
}

export function getSettingsPanesForPage(
  pageId: SettingsPageId,
  panes: readonly SettingsPaneDefinition[] = SETTINGS_PANES,
): SettingsPaneDefinition[] {
  const page = getSettingsPage(pageId);
  return page.paneIds
    .map((paneId) => panes.find((pane) => pane.id === paneId))
    .filter((pane): pane is SettingsPaneDefinition => pane !== undefined);
}

export function getSettingsPane(id: SettingsPaneId): SettingsPaneDefinition {
  const pane = SETTINGS_PANES.find((candidate) => candidate.id === id);
  if (!pane) throw new Error(`Unknown settings pane: ${id}`);
  return pane;
}
