import { describe, it, expect, beforeEach, vi } from "vitest";
import {
  TERMINAL_SCROLLBACK_DEFAULT,
  TERMINAL_SCROLLBACK_MAX,
  TERMINAL_SCROLLBACK_MIN,
  normalizeTerminalScrollback,
  useSettingsStore,
} from "./useSettingsStore";
import { DEFAULT_CCCHAN_SETTINGS } from "./useCCChanStore";
import { settingsService } from "@/services";
import { createTestSettings, resetTestDataCounter } from "@/test/utils/testData";
import type { AppSettings } from "@/types";

vi.mock("@/services", () => ({
  settingsService: {
    getSettings: vi.fn(),
    updateSettings: vi.fn(),
  },
}));

describe("useSettingsStore", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetTestDataCounter();
    useSettingsStore.setState({
      settings: null,
      loading: false,
    });
  });

  describe("normalizeTerminalScrollback", () => {
    it("非法值回落默认", () => {
      expect(normalizeTerminalScrollback(undefined)).toBe(TERMINAL_SCROLLBACK_DEFAULT);
      expect(normalizeTerminalScrollback(null)).toBe(TERMINAL_SCROLLBACK_DEFAULT);
      expect(normalizeTerminalScrollback(Number.NaN)).toBe(TERMINAL_SCROLLBACK_DEFAULT);
    });

    it("越界值钳到上下限", () => {
      expect(normalizeTerminalScrollback(1)).toBe(TERMINAL_SCROLLBACK_MIN);
      expect(normalizeTerminalScrollback(9_999_999)).toBe(TERMINAL_SCROLLBACK_MAX);
    });

    it("合法值取整保留", () => {
      expect(normalizeTerminalScrollback(5000.6)).toBe(5001);
      expect(normalizeTerminalScrollback(20000)).toBe(20000);
    });
  });

  describe("loadSettings", () => {
    it("旧配置缺失的托盘设置与新用户默认值一致", async () => {
      const settings = createTestSettings();
      const general: Partial<AppSettings["general"]> = { ...settings.general };
      delete general.trayShowSessionStatus;
      delete general.trayMaxPendingEntries;
      delete general.trayTooltipSummary;
      delete general.trayConfirmQuit;
      vi.mocked(settingsService.getSettings).mockResolvedValue({ ...settings, general } as AppSettings);

      await useSettingsStore.getState().loadSettings();

      const defaults = {
        trayShowSessionStatus: true,
        trayMaxPendingEntries: 5,
        trayTooltipSummary: true,
        trayConfirmQuit: true,
      };
      expect(useSettingsStore.getState().settings?.general).toMatchObject(defaults);
      expect(useSettingsStore.getState().getDefaults().general).toMatchObject(defaults);
    });

    it("应调用 getSettings 并设置 settings", async () => {
      const mockSettings = createTestSettings();
      vi.mocked(settingsService.getSettings).mockResolvedValue(mockSettings);

      await useSettingsStore.getState().loadSettings();

      const state = useSettingsStore.getState();
      expect(state.settings).toEqual({ ...mockSettings, ccchan: DEFAULT_CCCHAN_SETTINGS });
      expect(state.settings?.cliLaunchers).toEqual({ overrides: {} });
      expect(state.settings?.accountDirs).toEqual({ clis: {} });
      expect(state.loading).toBe(false);
    });

    it("加载期间 loading 应为 true", async () => {
      vi.mocked(settingsService.getSettings).mockImplementation(
        () => new Promise((resolve) => setTimeout(() => resolve(createTestSettings()), 10))
      );

      const loadPromise = useSettingsStore.getState().loadSettings();
      expect(useSettingsStore.getState().loading).toBe(true);

      await loadPromise;
      expect(useSettingsStore.getState().loading).toBe(false);
    });

    it("旧设置缺少 localHistory 时默认开启", async () => {
      const legacySettings = createTestSettings() as unknown as Record<string, unknown>;
      delete legacySettings.localHistory;
      vi.mocked(settingsService.getSettings).mockResolvedValue(legacySettings as never);

      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().settings?.localHistory.enabled).toBe(true);
    });

    it("旧设置缺少 shape 时默认使用 soft", async () => {
      const legacySettings = createTestSettings() as unknown as {
        theme: { mode: string; shape?: string };
      };
      delete legacySettings.theme.shape;
      vi.mocked(settingsService.getSettings).mockResolvedValue(legacySettings as never);

      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().settings?.theme.shape).toBe("soft");
    });

    it("剔除已下线的迷你模式快捷键绑定，其余绑定原样保留", async () => {
      const legacySettings = createTestSettings();
      legacySettings.shortcuts.bindings = {
        ...legacySettings.shortcuts.bindings,
        "toggle-sidebar": "Ctrl+B",
        "toggle-mini-mode": "Ctrl+M",
      };
      vi.mocked(settingsService.getSettings).mockResolvedValue(legacySettings);

      await useSettingsStore.getState().loadSettings();

      const bindings = useSettingsStore.getState().settings?.shortcuts.bindings ?? {};
      expect(bindings).not.toHaveProperty("toggle-mini-mode");
      expect(bindings["toggle-sidebar"]).toBe("Ctrl+B");
    });

    it("defaults a missing task queue flag to enabled", async () => {
      const legacySettings = createTestSettings();
      delete (legacySettings.terminal as Partial<typeof legacySettings.terminal>).taskQueueEnabled;
      vi.mocked(settingsService.getSettings).mockResolvedValue(legacySettings);

      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().settings?.terminal.taskQueueEnabled).toBe(true);
    });

    it("normalizes only an invalid task queue flag", async () => {
      const settings = createTestSettings();
      (settings.terminal as unknown as { taskQueueEnabled: unknown }).taskQueueEnabled = "yes";
      settings.terminal.fontSize = 19;
      vi.mocked(settingsService.getSettings).mockResolvedValue(settings);

      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().settings?.terminal.taskQueueEnabled).toBe(true);
      expect(useSettingsStore.getState().settings?.terminal.fontSize).toBe(19);
    });

    it("加载失败时不应抛异常且 loading 恢复 false", async () => {
      const consoleSpy = vi.spyOn(console, "error").mockImplementation(() => {});
      vi.mocked(settingsService.getSettings).mockRejectedValue(
        new Error("load failed")
      );

      // loadSettings 内部 catch 了错误，不会抛出
      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().loading).toBe(false);
      expect(useSettingsStore.getState().settings).toBeNull();
      expect(consoleSpy).toHaveBeenCalled();
      consoleSpy.mockRestore();
    });
  });

  describe("saveSettings", () => {
    it.each([[0, 1], [3.6, 4], [11, 10], [NaN, 5]])(
      "保存时保留显式关闭的托盘选项并将条数 %s 归一化为 %s",
      async (input, expected) => {
        const settings = createTestSettings();
        const tray = {
          trayShowSessionStatus: false,
          trayTooltipSummary: false,
          trayConfirmQuit: false,
        };
        await useSettingsStore.getState().saveSettings({
          ...settings,
          general: { ...settings.general, ...tray, trayMaxPendingEntries: input },
        });

        expect(vi.mocked(settingsService.updateSettings).mock.calls[0][0].general)
          .toMatchObject({ ...tray, trayMaxPendingEntries: expected });
      },
    );

    it("应调用 updateSettings 并更新 settings", async () => {
      const newSettings = createTestSettings({
        theme: { mode: "light", shape: "soft" },
      });
      vi.mocked(settingsService.updateSettings).mockResolvedValue();

      await useSettingsStore.getState().saveSettings(newSettings);

      const state = useSettingsStore.getState();
      const normalizedSettings = { ...newSettings, ccchan: DEFAULT_CCCHAN_SETTINGS };
      expect(state.settings).toEqual(normalizedSettings);
      expect(settingsService.updateSettings).toHaveBeenCalledWith(normalizedSettings);
    });

    it("保存失败时应抛异常", async () => {
      const consoleSpy = vi.spyOn(console, "error").mockImplementation(() => {});
      vi.mocked(settingsService.updateSettings).mockRejectedValue(
        new Error("save failed")
      );

      await expect(
        useSettingsStore.getState().saveSettings(createTestSettings())
      ).rejects.toThrow("save failed");

      consoleSpy.mockRestore();
    });

    it("保存前把非法 shape 归一化为 soft", async () => {
      const newSettings = createTestSettings() as unknown as AppSettings;
      (newSettings.theme as { mode: string; shape: string }).shape = "glass; color: red";
      vi.mocked(settingsService.updateSettings).mockResolvedValue();

      await useSettingsStore.getState().saveSettings(newSettings);

      expect(settingsService.updateSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          theme: expect.objectContaining({ shape: "soft" }),
        }),
      );
    });
  });

  describe("getDefaults", () => {
    it("应返回完整默认设置", () => {
      const defaults = useSettingsStore.getState().getDefaults();

      expect(defaults.theme.mode).toBe("dark");
      expect(defaults.theme.shape).toBe("soft");
      expect(defaults.terminal.fontSize).toBe(15);
      expect(defaults.terminal.cursorStyle).toBe("block");
      expect(defaults.terminal.cursorBlink).toBe(false);
      expect(defaults.terminal.scrollback).toBe(5000);
      expect(defaults.terminal.themeMode).toBe("followApp");
      expect(defaults.terminal.rendererMode).toBe("auto");
      expect(defaults.terminal.autoCloseCompletedTasks).toBe(false);
      expect(defaults.terminal.showContextUsage).toBe(true);
      expect(defaults.terminal.showStatusBar).toBe(true);
      expect(defaults.terminal.taskQueueEnabled).toBe(true);
      expect(defaults.terminal.pathLinksEnabled).toBe(true);
      expect(defaults.terminal.autoAdoptDaemonSessions).toBe(true);
      expect(defaults.proxy.enabled).toBe(false);
      expect(defaults.general.language).toBe("zh-CN");
      expect(defaults.notification.enabled).toBe(true);
      expect(defaults.localHistory.enabled).toBe(true);
      expect(defaults.cliLaunchers).toEqual({ overrides: {} });
    });

    // 不写死数量：每加一个快捷键就要来改一次断言，而它并不能说明任何东西。
    // 真正要守的是「每个绑定都有非空键位」，这条加多少键都成立。
    it("每个默认快捷键都应有非空键位", () => {
      const defaults = useSettingsStore.getState().getDefaults();
      const bindings = defaults.shortcuts.bindings;
      const entries = Object.entries(bindings);
      expect(entries.length).toBeGreaterThan(0);
      const blank = entries.filter(([, combo]) => !combo || !combo.trim());
      expect(blank).toEqual([]);
    });

    it("应包含关键快捷键定义", () => {
      const defaults = useSettingsStore.getState().getDefaults();
      const bindings = defaults.shortcuts.bindings;

      expect(bindings["toggle-sidebar"]).toBe("Ctrl+B");
      expect(bindings["new-tab"]).toBe("Ctrl+T");
      expect(bindings["close-tab"]).toBe("Ctrl+W");
      expect(bindings["settings"]).toBe("Ctrl+,");
      expect(bindings["toggle-layouts"]).toBe("Ctrl+Alt+L");
      expect(bindings["split-right"]).toBe("Ctrl+\\");
      expect(bindings["focus-pane-left"]).toBe("Ctrl+Alt+Left");
      expect(bindings["focus-pane-right"]).toBe("Ctrl+Alt+Right");
      expect(bindings["focus-pane-up"]).toBe("Ctrl+Alt+Up");
      expect(bindings["focus-pane-down"]).toBe("Ctrl+Alt+Down");
      expect(bindings["voice-input"]).toBe("Ctrl+Alt+M");
      expect(bindings["switch-layout-1"]).toBe("Alt+1");
      expect(bindings["switch-layout-9"]).toBe("Alt+9");
    });
  });
});
