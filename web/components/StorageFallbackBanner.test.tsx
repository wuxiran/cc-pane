import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import i18n from "@/i18n";
import StorageFallbackBanner from "./StorageFallbackBanner";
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
});
