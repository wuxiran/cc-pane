import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  mockTauriInvoke,
  resetTauriInvoke,
} from "@/test/utils/mockTauriInvoke";
import type { PopupTabData } from "./popupWindowService";

// 关窗确认：getByLabel 按脚本依次返回「窗口还在 / 已消失」。
const getByLabel = vi.fn();
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  WebviewWindow: { getByLabel: (...args: unknown[]) => getByLabel(...args) },
}));

const originalTauriInternals = window.__TAURI_INTERNALS__;

function createTabData(overrides: Partial<PopupTabData> = {}): PopupTabData {
  return {
    tabId: "tab-1",
    paneId: "pane-1",
    sessionId: "session-1",
    projectPath: "/tmp/project",
    title: "Terminal",
    ...overrides,
  };
}

async function importService() {
  return import("./popupWindowService");
}

describe("popupWindowService", () => {
  beforeEach(() => {
    vi.resetModules();
    resetTauriInvoke();
    window.__TAURI_INTERNALS__ = originalTauriInternals ?? {};
  });

  afterEach(() => {
    vi.useRealTimers();
    window.__TAURI_INTERNALS__ = originalTauriInternals;
  });

  describe("popOutTab", () => {
    it("应该调用 create_popup_terminal_window 并记录弹出状态", async () => {
      const service = await importService();
      const data = createTabData();
      mockTauriInvoke({ create_popup_terminal_window: undefined });

      await service.popOutTab(data);

      expect(invoke).toHaveBeenCalledWith("create_popup_terminal_window", {
        tabData: JSON.stringify(data),
        label: "popup-tab-1",
      });
      expect(service.isTabPoppedOut("tab-1")).toBe(true);
      expect(service.getPoppedTabs().get("tab-1")).toBe("popup-tab-1");
    });

    it("应该在 Web 运行时抛出仅桌面可用的错误", async () => {
      const service = await importService();
      delete window.__TAURI_INTERNALS__;

      await expect(service.popOutTab(createTabData())).rejects.toThrow(
        "only available in the desktop app",
      );
      expect(service.isTabPoppedOut("tab-1")).toBe(false);
    });
  });

  describe("markTabReclaimed", () => {
    it("应该移除弹出状态", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());

      service.markTabReclaimed("tab-1");

      expect(service.isTabPoppedOut("tab-1")).toBe(false);
      expect(service.getPoppedTabs().size).toBe(0);
    });
  });

  describe("popup generation", () => {
    it("每次弹出代号递增；带过期代号的回收不清新窗口", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());
      const first = service.getPopupGeneration("tab-1");
      service.markTabReclaimed("tab-1");
      expect(service.getPopupGeneration("tab-1")).toBeNull();
      await service.popOutTab(createTabData());
      const second = service.getPopupGeneration("tab-1");
      expect(second).not.toBe(first);

      service.markTabReclaimed("tab-1", first as number);
      expect(service.isTabPoppedOut("tab-1")).toBe(true);
      service.markTabReclaimed("tab-1", second as number);
      expect(service.isTabPoppedOut("tab-1")).toBe(false);
    });
  });

  describe("closePoppedOutTabWindow (P1-1 确认销毁)", () => {
    beforeEach(() => getByLabel.mockReset());

    it("close 后轮询到窗口消失才返回 true", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());
      const close = vi.fn().mockResolvedValue(undefined);
      const win = { close };
      getByLabel.mockResolvedValueOnce(win).mockResolvedValueOnce(win).mockResolvedValue(null);

      await expect(service.closePoppedOutTabWindow("tab-1")).resolves.toBe(true);
      expect(close).toHaveBeenCalledTimes(1);
      expect(getByLabel).toHaveBeenCalledTimes(3);
      // 只关窗不回收：归属由调用方确认后再清
      expect(service.isTabPoppedOut("tab-1")).toBe(true);
    });

    it("close 报错：返回 false（状态不明，调用方不得回收）", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());
      getByLabel.mockResolvedValue({ close: vi.fn().mockRejectedValue(new Error("nope")) });
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});

      await expect(service.closePoppedOutTabWindow("tab-1")).resolves.toBe(false);
      warn.mockRestore();
    });

    it("超时窗口仍在：返回 false", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());
      getByLabel.mockResolvedValue({ close: vi.fn().mockResolvedValue(undefined) });

      await expect(service.closePoppedOutTabWindow("tab-1", 0)).resolves.toBe(false);
    });

    it("窗口早已不在：确认缺席，返回 true", async () => {
      const service = await importService();
      getByLabel.mockResolvedValue(null);
      await expect(service.closePoppedOutTabWindow("tab-1")).resolves.toBe(true);
      expect(getByLabel).toHaveBeenCalledWith("popup-tab-1");
    });
  });

  describe("getPoppedOutSessionId / isPopupWindowAbsent", () => {
    beforeEach(() => getByLabel.mockReset());

    it("记录弹出窗口承载的会话；回收后清空", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData({ sessionId: "B" }));
      expect(service.getPoppedOutSessionId("tab-1")).toBe("B");
      service.markTabReclaimed("tab-1");
      expect(service.getPoppedOutSessionId("tab-1")).toBeNull();
    });

    it("只有查询成功且查不到才算确认缺席；查询报错不算", async () => {
      const service = await importService();
      getByLabel.mockResolvedValueOnce(null);
      await expect(service.isPopupWindowAbsent("tab-1")).resolves.toBe(true);
      getByLabel.mockResolvedValueOnce({});
      await expect(service.isPopupWindowAbsent("tab-1")).resolves.toBe(false);
      getByLabel.mockRejectedValueOnce(new Error("ipc"));
      const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
      await expect(service.isPopupWindowAbsent("tab-1")).resolves.toBe(false);
      warn.mockRestore();
    });
  });

  describe("getPoppedTabs", () => {
    it("应该返回副本，修改副本不影响内部状态", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());

      const copy = service.getPoppedTabs();
      copy.delete("tab-1");

      expect(service.isTabPoppedOut("tab-1")).toBe(true);
    });
  });

  describe("focusPoppedOutTab", () => {
    it("应该用记录的 label 调用 focus_popup_terminal_window 并返回 true", async () => {
      const service = await importService();
      mockTauriInvoke({
        create_popup_terminal_window: undefined,
        focus_popup_terminal_window: true,
      });
      await service.popOutTab(createTabData());

      const focused = await service.focusPoppedOutTab("tab-1");

      expect(focused).toBe(true);
      expect(invoke).toHaveBeenCalledWith("focus_popup_terminal_window", {
        label: "popup-tab-1",
      });
    });

    it("窗口已不存在（命令返回 false）时应返回 false", async () => {
      const service = await importService();
      mockTauriInvoke({
        create_popup_terminal_window: undefined,
        focus_popup_terminal_window: false,
      });
      await service.popOutTab(createTabData());

      expect(await service.focusPoppedOutTab("tab-1")).toBe(false);
    });

    it("未记录的 tab 应直接返回 false，不调用命令", async () => {
      const service = await importService();
      resetTauriInvoke();

      expect(await service.focusPoppedOutTab("unknown-tab")).toBe(false);
      expect(invoke).not.toHaveBeenCalled();
    });

    it("命令抛错时应吞掉并返回 false（不让通知点击炸掉）", async () => {
      const service = await importService();
      const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
      mockTauriInvoke({
        create_popup_terminal_window: undefined,
        focus_popup_terminal_window: () => {
          throw new Error("window gone");
        },
      });
      await service.popOutTab(createTabData());

      expect(await service.focusPoppedOutTab("tab-1")).toBe(false);
      errorSpy.mockRestore();
    });

    it("Web 运行时应返回 false，不调用命令", async () => {
      const service = await importService();
      mockTauriInvoke({ create_popup_terminal_window: undefined });
      await service.popOutTab(createTabData());
      delete window.__TAURI_INTERNALS__;
      resetTauriInvoke();

      expect(await service.focusPoppedOutTab("tab-1")).toBe(false);
      expect(invoke).not.toHaveBeenCalled();
    });
  });

  describe("getPopupTabData", () => {
    it("应该在首次获取到数据时直接解析返回", async () => {
      const service = await importService();
      const data = createTabData();
      mockTauriInvoke({ get_popup_tab_data: JSON.stringify(data) });

      const result = await service.getPopupTabData();

      expect(result).toEqual(data);
    });

    it("应该在 JSON 解析失败时返回 null", async () => {
      const service = await importService();
      const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
      mockTauriInvoke({ get_popup_tab_data: "{not-json" });

      const result = await service.getPopupTabData();

      expect(result).toBeNull();
      errorSpy.mockRestore();
    });

    it("应该在重试 5 次后仍无数据时返回 null", async () => {
      vi.useFakeTimers();
      const service = await importService();
      mockTauriInvoke({ get_popup_tab_data: null });

      const promise = service.getPopupTabData();
      await vi.runAllTimersAsync();
      const result = await promise;

      expect(result).toBeNull();
      expect(invoke).toHaveBeenCalledTimes(5);
    });

    it("应该在后续重试中拿到数据后返回", async () => {
      vi.useFakeTimers();
      const service = await importService();
      const data = createTabData();
      let calls = 0;
      mockTauriInvoke({
        get_popup_tab_data: () => {
          calls += 1;
          return calls < 3 ? null : JSON.stringify(data);
        },
      });

      const promise = service.getPopupTabData();
      await vi.runAllTimersAsync();
      const result = await promise;

      expect(result).toEqual(data);
      expect(calls).toBe(3);
    });

    it("应该在 Web 运行时直接返回 null", async () => {
      const service = await importService();
      delete window.__TAURI_INTERNALS__;

      const result = await service.getPopupTabData();

      expect(result).toBeNull();
      expect(invoke).not.toHaveBeenCalled();
    });
  });
});
