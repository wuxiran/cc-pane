import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createPanel } from "@/lib/paneTree";
import { useActivityBarStore, useTerminalStatusStore } from "@/stores";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import { useNotificationStore } from "@/stores/useNotificationStore";
import type { Tab } from "@/types";
import LayoutPromptBubbles from "./LayoutPromptBubbles";

function layoutTree(sessionId: string) {
  const root = createPanel();
  const tab: Tab = { id: "t1", title: "t1", contentType: "terminal", projectId: "p", projectPath: "/w", sessionId };
  root.tabs = [tab];
  return root;
}

describe("LayoutPromptBubbles", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    useActivityBarStore.setState({ appViewMode: "panes" });
    const tabEl = document.createElement("button");
    tabEl.setAttribute("role", "tab");
    tabEl.dataset.layoutId = "L2";
    tabEl.getBoundingClientRect = () => ({ left: 100, right: 260, top: 0, bottom: 44, width: 160, height: 44, x: 100, y: 0, toJSON: () => ({}) });
    document.body.appendChild(tabEl);
    useSessionPromptStore.setState({ prompts: { s1: "把登录页改成扫码" }, liveAt: {}, unseen: {}, dismissed: {} });
    useTerminalStatusStore.setState({
      statusMap: new Map([["s1", { sessionId: "s1", status: "thinking", lastOutputAt: 1, updatedAt: 1 }]]),
    });
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    document.querySelectorAll('[role="tab"][data-layout-id]').forEach((el) => el.remove());
  });

  it("后台布局显示上一次输入；点掉就整个收起、不留圆点，悬停标签再展开", () => {
    const onOpen = vi.fn();
    render(<LayoutPromptBubbles layouts={[{ id: "L2", tree: layoutTree("s1") }]} onOpen={onOpen} />);
    act(() => {
      vi.advanceTimersByTime(500);
    });

    const bubble = screen.getByTestId("layout-prompt-bubble");
    expect(bubble.dataset.tone).toBe("running");
    expect(bubble.textContent).toContain("把登录页改成扫码");

    fireEvent.click(screen.getByText("把登录页改成扫码"));
    expect(onOpen).toHaveBeenCalledWith("L2", "s1");

    fireEvent.click(screen.getByTestId("layout-prompt-dismiss"));
    expect(screen.queryByTestId("layout-prompt-bubble")).toBeNull();
    expect(screen.getByTestId("layout-prompt-bubbles").childElementCount).toBe(0);

    const tabEl = document.querySelector('[role="tab"][data-layout-id="L2"]')!;
    fireEvent.pointerOver(tabEl);
    expect(screen.getByTestId("layout-prompt-bubble")).toBeTruthy();
  });

  it("不在分屏终端界面（首页 / 工作台）时不浮气泡", () => {
    useActivityBarStore.setState({ appViewMode: "home" });
    render(<LayoutPromptBubbles layouts={[{ id: "L2", tree: layoutTree("s1") }]} onOpen={vi.fn()} />);
    act(() => {
      vi.advanceTimersByTime(500);
    });
    expect(screen.queryByTestId("layout-prompt-bubble")).toBeNull();
  });

  it("做完了不在布局条上留绿框（改到通知面板）", () => {
    render(<LayoutPromptBubbles layouts={[{ id: "L2", tree: layoutTree("s1") }]} onOpen={vi.fn()} />);
    act(() => {
      vi.advanceTimersByTime(500);
    });
    expect(screen.getByTestId("layout-prompt-bubble").dataset.tone).toBe("running");

    act(() => {
      useTerminalStatusStore.setState({
        statusMap: new Map([["s1", { sessionId: "s1", status: "idle", lastOutputAt: 2, updatedAt: 2 }]]),
      });
      vi.advanceTimersByTime(500);
    });
    expect(useSessionPromptStore.getState().unseen.s1).toBe("done");
    expect(screen.queryByTestId("layout-prompt-bubble")).toBeNull();
  });

  it("等你输入时写出在等什么；没有原话时状态只写一遍", () => {
    useSessionPromptStore.setState({ prompts: {} });
    useTerminalStatusStore.setState({
      statusMap: new Map([["s1", { sessionId: "s1", status: "waitingInput", lastOutputAt: 1, updatedAt: 1 }]]),
    });
    useNotificationStore.setState({ notifications: [] });
    render(<LayoutPromptBubbles layouts={[{ id: "L2", tree: layoutTree("s1") }]} onOpen={vi.fn()} />);
    act(() => {
      vi.advanceTimersByTime(500);
    });
    fireEvent.pointerOver(document.querySelector('[role="tab"][data-layout-id="L2"]')!);
    expect(screen.getByTestId("layout-prompt-bubble").textContent).toBe("等你输入");

    act(() => {
      useNotificationStore.setState({
        notifications: [
          { id: "n", kind: "waiting_input", title: "x", body: "Update available · 1 → 2", sessionId: "s1", timestamp: 1, read: false },
        ],
      });
    });
    expect(screen.getByTestId("layout-prompt-bubble").textContent).toBe("Update available · 1 → 2等你输入");
    useNotificationStore.setState({ notifications: [] });
  });
});
