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

function openMenu(target: MenuTarget) {
  const h = handlers();
  const sheet = emptySheet(ALL_CANVAS_ID, "", null);
  render(
    <ContextMenu>
      <ContextMenuTrigger>
        <div data-testid="trigger">canvas</div>
      </ContextMenuTrigger>
      <CanvasContextMenu target={target} threads={[]} sheet={sheet} sheets={[sheet]} actions={{} as CanvasActions} {...h} />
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
