import "@/i18n";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { TooltipProvider } from "@/components/ui/tooltip";
import { CANVAS_STORAGE_KEY } from "@/lib/workbench/canvasLayout";
import { iso, makeSession, makeThread, needsYouThread, T0 } from "@/test/utils/workbenchFixtures";
import { resetWorkbenchStoreForTests } from "@/stores/useWorkbenchStore";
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

function renderView() {
  const props = { onOpenTerminal: vi.fn(), onShowOverview: vi.fn() };
  render(
    <TooltipProvider>
      <div style={{ width: 1200, height: 800 }}>
        <WorkbenchView {...props} />
      </div>
    </TooltipProvider>,
  );
  return props;
}

describe("WorkbenchView", () => {
  beforeEach(() => {
    localStorage.removeItem(CANVAS_STORAGE_KEY);
    resetWorkbenchStoreForTests();
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((cmd: string, args?: { id?: string; request?: { lifecycle?: string } }) => {
      if (cmd === "workbench_list_tasks") return Promise.resolve(threads);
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

  it("右键卡片：去布局 / 新建子任务 / 设为子任务 / 标记完成", async () => {
    renderView();
    const card = await screen.findByText("Write release notes");
    await act(async () => {
      fireEvent.contextMenu(card);
    });
    const menu = await screen.findByTestId("workbench-card-menu");
    expect(within(menu).getByText("去布局")).toBeInTheDocument();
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
});
