import { act, fireEvent, render, screen } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import StorageFallbackBanner, {
  STORAGE_HEALTH_MAX_ATTEMPTS,
  STORAGE_HEALTH_RETRY_BASE_MS,
} from "./StorageFallbackBanner";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";

describe("StorageFallbackBanner", () => {
  beforeEach(() => {
    resetTauriInvoke();
  });

  it("存储退回内存库时显示带路径和错误的常驻告警", async () => {
    mockTauriInvoke({
      get_storage_health: {
        degraded: true,
        fallbacks: [
          { component: "database", path: "/data/data.db", error: "database is locked" },
          { component: "memory", path: "/data/memory.db", error: "permission denied" },
        ],
      },
    });

    render(<StorageFallbackBanner />);

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("/data/data.db");
    expect(alert.textContent).toContain("database is locked");
    expect(alert.textContent).toContain("/data/memory.db");
    expect(alert.textContent).toContain("permission denied");
    const title = i18n.t("common:storageFallback.title");
    expect(title).not.toContain("storageFallback");
    expect(alert.textContent).toContain(title);
    expect(alert.textContent).toContain(i18n.t("common:storageFallback.component.memory"));
  });

  it("没有关闭叉，只能点确认按钮收起", async () => {
    mockTauriInvoke({
      get_storage_health: {
        degraded: true,
        fallbacks: [{ component: "memory", path: "/m.db", error: "boom" }],
      },
    });

    render(<StorageFallbackBanner />);
    const alert = await screen.findByRole("alert");
    const buttons = alert.querySelectorAll("button");
    expect(buttons).toHaveLength(1);

    fireEvent.click(buttons[0]);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("存储正常时不渲染", async () => {
    mockTauriInvoke({ get_storage_health: { degraded: false, fallbacks: [] } });
    const { container } = render(<StorageFallbackBanner />);
    await Promise.resolve();
    await Promise.resolve();
    expect(container).toBeEmptyDOMElement();
  });

  it("按组件说明丢什么：只有记忆库降级时只说记忆，不提数据库记录", async () => {
    mockTauriInvoke({
      get_storage_health: {
        degraded: true,
        fallbacks: [{ component: "memory", path: "/m.db", error: "boom" }],
      },
    });

    render(<StorageFallbackBanner />);
    const alert = await screen.findByRole("alert");
    const memoryLoss = i18n.t("common:storageFallback.loss.memory");
    const databaseLoss = i18n.t("common:storageFallback.loss.database");
    expect(memoryLoss).not.toContain("storageFallback");
    expect(databaseLoss).not.toContain("storageFallback");
    expect(alert.textContent).toContain(memoryLoss);
    expect(alert.textContent).not.toContain(databaseLoss);
  });

  it("主库降级时说明数据库记录不保存，文案不声称项目文件会丢", async () => {
    mockTauriInvoke({
      get_storage_health: {
        degraded: true,
        fallbacks: [{ component: "database", path: "/d.db", error: "locked" }],
      },
    });

    render(<StorageFallbackBanner />);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(i18n.t("common:storageFallback.loss.database"));
    expect(alert.textContent).not.toContain(i18n.t("common:storageFallback.loss.memory"));
    for (const lng of ["zh-CN", "en"]) {
      const impact = i18n.t("common:storageFallback.impact", { lng });
      expect(impact).not.toMatch(/所有改动|Everything you change/);
    }
  });

  describe("健康查询失败", () => {
    let errorSpy: ReturnType<typeof vi.spyOn>;
    let warnSpy: ReturnType<typeof vi.spyOn>;
    beforeEach(() => {
      vi.useFakeTimers();
      errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
      warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    });
    afterEach(() => {
      vi.useRealTimers();
      errorSpy.mockRestore();
      warnSpy.mockRestore();
    });

    it("退避重试，之后成功就显示", async () => {
      let calls = 0;
      mockTauriInvoke({
        get_storage_health: () => {
          calls += 1;
          if (calls < STORAGE_HEALTH_MAX_ATTEMPTS) throw new Error("not ready");
          return { degraded: true, fallbacks: [{ component: "memory", path: "/m.db", error: "boom" }] };
        },
      });

      render(<StorageFallbackBanner />);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(calls).toBe(1);
      expect(screen.queryByRole("alert")).toBeNull();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(STORAGE_HEALTH_RETRY_BASE_MS);
      });
      expect(calls).toBe(2);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(STORAGE_HEALTH_RETRY_BASE_MS * 2);
      });
      expect(calls).toBe(3);
      expect(screen.getByRole("alert")).toBeTruthy();
      expect(errorSpy).not.toHaveBeenCalled();
    });

    it("重试次数用尽后保持隐藏并记 error 日志，不再继续请求", async () => {
      const mockInvoke = vi.mocked(invoke);
      mockInvoke.mockImplementation(() => Promise.reject(new Error("ipc down")));

      const { container } = render(<StorageFallbackBanner />);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(60_000);
      });
      expect(mockInvoke).toHaveBeenCalledTimes(STORAGE_HEALTH_MAX_ATTEMPTS);
      expect(container).toBeEmptyDOMElement();
      expect(errorSpy).toHaveBeenCalledTimes(1);
      expect(String(errorSpy.mock.calls[0][0])).toContain("[storage-health]");
    });
  });
});
