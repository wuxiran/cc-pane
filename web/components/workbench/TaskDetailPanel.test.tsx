import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { iso, makeSession, makeThread, needsYouThread, T0 } from "@/test/utils/workbenchFixtures";
import type { TaskThread } from "@/types/workbench";
import { fitPanelToBounds, TaskDetailPanel } from "./TaskDetailPanel";

function renderPanel(thread: TaskThread, threads: TaskThread[] = [thread]) {
  const handlers = {
    onRectChange: vi.fn(),
    onClose: vi.fn(),
    onTakeMeThere: vi.fn(),
    onSelectTask: vi.fn(),
    onMarkDone: vi.fn(),
    onReopen: vi.fn(),
    onRefreshDigest: vi.fn(),
    onRename: vi.fn(),
  };
  render(
    <TooltipProvider>
      <TaskDetailPanel thread={thread} threads={threads} now={T0} rect={null} {...handlers} />
    </TooltipProvider>,
  );
  return handlers;
}

describe("TaskDetailPanel", () => {
  it("需要你：显示具体问题；带我去 / 标记完成", () => {
    const thread = needsYouThread("a", "reply", T0, {
      needsYou: { kind: "reply", question: "用方案 A 还是 B？", options: [], since: iso(T0), sessionId: "a-s", fromChild: null },
    });
    const handlers = renderPanel(thread);
    expect(screen.getByText("用方案 A 还是 B？")).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "带我去" })[0]);
    expect(handlers.onTakeMeThere).toHaveBeenCalledWith(thread);
    fireEvent.click(screen.getByRole("button", { name: "标记完成" }));
    expect(handlers.onMarkDone).toHaveBeenCalledWith(thread);
  });

  it("会话段、关系、脉络都列出来；点关系跳到那张卡", () => {
    const parent = makeThread({ id: "p", title: "Parent", relations: { children: ["c"] } });
    const thread = makeThread({
      id: "c",
      title: "Child",
      relations: { parent: "p" },
      sessions: [
        makeSession({ sessionId: "s1", range: { from: "turn:1", to: "turn:4" }, alive: true, turns: 4 }),
        makeSession({ sessionId: "s2", alive: false, turns: 2, range: { from: "turn:5", to: null } }),
      ],
      timeline: [{ at: iso(T0), kind: "goal", text: "做登录", by: "user" }],
    });
    const handlers = renderPanel(thread, [parent, thread]);
    expect(screen.getByText(/第 1–4 轮/)).toBeInTheDocument();
    expect(screen.getByText(/第 5 轮起/)).toBeInTheDocument();
    expect(screen.getByText("做登录")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Parent" }));
    expect(handlers.onSelectTask).toHaveBeenCalledWith("p");
  });

  it("点标题改名，回车提交；完成的任务显示「重新打开」", () => {
    const thread = makeThread({ title: "Old", lifecycle: "done", state: "done" });
    const handlers = renderPanel(thread);
    fireEvent.click(screen.getByRole("button", { name: "点击改名" }));
    const input = screen.getByDisplayValue("Old");
    fireEvent.change(input, { target: { value: "New name" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(handlers.onRename).toHaveBeenCalledWith(thread, "New name");
    fireEvent.click(screen.getByRole("button", { name: "重新打开" }));
    expect(handlers.onReopen).toHaveBeenCalledWith(thread);
    fireEvent.click(screen.getByRole("button", { name: "关闭详情" }));
    expect(handlers.onClose).toHaveBeenCalled();
  });

  it("显示尺寸收进容器：宽度、高度、位置都不超出；没量到容器原样返回", () => {
    const saved = { x: 900, y: 600, width: 360, height: 520 };
    expect(fitPanelToBounds(saved, null)).toEqual(saved);
    expect(fitPanelToBounds(saved, { width: 279, height: 400 })).toEqual({ x: 0, y: 0, width: 279, height: 400 });
    expect(fitPanelToBounds({ x: 10, y: 20, width: 200, height: 300 }, { width: 1000, height: 800 }))
      .toEqual({ x: 10, y: 20, width: 200, height: 300 });
  });

  it("窄容器（右侧面板）里打开：面板收窄到容器宽、挪回可见区，存下的尺寸不被改写", () => {
    const width = vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(279);
    const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(700);
    const handlers = {
      onRectChange: vi.fn(),
      onClose: vi.fn(),
      onTakeMeThere: vi.fn(),
      onSelectTask: vi.fn(),
      onMarkDone: vi.fn(),
      onReopen: vi.fn(),
      onRefreshDigest: vi.fn(),
      onRename: vi.fn(),
    };
    try {
      render(
        <TooltipProvider>
          <div>
            <TaskDetailPanel thread={makeThread()} threads={[]} now={T0} rect={{ x: 900, y: 72, width: 420, height: 520 }} {...handlers} />
          </div>
        </TooltipProvider>,
      );
      const panel = screen.getByTestId("workbench-detail-panel");
      expect(panel.style.width).toBe("279px");
      expect(panel.style.left).toBe("0px");
      expect(panel.style.maxWidth).toBe("279px");
      expect(handlers.onRectChange).not.toHaveBeenCalled();
    } finally {
      width.mockRestore();
      height.mockRestore();
    }
  });
});
