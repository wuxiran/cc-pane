import { describe, expect, it } from "vitest";
import { resolveSettingsTarget } from "./settingsAliases";
import { getVisibleSettingsPanes, SETTINGS_PANES } from "./settingsRegistry";

const desktopPaneIds = new Set<string>(
  getVisibleSettingsPanes({ isMac: false, isTauri: true }).map((pane) => pane.id),
);
const known = (paneId: string) => desktopPaneIds.has(paneId);

describe("settings deep-link aliases", () => {
  it("passes current pane ids through untouched", () => {
    for (const pane of SETTINGS_PANES) {
      if (!known(pane.id)) continue;
      expect(resolveSettingsTarget({ paneId: pane.id }, known)).toEqual({ paneId: pane.id, targetSectionId: undefined });
    }
    expect(resolveSettingsTarget({ paneId: "general", targetSectionId: "general-tray" }, known))
      .toEqual({ paneId: "general", targetSectionId: "general-tray" });
  });

  it.each([
    // 设备与访问 → 后台服务（section id 不变）
    [{ paneId: "web-access", targetSectionId: "web-access-orchestrator" }, { paneId: "background-services", targetSectionId: "web-access-orchestrator" }],
    [{ paneId: "web-access", targetSectionId: "web-access-mcp" }, { paneId: "background-services", targetSectionId: "web-access-mcp" }],
    [{ paneId: "web-access", targetSectionId: "web-access-background" }, { paneId: "background-services", targetSectionId: "web-access-background" }],
    [{ paneId: "web-access", targetSectionId: "web-access-background-controls" }, { paneId: "background-services", targetSectionId: "web-access-background-controls" }],
    // 留在远程访问的段照旧
    [{ paneId: "web-access", targetSectionId: "web-access-clients" }, { paneId: "web-access", targetSectionId: "web-access-clients" }],
    [{ paneId: "web-access", targetSectionId: "web-access-root" }, { paneId: "web-access", targetSectionId: "web-access-root" }],
    // 常规页尾「高级设置」→ 性能 / 其他高级选项
    [{ paneId: "general", targetSectionId: "general-advanced" }, { paneId: "advanced-options", targetSectionId: "advanced-options-root" }],
    // 已隐藏 / 已下线的页
    [{ paneId: "experimental" }, { paneId: "performance-records", targetSectionId: undefined }],
    [{ paneId: "experimental", targetSectionId: "experimental-root" }, { paneId: "performance-records", targetSectionId: undefined }],
    [{ paneId: "system" }, { paneId: "proxy", targetSectionId: undefined }],
    [{ paneId: "devices" }, { paneId: "web-access", targetSectionId: undefined }],
  ])("maps %o to %o", (input, expected) => {
    expect(resolveSettingsTarget(input, known)).toEqual(expected);
  });

  it("drops targets that left Settings or never existed", () => {
    expect(resolveSettingsTarget({ paneId: "usage-stats" }, known)).toBeNull();
    expect(resolveSettingsTarget({ paneId: "no-such-pane" }, known)).toBeNull();
  });

  it("keeps the background-services move on Web, where that pane is hidden", () => {
    const webPaneIds = new Set<string>(getVisibleSettingsPanes({ isMac: false, isTauri: false }).map((pane) => pane.id));
    expect(resolveSettingsTarget(
      { paneId: "web-access", targetSectionId: "web-access-orchestrator" },
      (paneId) => webPaneIds.has(paneId),
    )).toEqual({ paneId: "web-access", targetSectionId: "web-access-orchestrator" });
  });
});
