import { describe, expect, it } from "vitest";
import {
  getSettingsPanesForPage,
  getVisibleSettingsPages,
  getVisibleSettingsPanes,
  SETTINGS_GROUPS,
  SETTINGS_PAGES,
  SETTINGS_PANES,
  type SettingsPaneDefinition,
  type SettingsPaneId,
  type SettingsSearchEntry,
} from "./settingsRegistry";
import { getSettingsCommandTargets } from "./settingsSearch";

const findPane = (id: SettingsPaneId) => SETTINGS_PANES.find((pane) => pane.id === id);

describe("settings registry", () => {
  it("declares the five sidebar groups and their pages in order", () => {
    const paneIds = SETTINGS_PANES.map((pane) => pane.id);
    const pageIds = SETTINGS_PAGES.map((page) => page.id);
    const groupIds = new Set(SETTINGS_GROUPS.map((group) => group.id));
    const assignedPaneIds = SETTINGS_PAGES.flatMap((page) => page.paneIds);

    expect(new Set(paneIds).size).toBe(paneIds.length);
    expect(new Set(pageIds).size).toBe(pageIds.length);
    expect(SETTINGS_PAGES.every((page) => groupIds.has(page.group))).toBe(true);
    expect(new Set(assignedPaneIds)).toEqual(new Set(paneIds));
    expect(assignedPaneIds).toHaveLength(paneIds.length);
    expect(SETTINGS_PANES.every((pane) => Array.isArray(pane.searchEntries))).toBe(true);
    expect(SETTINGS_GROUPS.map((group) => group.id)).toEqual(["application", "ai", "notify-input", "connection", "advanced"]);
    // 顺序本身是需求（侧栏 = 应用 / AI 与工具 / 通知与输入 / 连接 / 高级）
    const byGroup = Object.fromEntries(SETTINGS_GROUPS.map((group) => [
      group.id,
      SETTINGS_PAGES.filter((page) => page.group === group.id).map((page) => page.id),
    ]));
    expect(byGroup).toEqual({
      application: ["general", "appearance", "terminal", "ccchan"],
      ai: ["ai-tools", "privacy"],
      "notify-input": ["notifications", "voice-screenshot"],
      connection: ["proxy", "remote-access", "background-services"],
      advanced: ["performance", "disk-cleanup", "experimental", "about"],
    });
    expect(pageIds).toEqual(Object.values(byGroup).flat());
  });

  it("gives every sidebar page a distinct icon", () => {
    const icons = SETTINGS_PAGES.map((page) => page.icon);
    expect(new Set(icons).size).toBe(icons.length);
  });

  it("does not reuse one icon for two panes", () => {
    const icons = SETTINGS_PANES.map((pane) => pane.icon);
    expect(new Set(icons).size).toBe(icons.length);
  });

  it("applies desktop and platform availability from the registry", () => {
    const web = getVisibleSettingsPanes({ isMac: false, isTauri: false });
    const windowsDesktop = getVisibleSettingsPanes({ isMac: false, isTauri: true });
    const macDesktop = getVisibleSettingsPanes({ isMac: true, isTauri: true });

    const targets = (panes: SettingsPaneDefinition[]) => getSettingsCommandTargets(panes)
      .filter(({ entry }) => entry.targetSectionId.startsWith("web-access-background"));
    expect(targets(web)).toHaveLength(0);
    expect(targets(windowsDesktop)).toHaveLength(2);
    expect(targets(macDesktop)).toHaveLength(2);
    expect(web.map((pane) => pane.id)).not.toContain("wallpaper");
    expect(windowsDesktop.map((pane) => pane.id)).toContain("wallpaper");
    expect(windowsDesktop.map((pane) => pane.id)).toContain("screenshot");
    expect(macDesktop.map((pane) => pane.id)).not.toContain("screenshot");
  });

  it("keeps visible pages and command targets backed by the same pane registry", () => {
    const visiblePanes = getVisibleSettingsPanes({ isMac: false, isTauri: true });
    const visiblePages = getVisibleSettingsPages(visiblePanes);
    const visiblePaneIds = visiblePanes.map((pane) => pane.id);
    const commandPaneIds = [...new Set(
      getSettingsCommandTargets(visiblePanes).map(({ pane }) => pane.id),
    )];

    expect(commandPaneIds).toEqual(visiblePaneIds);
    // 实验性功能页没有实验项时隐藏
    expect(visiblePages.map((page) => page.id)).not.toContain("experimental");
    expect(visiblePages).toHaveLength(SETTINGS_PAGES.length - 1);
    expect(visiblePages.every((page) =>
      page.paneIds.some((paneId) => visiblePaneIds.includes(paneId))
    )).toBe(true);
  });

  it.each([
    ["general", ["general"]],
    // 外观一站式：颜色/形态/壁纸/模块入口收进独立 appearance Page
    ["appearance", ["theme", "theme-shape", "wallpaper", "modules"]],
    ["terminal", ["terminal", "quick-terminal", "shortcuts"]],
    ["ai-tools", ["ai-defaults", "cli-launchers", "agent-chat", "browser", "quick-commands"]],
    ["notifications", ["notification", "im-bridge"]],
    ["voice-screenshot", ["voice", "screenshot"]],
    ["remote-access", ["web-access"]],
    ["background-services", ["terminal-daemon", "background-services"]],
    ["performance", ["performance", "performance-records", "advanced-options"]],
    ["disk-cleanup", ["disk-cleanup"]],
    ["about", ["about", "setup-guide"]],
    ["privacy", ["privacy"]],
    ["ccchan", ["ccchan"]],
  ] as const)("orders panes inside the %s page", (pageId, paneIds) => {
    expect(getSettingsPanesForPage(pageId).map((pane) => pane.id)).toEqual(paneIds);
  });

  it("keeps the old 系统 / 设备与访问 / 使用统计 pages gone", () => {
    const pageIds: string[] = SETTINGS_PAGES.map((page) => page.id);
    for (const removed of ["system", "devices", "usage-stats", "setup-guide"]) {
      expect(pageIds).not.toContain(removed);
    }
    const paneIds: string[] = SETTINGS_PANES.map((pane) => pane.id);
    expect(paneIds).not.toContain("usage-stats");
  });

  it("trims 常规 to the basics", () => {
    const entryIds = findPane("general")?.searchEntries.map((entry) => entry.id);
    expect(entryIds).not.toContain("cli");
    expect(entryIds).not.toContain("agent-browser");
    expect(entryIds).not.toContain("system-resources");
  });

  it.each<[SettingsPaneId, Partial<SettingsPaneDefinition>]>([
    ["modules", { titleKey: "modules.title", page: "appearance" }],
    ["setup-guide", { titleKey: "setupGuide.title", page: "about" }],
    ["quick-commands", { titleKey: "quickCommands.title", page: "ai-tools", layout: "wide" }],
    ["performance", { titleKey: "performance.title", page: "performance" }],
    ["web-access", { page: "remote-access" }],
    ["background-services", { page: "background-services", availability: "tauri" }],
    ["experimental", { availability: "experimental" }],
    ["privacy", { page: "privacy", availability: "tauri" }],
    ["ccchan", { page: "ccchan" }],
  ])("declares %s pane metadata", (paneId, expected) => {
    expect(findPane(paneId)).toMatchObject(expected);
  });

  it.each<[SettingsPaneId, Partial<SettingsSearchEntry>]>([
    ["terminal", { id: "system-resources", titleKey: "showSystemResources", targetSectionId: "terminal-system-resources" }],
    ["ai-defaults", { id: "cli", titleKey: "defaultCliTool", targetSectionId: "ai-defaults-root" }],
    ["ai-defaults", { id: "agent-browser", titleKey: "agentBrowser", targetSectionId: "ai-defaults-root" }],
    ["terminal-daemon", { id: "daemon", titleKey: "terminalDaemon", targetSectionId: "terminal-daemon-root" }],
    ["advanced-options", { id: "memory-db", titleKey: "memoryDbPath", targetSectionId: "advanced-options-root" }],
    ["performance-records", { id: "records", targetSectionId: "performance-records-root" }],
    ["setup-guide", { id: "restart-onboarding", targetSectionId: "setup-guide-onboarding" }],
    ["terminal", { id: "path-links", targetSectionId: "terminal-path-links" }],
    ["terminal", { id: "task-queue", targetSectionId: "terminal-task-queue" }],
    ["terminal", { id: "inline-images", titleKey: "inlineImagesEnabled", keywordsKey: "searchKeywords.inlineImages", targetSectionId: "terminal-inline-images" }],
    ["theme", { id: "color", keywordsKey: "searchKeywords.theme", targetSectionId: "theme-color" }],
    ["theme-shape", { id: "shape", keywordsKey: "searchKeywords.themeShape", targetSectionId: "theme-shape" }],
    ["modules", { id: "placement", targetSectionId: "modules-root" }],
    ["setup-guide", { id: "workflow-checklist", keywordsKey: "searchKeywords.setupGuide", targetSectionId: "setup-guide-root" }],
    ["quick-commands", { id: "library", keywordsKey: "searchKeywords.quickCommands", targetSectionId: "quick-commands-root" }],
    ["performance", { id: "build", keywordsKey: "searchKeywords.performance" }],
    ["performance", { id: "session-priority", titleKey: "lowerSessionPriority", targetSectionId: "performance-session-policy" }],
    ["performance", { id: "keep-awake", titleKey: "performance.keepAwake", targetSectionId: "performance-session-policy" }],
    ["performance", { id: "session-cpu-weight", titleKey: "performance.sessionCpuWeight", targetSectionId: "performance-session-policy" }],
  ])("registers a %s search entry %o", (paneId, entry) => {
    expect(findPane(paneId)?.searchEntries).toContainEqual(expect.objectContaining(entry));
  });

  it("moves the session priority search entry off the terminal pane", () => {
    expect(findPane("terminal")?.searchEntries.some((entry) => entry.titleKey === "lowerSessionPriority")).toBe(false);
  });

  it.each([
    ["web-access", [
      "web-access-root",
      "web-access-device",
      "web-access-server",
      "web-access-auth",
      "web-access-network",
      "web-access-tailscale",
      "web-access-clients",
      "web-access-service",
    ]],
    // 编排器 / MCP / 后台能力从「设备与访问」拆到「后台服务」，section id 不变
    ["background-services", [
      "web-access-background",
      "web-access-background-controls",
      "web-access-orchestrator",
      "web-access-mcp",
    ]],
    ["performance", [
      "performance-build",
      "performance-codex",
      "performance-heavy-gate",
      "performance-heavy-ledger",
      "performance-session-policy",
      "performance-session-policy",
      "performance-session-policy",
      "performance-wsl-quota",
      "performance-parking",
    ]],
  ] as const)("makes every %s section searchable", (paneId, sectionIds) => {
    expect(findPane(paneId)?.searchEntries.map((entry) => entry.targetSectionId)).toEqual(sectionIds);
  });
});
