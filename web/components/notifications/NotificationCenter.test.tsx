import "@/i18n";
import { act, render, screen } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useNotificationPreferencesStore } from "@/stores/useNotificationPreferencesStore";
import { useNotificationStore, type NotificationRecord } from "@/stores/useNotificationStore";

vi.mock("@/components/update/UpdateNotification", () => ({ default: () => null }));

import NotificationCenter from "./NotificationCenter";

function record(id: string, overrides: Partial<NotificationRecord> = {}): NotificationRecord {
  return { id, kind: "waiting_input", title: `title-${id}`, timestamp: Date.now(), read: false, ...overrides };
}

beforeEach(() => {
  useNotificationStore.setState({ notifications: [], activeToastIds: [], historyOpen: false });
  useNotificationPreferencesStore.setState({ ready: true, preferences: { layoutSounds: {}, sessionSnoozes: {} } });
});

// 用 askInput 类（闸门几乎全放行），避免启动宽限期等闸门因素干扰本用例。
it("已由独立卡片窗口接手的通知不再在主窗口弹 toast，但仍留在历史里", () => {
  render(<TooltipProvider><NotificationCenter /></TooltipProvider>);
  act(() => {
    useNotificationStore.getState().add(record("plain"));
    useNotificationStore.getState().add(record("popup", { popupDelivered: true }));
  });

  expect(screen.getByTestId("notification-card-plain")).toBeInTheDocument();
  expect(screen.queryByTestId("notification-card-popup")).not.toBeInTheDocument();
  expect(useNotificationStore.getState().notifications.map((n) => n.id)).toEqual(["popup", "plain"]);
});

it("开始静音时收起已经弹着的卡片，历史保持未读", () => {
  render(<TooltipProvider><NotificationCenter /></TooltipProvider>);
  act(() => useNotificationStore.getState().add(record("plain")));
  expect(screen.getByTestId("notification-card-plain")).toBeInTheDocument();

  act(() => useNotificationPreferencesStore.setState({
    preferences: { layoutSounds: {}, sessionSnoozes: {}, globalPauseUntil: Date.now() + 60_000 },
  }));
  expect(screen.queryByTestId("notification-card-plain")).not.toBeInTheDocument();
  expect(useNotificationStore.getState().notifications[0].read).toBe(false);
});
