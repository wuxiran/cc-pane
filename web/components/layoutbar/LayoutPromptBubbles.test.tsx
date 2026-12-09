import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createPanel } from "@/lib/paneTree";
import { useTerminalStatusStore } from "@/stores";
import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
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

  it("后台布局显示上一次输入；点掉变圆点，悬停标签再展开", () => {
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
    expect(screen.getByTestId("layout-prompt-dot")).toBeTruthy();

    const tabEl = document.querySelector('[role="tab"][data-layout-id="L2"]')!;
    fireEvent.pointerOver(tabEl);
    expect(screen.getByTestId("layout-prompt-bubble")).toBeTruthy();
  });

  it("状态变了（做完）气泡重新弹出并变色", () => {
    render(<LayoutPromptBubbles layouts={[{ id: "L2", tree: layoutTree("s1") }]} onOpen={vi.fn()} />);
    act(() => {
      vi.advanceTimersByTime(500);
    });
    fireEvent.click(screen.getByTestId("layout-prompt-dismiss"));
    expect(screen.queryByTestId("layout-prompt-bubble")).toBeNull();

    act(() => {
      useTerminalStatusStore.setState({
        statusMap: new Map([["s1", { sessionId: "s1", status: "idle", lastOutputAt: 2, updatedAt: 2 }]]),
      });
      vi.advanceTimersByTime(500);
    });
    expect(screen.getByTestId("layout-prompt-bubble").dataset.tone).toBe("done");
  });
});
