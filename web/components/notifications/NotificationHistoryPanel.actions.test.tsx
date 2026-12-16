import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useNotificationStore, type NotificationRecord } from "@/stores/useNotificationStore";

// 动作层单独有测试；这里只验历史行上的两个显式去向是否接到对的动作上。
const locateNotificationSession = vi.fn();
const focusNotificationSession = vi.fn();
const goToNotificationLayout = vi.fn();
const popOutOrFocusNotificationSession = vi.fn();
vi.mock("./notificationActions", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./notificationActions")>();
  return {
    ...actual,
    locateNotificationSession: (...args: unknown[]) => locateNotificationSession(...args),
    focusNotificationSession: (...args: unknown[]) => focusNotificationSession(...args),
    goToNotificationLayout: (...args: unknown[]) => goToNotificationLayout(...args),
    popOutOrFocusNotificationSession: (...args: unknown[]) => popOutOrFocusNotificationSession(...args),
  };
});

import NotificationHistoryPanel from "./NotificationHistoryPanel";

function record(overrides: Partial<NotificationRecord> = {}): NotificationRecord {
  return {
    id: "n1",
    kind: "turn_end",
    title: "任务完成",
    timestamp: Date.now(),
    read: false,
    sessionId: "s-1",
    ...overrides,
  };
}

function renderPanel() {
  render(
    <TooltipProvider>
      <NotificationHistoryPanel />
    </TooltipProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  locateNotificationSession.mockReturnValue({ kind: "layout", layoutName: "Layout A", paneIndex: 2 });
  goToNotificationLayout.mockResolvedValue(true);
  popOutOrFocusNotificationSession.mockResolvedValue(true);
  focusNotificationSession.mockResolvedValue(true);
  useNotificationStore.setState({ notifications: [record()], historyOpen: true });
});

afterEach(() => {
  useNotificationStore.setState({ notifications: [], activeToastIds: [], historyOpen: false });
});

describe("NotificationHistoryPanel 弹出终端 / 去布局", () => {
  it("布局内会话的行尾有两个按钮，去布局的提示带布局名 + 窗格", () => {
    renderPanel();
    expect(screen.getByRole("button", { name: "弹出终端" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "去布局：Layout A · 窗格 2" })).toBeInTheDocument();
  });

  it("点「去布局」：走 goToNotificationLayout，标已读并关面板，不触发行点击", async () => {
    renderPanel();
    fireEvent.click(screen.getByRole("button", { name: "去布局：Layout A · 窗格 2" }));
    await vi.waitFor(() => expect(useNotificationStore.getState().historyOpen).toBe(false));
    expect(goToNotificationLayout).toHaveBeenCalledWith("s-1");
    expect(focusNotificationSession).not.toHaveBeenCalled();
    expect(useNotificationStore.getState().notifications[0].read).toBe(true);
  });

  it("点「弹出终端」：走原有弹出路径", async () => {
    renderPanel();
    fireEvent.click(screen.getByRole("button", { name: "弹出终端" }));
    await vi.waitFor(() => expect(popOutOrFocusNotificationSession).toHaveBeenCalled());
    expect(popOutOrFocusNotificationSession.mock.calls[0][0]).toBe("s-1");
    expect(goToNotificationLayout).not.toHaveBeenCalled();
  });

  it("不在布局（快捷终端 / 找不到）的会话不出这两个按钮", () => {
    locateNotificationSession.mockReturnValue({ kind: "quickTerminal" });
    renderPanel();
    expect(screen.queryByRole("button", { name: "弹出终端" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /去布局/ })).not.toBeInTheDocument();
  });
});
