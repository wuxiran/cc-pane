import "@/i18n";
import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ReactFlowProvider } from "@xyflow/react";
import { ContextMenu, ContextMenuTrigger } from "@/components/ui/context-menu";
import { emptySheet, ALL_CANVAS_ID } from "@/lib/workbench/canvasBook";
import { makeThread } from "@/test/utils/workbenchFixtures";
import { CanvasContextMenu, type CanvasMenuHandlers, type MenuTarget } from "./CanvasContextMenu";
import type { CanvasActions } from "./useCanvasActions";
import { ZoneNode, type ZoneData } from "./ZoneNode";

function handlers(): CanvasMenuHandlers {
  const fn = () => vi.fn();
  return {
    onNewTask: fn(), onNewZone: fn(), onEditZone: fn(), onGrouped: fn(), onTidy: fn(), onFit: fn(),
    onTakeMeThere: fn(), onPopOut: fn(), onOpenDetail: fn(), onSetParent: fn(), onMarkDone: fn(),
    onReopen: fn(), onArchive: fn(), onRefreshDigest: fn(), onDelete: fn(), onMakeParent: fn(),
    onSnooze: fn(), onSplitSession: fn(), onMoveSession: fn(),
  };
}

function openMenu(target: MenuTarget, actions: Partial<CanvasActions> = {}) {
  const h = handlers();
  const sheet = emptySheet(ALL_CANVAS_ID, "", null);
  render(
    <ContextMenu>
      <ContextMenuTrigger>
        <div data-testid="trigger">canvas</div>
      </ContextMenuTrigger>
      <CanvasContextMenu target={target} threads={[]} sheet={sheet} sheets={[sheet]} actions={actions as CanvasActions} {...h} />
    </ContextMenu>,
  );
  fireEvent.contextMenu(screen.getByTestId("trigger"));
  return h;
}

describe("CanvasContextMenu 平行任务", () => {
  it("卡片菜单：新建子任务旁边有「在此工作空间新建任务」，带那张卡、不挂父任务", async () => {
    const thread = makeThread({ id: "t1", project: { path: "/repo/alpha", workspace: "ws-a" } });
    const h = openMenu({ kind: "card", thread });
    expect(await screen.findByRole("menuitem", { name: "新建子任务…" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("menuitem", { name: "在此工作空间新建任务…" }));
    expect(h.onNewTask).toHaveBeenCalledWith({ sameWorkspaceAs: thread });
  });

  it("子任务卡不能再建子任务，但可以在同一工作空间建平行任务", async () => {
    const thread = makeThread({ id: "c1", relations: { parent: "p1" } });
    const h = openMenu({ kind: "card", thread });
    expect(await screen.findByRole("menuitem", { name: "新建子任务…" })).toHaveAttribute("data-disabled");
    await userEvent.click(screen.getByRole("menuitem", { name: "在此工作空间新建任务…" }));
    expect(h.onNewTask).toHaveBeenCalledWith({ sameWorkspaceAs: thread });
  });

  it("工作空间区域菜单：在此工作空间新建任务", async () => {
    const thread = makeThread({ id: "t2" });
    const h = openMenu({ kind: "workspace", thread });
    await userEvent.click(await screen.findByRole("menuitem", { name: "在此工作空间新建任务…" }));
    expect(h.onNewTask).toHaveBeenCalledWith({ sameWorkspaceAs: thread });
  });
});

describe("CanvasContextMenu 单键快捷操作", () => {
  it("卡片菜单：每项右侧标出按键，按键直接执行并关菜单", async () => {
    const thread = makeThread({ id: "t1" });
    const h = openMenu({ kind: "card", thread });
    const detail = await screen.findByRole("menuitem", { name: "查看详情" });
    expect(detail).toHaveAttribute("aria-keyshortcuts", "I");
    expect(detail).toHaveTextContent("I");
    await userEvent.keyboard("i");
    expect(h.onOpenDetail).toHaveBeenCalledWith(thread);
    expect(screen.queryByTestId("workbench-card-menu")).not.toBeInTheDocument();
  });

  it("Delete 键删除任务", async () => {
    const thread = makeThread({ id: "t1" });
    const h = openMenu({ kind: "card", thread });
    await screen.findByTestId("workbench-card-menu");
    await userEvent.keyboard("{Delete}");
    expect(h.onDelete).toHaveBeenCalledWith(thread);
  });

  it("带修饰键的按键不触发（⌘C 之类留给系统）", async () => {
    const thread = makeThread({ id: "t1" });
    const h = openMenu({ kind: "card", thread });
    await screen.findByTestId("workbench-card-menu");
    await userEvent.keyboard("{Meta>}c{/Meta}");
    await userEvent.keyboard("{Shift>}c{/Shift}");
    expect(h.onMarkDone).not.toHaveBeenCalled();
    expect(screen.getByTestId("workbench-card-menu")).toBeInTheDocument();
  });

  it("禁用项按键不执行，菜单保持打开", async () => {
    const thread = makeThread({ id: "c1", relations: { parent: "p1" } });
    const h = openMenu({ kind: "card", thread });
    await screen.findByTestId("workbench-card-menu");
    await userEvent.keyboard("n");
    expect(h.onNewTask).not.toHaveBeenCalled();
    expect(screen.getByTestId("workbench-card-menu")).toBeInTheDocument();
  });

  it("子菜单入口：按键打开子菜单", async () => {
    const thread = makeThread({ id: "t1" });
    openMenu({ kind: "card", thread });
    await screen.findByTestId("workbench-card-menu");
    await userEvent.keyboard("l");
    expect(await screen.findByRole("menuitem", { name: "1 小时后" })).toBeInTheDocument();
  });

  it("空白处菜单：N 在这里新建，F 适应窗口", async () => {
    const h = openMenu({ kind: "pane", at: { x: 10, y: 20 } });
    await screen.findByTestId("workbench-pane-menu");
    await userEvent.keyboard("n");
    expect(h.onNewTask).toHaveBeenCalledWith({ at: { x: 10, y: 20 } });
  });

  it("区域菜单：A 整理区域", async () => {
    const arrangeZone = vi.fn();
    openMenu({ kind: "zone", zoneId: "z1", at: { x: 0, y: 0 } }, { arrangeZone });
    await screen.findByTestId("workbench-zone-menu");
    await userEvent.keyboard("a");
    expect(arrangeZone).toHaveBeenCalledWith("z1");
  });
});

describe("ZoneNode 标题栏「+」", () => {
  const renderZone = (data: ZoneData) => {
    const props = { id: "zone:ws:ws-a", data, width: 400, height: 200 } as unknown as Parameters<typeof ZoneNode>[0];
    return render(
      <ReactFlowProvider>
        <ZoneNode {...props} />
      </ReactFlowProvider>,
    );
  };

  it("点「+」在这个工作空间新建任务", () => {
    const onNewTask = vi.fn();
    renderZone({ label: "ws-a", count: 2, far: false, onNewTask });
    fireEvent.click(screen.getByRole("button", { name: "在此工作空间新建任务" }));
    expect(onNewTask).toHaveBeenCalledTimes(1);
  });

  it("没有回调就不显示「+」", () => {
    renderZone({ label: "ws-a", count: 2, far: false });
    expect(screen.queryByTestId("workbench-zone-new-task")).toBeNull();
  });
});
