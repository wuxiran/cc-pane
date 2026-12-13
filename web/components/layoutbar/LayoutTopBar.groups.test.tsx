import "@/i18n";
import type { ReactElement } from "react";
import { fireEvent, render as rtlRender, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import DndPaneProvider from "@/components/panes/DndPaneProvider";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createPanel } from "@/lib/paneTree";
import {
  useActivityBarStore,
  useLayoutGroupsStore,
  useLayoutUiStore,
  usePanesStore,
  useTerminalStatusStore,
  useWorkspacesStore,
} from "@/stores";
import type { LayoutEntry } from "@/types";
import LayoutTopBar from "./LayoutTopBar";
import { useLayoutGroupSync } from "./layoutGroupCommands";

vi.mock("@/components/ui/toast", () => ({ toast: { success: vi.fn(), info: vi.fn(), error: vi.fn() } }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ WebviewWindow: { getByLabel: vi.fn() } }));

// 分组同步在应用里由 MainViewSwitcher 常驻挂载，这里一并挂上。
function GroupSync({ children }: { children: ReactElement }) {
  useLayoutGroupSync();
  return children;
}

// 用真实的 DndPaneProvider（8px 激活距离）：组头 / 卡片的点击不会被当成拖拽。
const render = (ui: ReactElement) =>
  rtlRender(<TooltipProvider><DndPaneProvider><GroupSync>{ui}</GroupSync></DndPaneProvider></TooltipProvider>);

function layout(id: string, name: string, workspaceName?: string): LayoutEntry {
  const rootPane = createPanel();
  return { id, name, kind: "normal", rootPane, activePaneId: rootPane.id, workspaceName };
}

beforeEach(() => {
  const layouts = [
    layout("l1", "前端主屏", "frontend"),
    layout("l2", "独立", undefined),
    layout("l3", "前端调试", "frontend"),
    layout("l4", "前端测试", "frontend"),
  ];
  usePanesStore.setState({
    layouts,
    rootPane: layouts[1].rootPane,
    activePaneId: layouts[1].activePaneId,
    currentLayoutId: "l2",
    closedTabs: [],
    poppedOutTabs: new Set<string>(),
  });
  useActivityBarStore.setState({ appViewMode: "panes" });
  useLayoutUiStore.setState({
    switcherMode: "topbar",
    layoutBarDensity: "comfortable",
    collapsedLayoutGroups: [],
    pinnedLayoutIds: [],
    pinnedLayoutSide: "left",
  });
  useLayoutGroupsStore.setState({ layoutGroups: [], layoutGroupsSeeded: false });
  useTerminalStatusStore.setState({ statusMap: new Map() });
  useWorkspacesStore.setState({
    workspaces: [{ id: "w1", name: "frontend", alias: "前端", color: "cyan", createdAt: "2026-11-01", projects: [] }],
  });
});

const groups = () => useLayoutGroupsStore.getState().layoutGroups;

function tabNames() {
  return screen.getAllByRole("tab").map((tab) => tab.getAttribute("data-layout-id"));
}

describe("布局条手动分组", () => {
  it("首次加载从工作空间自动分组播种；同组布局排在一起，点组头折叠成一叠卡片，再点弹出列表可切换或展开", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    expect(tabNames()).toEqual(["l1", "l3", "l4", "l2"]);
    expect(groups()).toMatchObject([{ workspaceName: "frontend", memberIds: ["l1", "l3", "l4"], collapsed: false }]);
    expect(useLayoutGroupsStore.getState().layoutGroupsSeeded).toBe(true);

    await user.click(screen.getByRole("button", { name: /折叠分组「前端」|Collapse group/ }));
    expect(groups()[0].collapsed).toBe(true);
    expect(tabNames()).toEqual(["l2"]);

    const deck = screen.getByRole("button", { name: /前端：3 个布局|前端: 3 layouts/ });
    await user.click(deck);
    const popover = await screen.findByRole("listbox");
    await user.click(within(popover).getByRole("option", { name: /前端调试/ }));
    expect(usePanesStore.getState().currentLayoutId).toBe("l3");
    // 当前布局在折叠组里时仍紧跟组头显示
    expect(tabNames()).toEqual(["l3", "l2"]);

    await user.click(screen.getByRole("button", { name: /前端：3 个布局|前端: 3 layouts/ }));
    await user.click(await screen.findByRole("button", { name: /展开分组「前端」|Expand group/ }));
    expect(groups()[0].collapsed).toBe(false);
  });

  it("右键组内布局可折叠整组", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    fireEvent.contextMenu(screen.getAllByRole("tab")[0]);
    await user.click(await screen.findByRole("menuitem", { name: /折叠分组「前端」|Collapse group/ }));
    expect(groups()[0].collapsed).toBe(true);
  });

  it("旧的按工作空间折叠状态随播种带过来；已播种过就不再按工作空间推导", () => {
    useLayoutUiStore.setState({ collapsedLayoutGroups: ["frontend"] });
    const { unmount } = render(<LayoutTopBar />);
    expect(groups()[0].collapsed).toBe(true);
    unmount();

    // 播种时原始顺序已改写成显示顺序（l1 l3 l4 l2），清空分组后保持该顺序、不再重新播种
    expect(usePanesStore.getState().layouts.map((item) => item.id)).toEqual(["l1", "l3", "l4", "l2"]);
    useLayoutGroupsStore.setState({ layoutGroups: [] });
    render(<LayoutTopBar />);
    expect(tabNames()).toEqual(["l1", "l3", "l4", "l2"]);
    expect(screen.queryByRole("button", { name: /前端/ })).toBeNull();
  });

  it("右键布局：新建分组 / 移到分组 / 移出分组；成员只剩 1 个时组自动解散", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    const card = (id: string) => screen.getAllByRole("tab").find((tab) => tab.getAttribute("data-layout-id") === id)!;

    fireEvent.contextMenu(card("l2"));
    await user.click(await screen.findByRole("menuitem", { name: /^新建分组$|^New group$/ }));
    expect(groups()).toHaveLength(2);
    expect(groups()[1]).toMatchObject({ memberIds: ["l2"] });
    expect(screen.getAllByRole("button", { name: /未命名分组|Unnamed group/ })).toHaveLength(1);

    fireEvent.contextMenu(card("l1"));
    await user.click(await screen.findByRole("menuitem", { name: /^移到分组$|^Move to group$/ }));
    // 子菜单项用 fireEvent：user.click 的指针移动会先触发子菜单的离开收起
    fireEvent.click(await screen.findByRole("menuitem", { name: /未命名分组|Unnamed group/ }));
    expect(groups()[1].memberIds).toEqual(["l2", "l1"]);
    expect(tabNames()).toEqual(["l3", "l4", "l2", "l1"]);

    fireEvent.contextMenu(card("l3"));
    await user.click(await screen.findByRole("menuitem", { name: /^移出分组$|^Remove from group$/ }));
    // 前端组只剩 l4 → 解散
    expect(groups().map((group) => group.memberIds)).toEqual([["l2", "l1"]]);
    expect(tabNames()).toEqual(["l4", "l3", "l2", "l1"]);
  });

  it("「移到分组」只列条内可见的组：成员全被固定 / 已删除的组不出现", async () => {
    const user = userEvent.setup();
    useLayoutUiStore.setState({ pinnedLayoutIds: ["l4"] });
    useLayoutGroupsStore.setState({
      layoutGroupsSeeded: true,
      layoutGroups: [
        { id: "pinned-only", name: "固定组", collapsed: false, memberIds: ["l4"] },
        { id: "dead", name: "死组", collapsed: false, memberIds: ["gone-1", "gone-2"] },
        { id: "live", name: "活组", collapsed: false, memberIds: ["l1", "l3"] },
      ],
    });
    render(<LayoutTopBar />);
    const card = screen.getAllByRole("tab").find((tab) => tab.getAttribute("data-layout-id") === "l2")!;
    fireEvent.contextMenu(card);
    await user.click(await screen.findByRole("menuitem", { name: /^移到分组$|^Move to group$/ }));
    expect(await screen.findByRole("menuitem", { name: "活组" })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "固定组" })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: "死组" })).toBeNull();
  });

  it("右键组头：重命名、解散分组", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    fireEvent.contextMenu(screen.getByRole("button", { name: /折叠分组「前端」|Collapse group/ }));
    await user.click(await screen.findByRole("menuitem", { name: /重命名分组|Rename group/ }));
    const input = await screen.findByRole("textbox", { name: /重命名分组|Rename group/ });
    await user.type(input, "前端组{Enter}");
    expect(groups()[0].name).toBe("前端组");

    fireEvent.contextMenu(screen.getByRole("button", { name: /折叠分组「前端组」|Collapse group "前端组"/ }));
    await user.click(await screen.findByRole("menuitem", { name: /解散分组|Ungroup/ }));
    expect(groups()).toEqual([]);
    // 解散后成员原地留下
    expect(tabNames()).toEqual(["l1", "l3", "l4", "l2"]);
  });

  it("组头是可拖拽节点（整组拖动），点击仍是折叠", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    const chip = screen.getByRole("button", { name: /折叠分组「前端」|Collapse group/ });
    expect(chip.closest("[data-layout-group-shell]")).not.toBeNull();
    await user.click(chip);
    expect(groups()[0].collapsed).toBe(true);
  });

  it("「全部布局」下拉可搜索并切换", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    await user.click(screen.getByTestId("layout-all-trigger"));
    const search = await screen.findByRole("textbox", { name: /搜索布局|Search layouts/ });
    await user.type(search, "测试");
    const list = screen.getByRole("listbox");
    expect(within(list).getAllByRole("option")).toHaveLength(1);
    await user.keyboard("{Enter}");
    expect(usePanesStore.getState().currentLayoutId).toBe("l4");
  });

  it("右键固定：布局缩成图标常驻左端，可挪到右端、取消固定", async () => {
    const user = userEvent.setup();
    render(<LayoutTopBar />);
    const solo = screen.getAllByRole("tab").find((tab) => tab.getAttribute("data-layout-id") === "l2")!;
    fireEvent.contextMenu(solo);
    await user.click(await screen.findByRole("menuitem", { name: /^固定$|^Pin$/ }));
    expect(useLayoutUiStore.getState().pinnedLayoutIds).toEqual(["l2"]);

    const zone = screen.getByTestId("layout-pinned-zone");
    expect(zone).toHaveAttribute("data-side", "left");
    const pinned = within(zone).getByRole("tab", { name: "独立" });
    expect(pinned).toHaveTextContent("独");
    // 固定后不再出现在滚动卡片区
    expect(within(screen.getByTestId("layout-strip")).queryByRole("tab", { name: "独立" })).toBeNull();
    // 固定区在卡片区之前
    expect(zone.compareDocumentPosition(screen.getByTestId("layout-strip")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    fireEvent.contextMenu(pinned);
    await user.click(await screen.findByRole("menuitem", { name: /固定区移到右侧|Move pinned to the right/ }));
    const rightZone = screen.getByTestId("layout-pinned-zone");
    expect(rightZone).toHaveAttribute("data-side", "right");
    expect(rightZone.compareDocumentPosition(screen.getByTestId("layout-strip")) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();

    fireEvent.contextMenu(within(rightZone).getByRole("tab"));
    await user.click(await screen.findByRole("menuitem", { name: /取消固定|Unpin/ }));
    expect(screen.queryByTestId("layout-pinned-zone")).toBeNull();
  });
});
