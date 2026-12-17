import "@/i18n";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { TooltipProvider } from "@/components/ui/tooltip";
import { CANVAS_STORAGE_KEY } from "@/lib/workbench/canvasLayout";
import { CANVAS_BOOK_STORAGE_KEY } from "@/lib/workbench/canvasBook";
import { resetCanvasModelSharedState } from "./canvas/useCanvasModel";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { resetWorkbenchStoreForTests, useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { useWorkbenchFilterStore } from "@/stores/useWorkbenchFilterStore";
import { EMPTY_HIDDEN } from "@/lib/workbench/hostFilter";
import type { TaskThread } from "@/types/workbench";
import WorkbenchView from "./WorkbenchView";

const mockInvoke = invoke as ReturnType<typeof vi.fn>;

const threads: TaskThread[] = [
  makeThread({ id: "l", title: "Local task", state: "running", project: { path: "/repo/app", workspace: "alpha" } }),
  makeThread({ id: "r", title: "Remote task", state: "running", project: { path: "ssh://dev@build-box/srv/api", workspace: "beta" } }),
];

function renderView() {
  render(
    <TooltipProvider>
      <div style={{ width: 1200, height: 800 }}>
        <WorkbenchView onOpenTerminal={vi.fn()} />
      </div>
    </TooltipProvider>,
  );
}

async function openFilter() {
  fireEvent.click(screen.getByTestId("workbench-filter"));
  return screen.findByTestId("workbench-filter-panel");
}

describe("工作台筛选（主机 / 工作空间 / 项目）", () => {
  beforeEach(() => {
    localStorage.removeItem(CANVAS_STORAGE_KEY);
    localStorage.removeItem(CANVAS_BOOK_STORAGE_KEY);
    useWorkbenchFilterStore.setState({ hidden: EMPTY_HIDDEN });
    resetWorkbenchStoreForTests();
    resetCanvasModelSharedState();
    mockInvoke.mockReset();
    mockInvoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "workbench_list_tasks" ? threads : []));
  });
  afterEach(() => {
    resetWorkbenchStoreForTests();
    useWorkbenchFilterStore.setState({ hidden: EMPTY_HIDDEN });
  });

  it("远程任务的卡片带主机标记，本机任务不带", async () => {
    renderView();
    expect(await screen.findByText("Remote task")).toBeInTheDocument();
    const chips = screen.getAllByTestId("workbench-card-host");
    expect(chips).toHaveLength(1);
    expect(chips[0]).toHaveTextContent("build-box");
  });

  it("取消勾选一个主机，它的卡片和计数都消失；「全部显示」恢复", async () => {
    renderView();
    expect(await screen.findByText("Remote task")).toBeInTheDocument();
    expect(screen.getByTestId("workbench-count-running")).toHaveTextContent("在跑 2");

    const panel = await openFilter();
    const hosts = within(panel).getByTestId("workbench-filter-group-host");
    fireEvent.click(within(hosts).getByRole("checkbox", { name: "dev@build-box" }));

    await waitFor(() => expect(screen.queryByText("Remote task")).not.toBeInTheDocument());
    expect(screen.getByText("Local task")).toBeInTheDocument();
    expect(screen.getByTestId("workbench-count-running")).toHaveTextContent("在跑 1");
    expect(screen.getByTestId("workbench-filter")).toHaveTextContent("已筛掉 1 个");

    fireEvent.click(within(panel).getByTestId("workbench-filter-reset"));
    expect(await screen.findByText("Remote task")).toBeInTheDocument();
    expect(screen.getByTestId("workbench-filter")).toHaveTextContent("筛选");
  });

  it("工作空间「全不选」后提示筛选后没有任务", async () => {
    renderView();
    expect(await screen.findByText("Local task")).toBeInTheDocument();
    const panel = await openFilter();
    const workspaces = within(panel).getByTestId("workbench-filter-group-workspace");
    fireEvent.click(within(workspaces).getByRole("button", { name: "全不选" }));
    expect(await screen.findByTestId("workbench-filtered-empty")).toBeInTheDocument();
    expect(screen.queryByText("Local task")).not.toBeInTheDocument();
  });

  it("要飞去的卡被筛掉了：自动清掉筛选再飞", async () => {
    useWorkbenchFilterStore.getState().toggle("host", "ssh:dev@build-box:22");
    renderView();
    expect(await screen.findByText("Local task")).toBeInTheDocument();
    expect(screen.queryByText("Remote task")).not.toBeInTheDocument();
    act(() => useWorkbenchStore.getState().requestFocus("r"));
    expect((await screen.findAllByText("Remote task")).length).toBeGreaterThan(0);
    expect(useWorkbenchFilterStore.getState().hidden.host).toEqual([]);
  });

  it("筛选设置持久化：存的是隐藏列表，坏数据被清洗", () => {
    useWorkbenchFilterStore.getState().toggle("host", "ssh:dev@build-box:22");
    const saved = JSON.parse(localStorage.getItem("cc-panes-workbench-filter") ?? "{}");
    expect(saved.state.hidden.host).toEqual(["ssh:dev@build-box:22"]);

    localStorage.setItem("cc-panes-workbench-filter", JSON.stringify({ state: { hidden: { host: ["a", 3, "a"], project: "x" } }, version: 0 }));
    void useWorkbenchFilterStore.persist.rehydrate();
    expect(useWorkbenchFilterStore.getState().hidden).toEqual({ host: ["a"], workspace: [], project: [] });
  });
});
