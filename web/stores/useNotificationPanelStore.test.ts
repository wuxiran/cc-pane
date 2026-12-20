import { beforeEach, describe, expect, it } from "vitest";
import { useNotificationStore } from "./useNotificationStore";
import { clampOffset, closeHistoryAfterAction, useNotificationPanelStore } from "./useNotificationPanelStore";

describe("useNotificationPanelStore", () => {
  beforeEach(() => useNotificationPanelStore.setState({ pinned: false, offset: { x: 0, y: 0 } }));

  it("固定后点了去处理也不收起面板", () => {
    useNotificationStore.getState().setHistoryOpen(true);
    useNotificationPanelStore.getState().setPinned(true);
    closeHistoryAfterAction();
    expect(useNotificationStore.getState().historyOpen).toBe(true);
    useNotificationPanelStore.getState().setPinned(false);
    closeHistoryAfterAction();
    expect(useNotificationStore.getState().historyOpen).toBe(false);
  });

  it("拖出屏幕的位置收回窗口内", () => {
    const box = { width: 380, height: 500 };
    const viewport = { width: 1200, height: 800 };
    const base = { right: 12, bottom: 44 };
    expect(clampOffset({ x: -5000, y: -5000 }, box, viewport, base)).toEqual({ x: -800, y: -248 });
    expect(clampOffset({ x: 500, y: 500 }, box, viewport, base)).toEqual({ x: 4, y: 36 });
    expect(clampOffset({ x: -100, y: -50 }, box, viewport, base)).toEqual({ x: -100, y: -50 });
  });
});
