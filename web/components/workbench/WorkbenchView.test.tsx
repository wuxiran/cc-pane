import "@/i18n";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { TooltipProvider } from "@/components/ui/tooltip";
import { CANVAS_STORAGE_KEY } from "@/lib/workbench/canvasLayout";
import { resetCanvasModelSharedState } from "./canvas/useCanvasModel";
import { CANVAS_BOOK_STORAGE_KEY } from "@/lib/workbench/canvasBook";
import { iso, makeSession, makeThread, needsYouThread, T0 } from "@/test/utils/workbenchFixtures";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { TaskThread } from "@/types/workbench";
import WorkbenchView from "./WorkbenchView";

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

const threads: TaskThread[] = [
  needsYouThread("a", "reply", T0, { title: "Fix login flow" }),
  makeThread({
    id: "b",
    title: "Write release notes",
    state: "running",
    relations: { follows: "a", split: { at: "turn:3", how: "system", why: "/clear" } },
    sessions: [makeSession({ sessionId: "a-s", range: { from: "turn:3", to: null }, joinedAt: iso(T0 + 1000) })],
  }),
];

function renderView(compact = false) {
  const props = { onOpenTerminal: vi.fn(), onShowOverview: vi.fn() };
  render(
    <TooltipProvider>
      <div style={{ width: 1200, height: 800 }}>
        <WorkbenchView {...props} compact={compact} />
      </div>
    </TooltipProvider>,
  );
  return props;
}

describe("WorkbenchView", () => {
  beforeEach(() => {
    localStorage.removeItem(CANVAS_STORAGE_KEY);
    localStorage.removeItem(CANVAS_BOOK_STORAGE_KEY);
    resetWorkbenchStoreForTests();
    resetCanvasModelSharedState();
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((cmd: string, args?: { id?: string; request?: { lifecycle?: string } }) => {
      if (cmd === "workbench_list_tasks") return Promise.resolve(threads);
      if (cmd === "workbench_split_session") {
        return Promise.resolve(makeThread({ id: "split", title: "Write release notes（续）", relations: { follows: "b" } }));
      }
      if (cmd === "workbench_update_task") {
        const thread = threads.find((item) => item.id === args?.id)!;
        return Promise.resolve({ ...thread, lifecycle: args?.request?.lifecycle ?? thread.lifecycle });
      }
      return Promise.resolve([]);
    });
  });
  afterEach(() => resetWorkbenchStoreForTests());

  it("用后端真实数据画卡片与计数；三个视图可切换", async () => {
    const props = renderView();
    expect(await screen.findByText("Fix login flow")).toBeInTheDocument();
    expect(screen.getByText("Write release notes")).toBeInTheDocument();
    expect(screen.getByTestId("workbench-count-needsYou")).toHaveTextContent("需要你 1");
    expect(screen.getByTestId("workbench-count-running")).toHaveTextContent("在跑 1");
    expect(screen.getByTestId("workbench-canvas-toolbar")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "时间线" }));
    expect(await screen.findByTestId("workbench-timeline")).toBeInTheDocument();
    expect(screen.getAllByTestId("workbench-timeline-lane")).toHaveLength(1);

    fireEvent.click(screen.getByRole("tab", { name: "切换图" }));
    const row = await screen.findByTestId("workbench-switch-row");
    expect(within(row).getByText("合并回去")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("workbench-show-overview"));
    expect(props.onShowOverview).toHaveBeenCalled();
  });

  it("画布缩放层里不用 opacity / transform 动画（WebKit 会把整层画糊）", async () => {
    renderView();
    await screen.findByText("Write release notes");
    const viewport = document.querySelector(".react-flow__viewport")!;
    expect(viewport.querySelectorAll('[class*="animate-"]')).toHaveLength(0);
    const running = screen.getAllByTestId("workbench-card-dot").filter((dot) => dot.classList.contains("workbench-dot-pulse"));
    expect(running).toHaveLength(1);
  });

  it("画布上滚轮 = 缩放（不是平移）", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    const canvas = screen.getByTestId("workbench-canvas");
    const scale = () => Number(/scale\(([\d.]+)\)/.exec(canvas.querySelector<HTMLElement>(".react-flow__viewport")!.style.transform)![1]);
    const before = scale();
    fireEvent.wheel(canvas.querySelector(".react-flow__pane")!, { deltaY: 120 });
    await waitFor(() => expect(scale()).toBeLessThan(before));
  });

  it("右键卡片：去布局 / 新建子任务 / 设为子任务 / 标记完成", async () => {
    renderView();
    const card = await screen.findByText("Write release notes");
    await act(async () => {
      fireEvent.contextMenu(card);
    });
    const menu = await screen.findByTestId("workbench-card-menu");
    expect(within(menu).getByText("去布局")).toBeInTheDocument();
    expect(within(menu).getByText("弹出终端")).toBeInTheDocument();
    expect(within(menu).getByText("新建子任务…")).toBeInTheDocument();
    expect(within(menu).getByText("设为子任务")).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(within(menu).getByText("标记完成"));
    });
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("workbench_update_task", { id: "b", request: { lifecycle: "done" } }),
    );
  });

  it("右键空白处新建任务；点卡片打开详情浮层", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    fireEvent.click(screen.getByText("Fix login flow"));
    expect(await screen.findByTestId("workbench-detail-panel")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /新任务/ }));
    expect(await screen.findByTestId("workbench-new-task-dialog")).toBeInTheDocument();
  });

  it("多选：全选后浮出工具条，绑定成组出现区域框，⌘Z 撤回", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    const canvas = screen.getByTestId("workbench-canvas");
    act(() => {
      fireEvent.keyDown(canvas, { key: "a", metaKey: true });
    });
    const toolbar = await screen.findByTestId("workbench-selection-toolbar");
    expect(within(toolbar).getByText("已选 2 张")).toBeInTheDocument();
    act(() => {
      fireEvent.click(within(toolbar).getByRole("button", { name: "绑定成组" }));
    });
    expect(await screen.findByTestId("workbench-frame")).toBeInTheDocument();
    expect(screen.getAllByTestId("workbench-card-bound")).toHaveLength(2);

    await act(async () => {
      fireEvent.keyDown(canvas, { key: "z", metaKey: true });
    });
    await waitFor(() => expect(screen.queryByTestId("workbench-frame")).not.toBeInTheDocument());
  });

  it("选中的卡不在画布上了就不再算选中：右键仍是单卡菜单", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    act(() => {
      fireEvent.keyDown(screen.getByTestId("workbench-canvas"), { key: "a", metaKey: true });
    });
    await screen.findByTestId("workbench-selection-toolbar");
    act(() => {
      useWorkbenchStore.setState((state) => ({ threads: state.threads.filter((item) => item.id !== "a") }));
    });
    await waitFor(() => expect(screen.queryByText("Fix login flow")).not.toBeInTheDocument());
    await act(async () => {
      fireEvent.contextMenu(screen.getByText("Write release notes"));
    });
    expect(await screen.findByTestId("workbench-card-menu")).toBeInTheDocument();
  });

  it("画布多标签：新建的画布是空的，加到画布后出现；关闭进回收站", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    expect(screen.getByTestId("workbench-canvas-tab-all")).toHaveTextContent("全部任务");

    // 右键卡片 → 加到画布 → 新画布（以卡片标题命名，并切过去）
    await act(async () => {
      fireEvent.contextMenu(screen.getByText("Write release notes"));
    });
    const menu = await screen.findByTestId("workbench-card-menu");
    expect(within(menu).getByText("加到画布")).toBeInTheDocument();
    expect(within(menu).queryByText("从这张画布移出")).not.toBeInTheDocument();

    fireEvent.pointerDown(screen.getByTestId("workbench-canvas-add"), { button: 0, ctrlKey: false });
    await act(async () => {
      fireEvent.click(await screen.findByText("新建画布"));
    });
    await waitFor(() => expect(screen.getByTestId("workbench-empty")).toHaveTextContent("这张画布还是空的"));
    expect(screen.queryByText("Fix login flow")).not.toBeInTheDocument();
  });

  it("底部栏：画布历史、小地图开关、快捷键说明", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    fireEvent.click(screen.getByTestId("workbench-history-button"));
    expect(await screen.findByTestId("workbench-history-empty")).toHaveTextContent("这张画布还没有改动");
    fireEvent.click(screen.getByTestId("workbench-history-button"));

    const canvas = screen.getByTestId("workbench-canvas");
    act(() => {
      fireEvent.keyDown(canvas, { key: "m" });
    });
    expect(screen.getByTestId("workbench-minimap-toggle")).toHaveAttribute("aria-pressed", "true");
    act(() => {
      fireEvent.keyDown(canvas, { key: "?" });
    });
    expect(await screen.findByTestId("workbench-shortcuts-help")).toHaveTextContent("选中的卡绑定成组");
    act(() => {
      fireEvent.keyDown(canvas, { key: "Escape" });
    });
    await waitFor(() => expect(screen.queryByTestId("workbench-shortcuts-help")).not.toBeInTheDocument());
  });

  it("右键卡片：稍后提醒、从当前会话拆出新任务、把会话移到任务", async () => {
    renderView();
    await act(async () => {
      fireEvent.contextMenu(await screen.findByText("Write release notes"));
    });
    const menu = await screen.findByTestId("workbench-card-menu");
    expect(within(menu).getByTestId("workbench-menu-snooze")).toHaveTextContent("稍后提醒");
    expect(within(menu).getByTestId("workbench-menu-move-session")).toHaveTextContent("把会话移到任务…");
    await act(async () => {
      fireEvent.click(within(menu).getByTestId("workbench-menu-split"));
    });
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("workbench_split_session", {
        taskId: "b",
        sessionId: "a-s",
        title: "Write release notes（续）",
      }),
    );
  });

  it("稍后提醒：1 小时后 → 发 snoozeUntil，卡上出现提醒时间", async () => {
    let current = threads;
    mockInvoke.mockImplementation((cmd: string, args?: { id?: string; request?: { snoozeUntil?: string | null } }) => {
      if (cmd === "workbench_list_tasks") return Promise.resolve(current);
      if (cmd === "workbench_update_task") {
        const next = { ...current.find((item) => item.id === args?.id)!, snoozeUntil: args?.request?.snoozeUntil ?? null };
        current = current.map((item) => (item.id === next.id ? next : item));
        return Promise.resolve(next);
      }
      return Promise.resolve([]);
    });
    renderView();
    await act(async () => {
      fireEvent.contextMenu(await screen.findByText("Write release notes"));
    });
    const menu = await screen.findByTestId("workbench-card-menu");
    await act(async () => {
      fireEvent.click(within(menu).getByTestId("workbench-menu-snooze"));
    });
    await act(async () => {
      fireEvent.click(await screen.findByText("1 小时后"));
    });
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("workbench_update_task", {
        id: "b",
        request: { snoozeUntil: expect.any(String) },
      }),
    );
    expect(await screen.findByTestId("workbench-card-snoozed")).toHaveTextContent("提醒");
  });

  it("外部请求带视图：切到切换图并选中那张卡（自动切段提示「看切换图」）", async () => {
    renderView();
    await screen.findByText("Fix login flow");
    act(() => useWorkbenchStore.getState().requestFocus("b", "switch"));
    expect(await screen.findByTestId("workbench-switch-row")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "切换图" })).toHaveAttribute("aria-selected", "true");
  });

  it("右侧面板（紧凑）不沿用首页存下的相机（每次挂载 fitView）", async () => {
    const saved = { version: 1, positions: {}, viewport: { x: 5000, y: 0, zoom: 1 }, panel: null };
    localStorage.setItem(CANVAS_STORAGE_KEY, JSON.stringify(saved));
    renderView(true);
    await screen.findByText("Fix login flow");
    const viewport = document.querySelector(".react-flow__viewport") as HTMLElement;
    expect(viewport.style.transform).not.toContain("5000");
  });

  it("首页（宽）照常恢复存下的相机", async () => {
    const saved = { version: 1, positions: {}, viewport: { x: 5000, y: 0, zoom: 1 }, panel: null };
    localStorage.setItem(CANVAS_STORAGE_KEY, JSON.stringify(saved));
    renderView();
    await screen.findByText("Fix login flow");
    const viewport = document.querySelector(".react-flow__viewport") as HTMLElement;
    expect(viewport.style.transform).toContain("5000");
  });
});
