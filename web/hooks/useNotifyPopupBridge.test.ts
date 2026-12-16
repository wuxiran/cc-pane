import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { ViewAggregate } from "@/stores/useTabViewStateStore";
import type { Panel, Tab, TerminalPaneLeaf } from "@/types";

const { invokeIfTauriMock, focusNotificationSession, goToNotificationLayout, popOutNotificationSession, toastErr } = vi.hoisted(() => ({
  invokeIfTauriMock: vi.fn(),
  focusNotificationSession: vi.fn(),
  goToNotificationLayout: vi.fn(),
  popOutNotificationSession: vi.fn(),
  toastErr: vi.fn(),
}));

vi.mock("@/services/runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/runtime")>()),
  isTauriRuntime: () => true,
  invokeIfTauri: invokeIfTauriMock,
}));
vi.mock("@/components/notifications/notificationActions", () => ({
  focusNotificationSession,
  goToNotificationLayout,
  popOutNotificationSession,
}));
vi.mock("@/lib/feedback", () => ({ toastErr }));

import { useNotificationStore } from "@/stores/useNotificationStore";
import { deriveWatchEntries, useNotifyPopupBridge } from "./useNotifyPopupBridge";

function agg(anyVisible: boolean): ViewAggregate {
  return { anyVisible, anyActive: false, foregroundLastSeenAt: null, lastReportedVisible: anyVisible };
}

function tab(id: string, sessionId: string): Tab {
  const leaf: TerminalPaneLeaf = { type: "leaf", id: `${id}-leaf`, sessionId };
  return {
    id, title: id, contentType: "terminal", projectId: "p", projectPath: "/tmp/p",
    sessionId, terminalRootPane: leaf, activeTerminalPaneId: leaf.id,
  } as Tab;
}

function panel(id: string, tabs: Tab[]): Panel {
  return { type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" };
}

describe("deriveWatchEntries", () => {
  it("主窗口可见 → main；弹出 → popup-<tabId>；不可见不上报；快捷终端单列", () => {
    const current = panel("p1", [tab("t1", "s1"), tab("t2", "s2"), tab("t3", "s3")]);
    const other = panel("p2", [tab("t4", "s4")]);
    const entries = deriveWatchEntries({
      aggregate: { t1: agg(true), t2: agg(false), t4: agg(true) },
      layouts: [{ id: "l1", rootPane: current }, { id: "l2", rootPane: other }],
      currentLayoutId: "l1",
      currentRootPane: current,
      poppedOutTabs: new Set(["t3"]),
      quickTerminalSessionId: "q1",
    });
    expect(entries).toEqual([
      { sessionId: "q1", windowLabel: "popup-quick-terminal" },
      { sessionId: "s1", windowLabel: "main" },
      { sessionId: "s3", windowLabel: "popup-t3" },
      { sessionId: "s4", windowLabel: "main" },
    ]);
  });

  it("当前布局用实时 rootPane 而不是布局快照", () => {
    const stale = panel("p1", [tab("t1", "old")]);
    const live = panel("p1", [tab("t1", "new")]);
    const entries = deriveWatchEntries({
      aggregate: { t1: agg(true) },
      layouts: [{ id: "l1", rootPane: stale }],
      currentLayoutId: "l1",
      currentRootPane: live,
      poppedOutTabs: new Set(),
      quickTerminalSessionId: null,
    });
    expect(entries).toEqual([{ sessionId: "new", windowLabel: "main" }]);
  });
});

describe("useNotifyPopupBridge", () => {
  const handlers = new Map<string, (event: { payload: unknown }) => void>();

  beforeEach(() => {
    handlers.clear();
    vi.clearAllMocks();
    invokeIfTauriMock.mockResolvedValue(undefined);
    focusNotificationSession.mockResolvedValue(true);
    popOutNotificationSession.mockResolvedValue(true);
    goToNotificationLayout.mockResolvedValue(true);
    vi.mocked(getCurrentWebview().listen).mockImplementation(async (name, handler) => {
      handlers.set(name, handler as (event: { payload: unknown }) => void);
      return () => { handlers.delete(name); };
    });
  });

  async function mount() {
    renderHook(useNotifyPopupBridge);
    await act(async () => {});
  }

  it("挂载即上报一次可见会话", async () => {
    await mount();
    expect(invokeIfTauriMock).toHaveBeenCalledWith("report_notify_watch_state", { entries: expect.any(Array) });
  });

  it("查看：唤起主窗口后走通知点击同一条定位路径", async () => {
    await mount();
    await act(async () => handlers.get("notify-popup:view")!({ payload: { sessionId: "s1" } }));
    expect(invokeIfTauriMock).toHaveBeenCalledWith("focus_ccchan_main");
    expect(focusNotificationSession).toHaveBeenCalledWith("s1");
  });

  it("弹出终端：成功就不再定位；弹不出退回查看", async () => {
    await mount();
    await act(async () => handlers.get("notify-popup:pop-out")!({ payload: { sessionId: "s1" } }));
    expect(popOutNotificationSession).toHaveBeenCalledWith("s1");
    expect(focusNotificationSession).not.toHaveBeenCalled();

    popOutNotificationSession.mockResolvedValue(false);
    await act(async () => handlers.get("notify-popup:pop-out")!({ payload: { sessionId: "s2" } }));
    expect(focusNotificationSession).toHaveBeenCalledWith("s2");
  });

  it("去布局：先唤起主窗口，再切布局并聚焦（不走弹出 / 不走查看）", async () => {
    await mount();
    const order: string[] = [];
    invokeIfTauriMock.mockImplementation(async (command: string) => { order.push(command); });
    goToNotificationLayout.mockImplementation(async () => { order.push("go-to-layout"); return true; });
    await act(async () => handlers.get("notify-popup:go-to-layout")!({ payload: { sessionId: "s1" } }));
    expect(goToNotificationLayout).toHaveBeenCalledWith("s1");
    expect(order.slice(order.indexOf("focus_ccchan_main"))).toEqual(["focus_ccchan_main", "go-to-layout"]);
    expect(popOutNotificationSession).not.toHaveBeenCalled();
    expect(focusNotificationSession).not.toHaveBeenCalled();
  });

  it("去布局：会话已不在任何布局时退回查看口径", async () => {
    goToNotificationLayout.mockResolvedValue(false);
    await mount();
    await act(async () => handlers.get("notify-popup:go-to-layout")!({ payload: { sessionId: "s1" } }));
    expect(focusNotificationSession).toHaveBeenCalledWith("s1");
  });

  it("弹出终端抛错：提示并退回查看", async () => {
    popOutNotificationSession.mockRejectedValue(new Error("boom"));
    await mount();
    await act(async () => handlers.get("notify-popup:pop-out")!({ payload: { sessionId: "s1" } }));
    expect(toastErr).toHaveBeenCalled();
    expect(focusNotificationSession).toHaveBeenCalledWith("s1");
  });

  it("完成时直接弹出终端：把结果回执给后端（失败由后端回退成卡片）", async () => {
    await mount();
    await act(async () => handlers.get("notify-popup:auto-pop-out")!({ payload: { cardId: "c1", sessionId: "s1" } }));
    expect(invokeIfTauriMock).toHaveBeenCalledWith("resolve_notify_popup_pop_out", { cardId: "c1", poppedOut: true });

    popOutNotificationSession.mockResolvedValue(false);
    await act(async () => handlers.get("notify-popup:auto-pop-out")!({ payload: { cardId: "c2", sessionId: "s2" } }));
    expect(invokeIfTauriMock).toHaveBeenCalledWith("resolve_notify_popup_pop_out", { cardId: "c2", poppedOut: false });
  });

  it("卡片关闭后把对应通知标已读", async () => {
    useNotificationStore.setState({
      notifications: [{ id: "n1", kind: "turn_end", title: "t", timestamp: 1, read: false }],
    });
    await mount();
    act(() => handlers.get("notify-popup:dismissed")!({ payload: ["n1"] }));
    expect(useNotificationStore.getState().notifications[0].read).toBe(true);
  });
});
