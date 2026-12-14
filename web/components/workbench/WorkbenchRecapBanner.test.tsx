import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Tab } from "@/types";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import WorkbenchRecapBanner, { RECAP_VISIBLE_MS } from "./WorkbenchRecapBanner";

function terminalTab(sessionId: string): Tab {
  return {
    id: `tab-${sessionId}`,
    title: "t",
    contentType: "terminal",
    projectId: "p",
    projectPath: "/repo",
    sessionId: null,
    terminalRootPane: { type: "leaf", id: "leaf", sessionId },
    activeTerminalPaneId: "leaf",
  } as unknown as Tab;
}

function showRecap() {
  useWorkbenchStore.getState().showRecap({
    taskId: "t1",
    sessionId: "pty-1",
    title: "Fix login",
    stoppedAt: "改完了 token 刷新",
    question: "要不要顺便删旧接口？",
  });
}

describe("WorkbenchRecapBanner", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    resetWorkbenchStoreForTests();
  });
  afterEach(() => vi.useRealTimers());

  it("只在含目标会话的标签上显示上次停在哪、在等你什么", () => {
    showRecap();
    const { rerender } = render(<WorkbenchRecapBanner tab={terminalTab("other")} />);
    expect(screen.queryByTestId("workbench-recap-banner")).toBeNull();
    rerender(<WorkbenchRecapBanner tab={terminalTab("pty-1")} />);
    const banner = screen.getByTestId("workbench-recap-banner");
    expect(banner).toHaveTextContent("回到「Fix login」");
    expect(banner).toHaveTextContent("停在：改完了 token 刷新");
    expect(banner).toHaveTextContent("在等你：要不要顺便删旧接口？");
  });

  it("8 秒后自动收起", () => {
    showRecap();
    render(<WorkbenchRecapBanner tab={terminalTab("pty-1")} />);
    act(() => vi.advanceTimersByTime(RECAP_VISIBLE_MS - 1));
    expect(screen.getByTestId("workbench-recap-banner")).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(2));
    expect(screen.queryByTestId("workbench-recap-banner")).toBeNull();
  });

  it("开始输入就收起，修饰键组合不算", () => {
    showRecap();
    render(<WorkbenchRecapBanner tab={terminalTab("pty-1")} />);
    act(() => void fireEvent.keyDown(window, { key: "c", metaKey: true }));
    expect(screen.getByTestId("workbench-recap-banner")).toBeInTheDocument();
    act(() => void fireEvent.keyDown(window, { key: "y" }));
    expect(screen.queryByTestId("workbench-recap-banner")).toBeNull();
  });
});
