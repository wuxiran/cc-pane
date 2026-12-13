import { render, screen } from "@testing-library/react";
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Panel, Tab } from "@/types";
import { useLayoutGroupsStore, useLayoutUiStore, usePanesStore } from "@/stores";
import { usePaneEdgeDropStore } from "@/stores/usePaneEdgeDropStore";
import DndPaneProvider from "./DndPaneProvider";

interface CapturedDndProps {
  collisionDetection: (args: unknown) => unknown;
  onDragStart: (event: unknown) => void;
  onDragOver: (event: unknown) => void;
  onDragMove: (event: unknown) => void;
  onDragEnd: (event: unknown) => void;
  onDragCancel: () => void;
}

let dndProps: CapturedDndProps | null = null;

vi.mock("@/utils/devLogger", () => ({
  devDebugLog: vi.fn(),
}));

vi.mock("@/components/ui/toast", () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  initReactI18next: { type: "3rdParty", init: vi.fn() },
}));

vi.mock("@dnd-kit/core", () => ({
  DndContext: (props: CapturedDndProps & { children: React.ReactNode }) => {
    dndProps = props;
    return <div data-testid="dnd-context">{props.children}</div>;
  },
  DragOverlay: ({ children }: { children: React.ReactNode }) => (
    <div data-testid="drag-overlay">{children}</div>
  ),
  PointerSensor: class {},
  useSensor: vi.fn((sensor: unknown, options: unknown) => ({ sensor, options })),
  useSensors: vi.fn((...sensors: unknown[]) => sensors),
  closestCenter: vi.fn(() => []),
  rectIntersection: vi.fn(() => []),
  pointerWithin: vi.fn(() => []),
  useDndContext: vi.fn(() => ({ active: null })),
}));

function makeTab(id: string, title = id): Tab {
  return {
    id,
    title,
    contentType: "terminal",
    projectId: "proj",
    projectPath: "/tmp/proj",
    sessionId: null,
  } as Tab;
}

function makePanel(id: string, tabs: Tab[]): Panel {
  return { type: "panel", id, tabs, activeTabId: tabs[0]?.id ?? "" };
}

function dragEvent(tab: Tab, fromPaneId: string, over: { id: string; paneId: string } | null) {
  return {
    active: { id: tab.id, data: { current: { type: "tab", tab, paneId: fromPaneId } } },
    over: over
      ? { id: over.id, data: { current: { type: "tab", paneId: over.paneId } } }
      : null,
  };
}

describe("DndPaneProvider", () => {
  afterEach(() => {
    dndProps = null;
    vi.restoreAllMocks();
  });

  it("shows the dragged tab title in the overlay on drag start and hides it on cancel", () => {
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    const tab = makeTab("tab-1", "Alpha Tab");

    act(() => {
      dndProps!.onDragStart({ active: { id: tab.id, data: { current: { type: "tab", tab, paneId: "p1" } } } });
    });
    expect(screen.getByText("Alpha Tab")).toBeInTheDocument();

    act(() => {
      dndProps!.onDragCancel();
    });
    expect(screen.queryByText("Alpha Tab")).not.toBeInTheDocument();
  });

  it("reorders tabs when dropping onto another tab in the same pane", () => {
    const tabA = makeTab("tab-a");
    const tabB = makeTab("tab-b");
    const panel = makePanel("pane-1", [tabA, tabB]);
    const reorderTabs = vi.fn();
    const moveTab = vi.fn();
    usePanesStore.setState({ allPanels: () => [panel], reorderTabs, moveTab });

    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragEnd(dragEvent(tabA, "pane-1", { id: "tab-b", paneId: "pane-1" }));
    });

    expect(reorderTabs).toHaveBeenCalledWith("pane-1", 0, 1);
    expect(moveTab).not.toHaveBeenCalled();
  });

  it("moves the tab into the target layout when dropping onto a layout tab", () => {
    const tabA = makeTab("tab-a");
    const panel = makePanel("pane-1", [tabA]);
    const moveTabToLayoutPane = vi.fn();
    const moveTab = vi.fn();
    usePanesStore.setState({
      allPanels: () => [panel],
      moveTab,
      moveTabToLayoutPane,
      currentLayoutId: "layout-1",
      layouts: [
        { id: "layout-1", name: "L1" },
        { id: "layout-2", name: "L2" },
      ],
    } as never);

    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragEnd({
        active: { id: "tab-a", data: { current: { type: "tab", tab: tabA, paneId: "pane-1" } } },
        over: {
          id: "layout-2",
          data: { current: { type: "layout", layoutId: "layout-2" } },
        },
      });
    });

    // 第 4 参留空 → store 取目标布局首个 panel（传 activePaneId 可能命中 split 节点）
    expect(moveTabToLayoutPane).toHaveBeenCalledWith("pane-1", "layout-2", "tab-a");
    expect(moveTab).not.toHaveBeenCalled();
  });

  // 布局卡片矩形 left=100,width=100；指针起点 x=0，delta.x 即指针横坐标。
  function layoutDrag(active: { id: string; type: "layout" | "layout-group" }, overId: string, overType: "layout" | "layout-group", pointerX: number) {
    const data = (id: string, type: string) => type === "layout"
      ? { type, layoutId: id }
      : { type, groupId: id.replace("layout-group:", "") };
    return {
      active: { id: active.id, data: { current: data(active.id, active.type) } },
      over: { id: overId, rect: { left: 100, width: 100 }, data: { current: data(overId, overType) } },
      activatorEvent: { clientX: 0 },
      delta: { x: pointerX, y: 0 },
    };
  }

  function seedStrip(groups: Array<{ id: string; memberIds: string[]; collapsed?: boolean }>) {
    const setLayoutOrder = vi.fn();
    usePanesStore.setState({
      allPanels: () => [],
      setLayoutOrder,
      currentLayoutId: "l1",
      layouts: ["l1", "l2", "l3"].map((id) => ({ id, name: id, kind: "normal" })),
    } as never);
    useLayoutUiStore.setState({ pinnedLayoutIds: [] });
    useLayoutGroupsStore.setState({
      layoutGroupsSeeded: true,
      layoutGroups: groups.map((group) => ({ collapsed: false, ...group })),
    });
    return setLayoutOrder;
  }

  it("reorders layouts in display order when a layout card is dropped on another card's edge", () => {
    const setLayoutOrder = seedStrip([]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragEnd(layoutDrag({ id: "l1", type: "layout" }, "l2", "layout", 190));
    });
    expect(setLayoutOrder).toHaveBeenCalledWith(["l2", "l1", "l3"]);
    expect(useLayoutGroupsStore.getState().layoutGroups).toEqual([]);
  });

  it("dropping a layout on the middle of a card shows a merge hint, then creates a group", () => {
    const setLayoutOrder = seedStrip([]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    const event = layoutDrag({ id: "l3", type: "layout" }, "l1", "layout", 150);
    act(() => {
      dndProps!.onDragMove(event);
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "l1", zone: "merge" });
    act(() => {
      dndProps!.onDragEnd(event);
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toBeNull();
    expect(setLayoutOrder).toHaveBeenCalledWith(["l1", "l3", "l2"]);
    expect(useLayoutGroupsStore.getState().layoutGroups).toMatchObject([{ memberIds: ["l1", "l3"], collapsed: false }]);
  });

  it("dragging a group chip moves the whole (collapsed) group as a block", () => {
    const setLayoutOrder = seedStrip([{ id: "g", memberIds: ["l1", "l2"], collapsed: true }]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragEnd(layoutDrag({ id: "layout-group:g", type: "layout-group" }, "l3", "layout", 180));
    });
    expect(setLayoutOrder).toHaveBeenCalledWith(["l3", "l1", "l2"]);
    expect(useLayoutGroupsStore.getState().layoutGroups).toMatchObject([{ id: "g", memberIds: ["l1", "l2"], collapsed: true }]);
  });

  // dnd-kit 6.3.1 的 delta 含滚动补偿，而 over.rect 已按滚动更新：两者相加会把滚动量算两遍。
  // 命中区必须用碰撞检测拿到的 pointerCoordinates（与 over.rect 同一视口坐标系）。
  it("uses the collision pointer, not start+delta, so scrolling the strip mid-drag does not shift the zone", () => {
    const setLayoutOrder = seedStrip([]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    // 指针真实位于 l1 卡片正中（x=150）；条横向滚了 50px，delta.x 因含滚动补偿变成 200。
    const event = layoutDrag({ id: "l3", type: "layout" }, "l1", "layout", 200);
    act(() => {
      dndProps!.collisionDetection({
        active: event.active,
        pointerCoordinates: { x: 150, y: 10 },
        collisionRect: { left: 140, right: 160, top: 0, bottom: 20, width: 20, height: 20 },
        droppableContainers: [],
        droppableRects: new Map(),
      });
      dndProps!.onDragMove(event);
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "l1", zone: "merge" });
    act(() => {
      dndProps!.onDragEnd(event);
    });
    expect(setLayoutOrder).toHaveBeenCalledWith(["l1", "l3", "l2"]);
    expect(useLayoutGroupsStore.getState().layoutGroups).toMatchObject([{ memberIds: ["l1", "l3"] }]);
  });

  it("the drop hint is also updated from onDragOver (no one-frame lag when the target changes)", () => {
    seedStrip([]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragOver(layoutDrag({ id: "l3", type: "layout" }, "l1", "layout", 150));
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "l1", zone: "merge" });
  });

  it("dragging a group chip over another group's member shows the hint at that whole group's boundary", () => {
    seedStrip([{ id: "g1", memberIds: ["l1"] }, { id: "g2", memberIds: ["l2", "l3"] }]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragMove(layoutDrag({ id: "layout-group:g1", type: "layout-group" }, "l2", "layout", 110));
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "layout-group:g2", zone: "before" });
    act(() => {
      dndProps!.onDragMove(layoutDrag({ id: "layout-group:g1", type: "layout-group" }, "l2", "layout", 180));
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "l3", zone: "after" });
    // 组头右半：整组之后，同样画在组尾
    act(() => {
      dndProps!.onDragMove(layoutDrag({ id: "layout-group:g1", type: "layout-group" }, "layout-group:g2", "layout-group", 180));
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "l3", zone: "after" });
  });

  it("drag cancel clears the layout drop hint without changing order", () => {
    const setLayoutOrder = seedStrip([]);
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragMove(layoutDrag({ id: "l3", type: "layout" }, "l1", "layout", 110));
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toEqual({ overId: "l1", zone: "before" });
    act(() => {
      dndProps!.onDragCancel();
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toBeNull();
    expect(setLayoutOrder).not.toHaveBeenCalled();
  });

  it("a terminal tab over a layout card never gets a merge hint", () => {
    seedStrip([]);
    const tabA = makeTab("tab-a");
    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragMove({
        active: { id: "tab-a", data: { current: { type: "tab", tab: tabA, paneId: "pane-1" } } },
        over: { id: "l2", rect: { left: 100, width: 100 }, data: { current: { type: "layout", layoutId: "l2" } } },
        activatorEvent: { clientX: 0 },
        delta: { x: 150, y: 0 },
      });
    });
    expect(usePaneEdgeDropStore.getState().layoutHint).toBeNull();
  });

  it("moves the tab with target index when dropping onto a tab in another pane", () => {
    const tabA = makeTab("tab-a");
    const other = makePanel("pane-2", [makeTab("tab-x"), makeTab("tab-y")]);
    const moveTab = vi.fn();
    usePanesStore.setState({
      allPanels: () => [makePanel("pane-1", [tabA]), other],
      moveTab,
    });

    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragEnd(dragEvent(tabA, "pane-1", { id: "tab-y", paneId: "pane-2" }));
    });

    expect(moveTab).toHaveBeenCalledWith("pane-1", "pane-2", "tab-a", 1);
  });

  it("ignores a drop outside any target and clears the overlay", () => {
    const tab = makeTab("tab-a", "Floating");
    const moveTab = vi.fn();
    const reorderTabs = vi.fn();
    usePanesStore.setState({ allPanels: () => [], moveTab, reorderTabs });

    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragStart({ active: { id: tab.id, data: { current: { type: "tab", tab, paneId: "p1" } } } });
    });
    act(() => {
      dndProps!.onDragEnd(dragEvent(tab, "p1", null));
    });

    expect(moveTab).not.toHaveBeenCalled();
    expect(reorderTabs).not.toHaveBeenCalled();
    expect(screen.queryByText("Floating")).not.toBeInTheDocument();
  });

  // 路由判定（含落回自身、非 tab payload 的拒绝）见 paneDndRouting.test；
  // 这里只验 provider 自己的派发映射：edge → splitAndDropTab 的方向参数
  it.each([
    ["right", "right"],
    ["bottom", "down"],
  ])("splits the target pane when dropping a tab on its %s edge", (edge, direction) => {
    const tabA = makeTab("tab-a");
    const splitAndDropTab = vi.fn();
    usePanesStore.setState({
      allPanels: () => [makePanel("pane-1", [tabA]), makePanel("pane-2", [makeTab("tab-x")])],
      splitAndDropTab,
    } as never);

    render(<DndPaneProvider>{null}</DndPaneProvider>);
    act(() => {
      dndProps!.onDragEnd({
        active: { id: tabA.id, data: { current: { type: "tab", tab: tabA, paneId: "pane-1" } } },
        over: { id: `pane-edge-pane-2-${edge}`, data: { current: { type: "pane-edge", paneId: "pane-2", edge } } },
      });
    });

    expect(splitAndDropTab).toHaveBeenCalledWith("pane-2", "pane-1", "tab-a", direction);
  });
});
