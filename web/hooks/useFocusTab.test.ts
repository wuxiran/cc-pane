import { beforeEach, describe, expect, it, vi } from "vitest";

const state = {
  currentLayoutId: "layout-a",
  zoomedPaneId: null as string | null,
  findTabAcrossLayouts: vi.fn(),
  switchLayout: vi.fn(),
  togglePaneZoom: vi.fn(),
  setActivePane: vi.fn(),
  selectTab: vi.fn(),
  setActiveTerminalPane: vi.fn(),
};
vi.mock("@/stores", () => ({ usePanesStore: { getState: () => state } }));
const setAppViewMode = vi.fn();
vi.mock("@/stores/useActivityBarStore", () => ({
  useActivityBarStore: { getState: () => ({ setAppViewMode }) },
}));
const requestPaneContentFocus = vi.fn();
vi.mock("@/lib/paneContentFocus", () => ({
  requestPaneContentFocus: (...args: unknown[]) => requestPaneContentFocus(...args),
  cancelPaneContentFocus: vi.fn(),
}));

import { focusTab } from "./useFocusTab";
import { asTabId } from "@/types/ids";

const splitTab = {
  id: "tab-1",
  contentType: "terminal",
  terminalRootPane: { type: "split", id: "s", children: [] },
};

beforeEach(() => {
  vi.clearAllMocks();
  state.currentLayoutId = "layout-a";
  state.zoomedPaneId = null;
  state.findTabAcrossLayouts.mockReturnValue({ layoutId: "layout-a", panel: { id: "pane-b" }, tab: splitTab });
});

describe("focusTab", () => {
  it("P2-5 目标窗格被同布局另一格的 zoom 挤成 0 宽：先退出 zoom 再定位", () => {
    state.zoomedPaneId = "pane-a";
    const order: string[] = [];
    state.togglePaneZoom.mockImplementation(() => order.push("unzoom"));
    requestPaneContentFocus.mockImplementation(() => order.push("focus"));

    expect(focusTab(asTabId("tab-1"), { focusContent: true })).toBe(true);

    expect(state.togglePaneZoom).toHaveBeenCalledWith("pane-a");
    expect(state.setActivePane).toHaveBeenCalledWith("pane-b");
    expect(order).toEqual(["unzoom", "focus"]);
  });

  it("目标就是被放大的那格：保持 zoom", () => {
    state.zoomedPaneId = "pane-b";
    focusTab(asTabId("tab-1"));
    expect(state.togglePaneZoom).not.toHaveBeenCalled();
  });

  it("P2-4 传 terminalLeafId：激活承载会话的那个 leaf，再请求内容焦点", () => {
    const order: string[] = [];
    state.setActiveTerminalPane.mockImplementation(() => order.push("leaf"));
    requestPaneContentFocus.mockImplementation(() => order.push("focus"));

    focusTab(asTabId("tab-1"), { focusContent: true, terminalLeafId: "leaf-b" });

    expect(state.setActiveTerminalPane).toHaveBeenCalledWith("tab-1", "leaf-b");
    expect(order).toEqual(["leaf", "focus"]);
  });

  it("不传 terminalLeafId：不改 tab 的激活 leaf", () => {
    focusTab(asTabId("tab-1"));
    expect(state.setActiveTerminalPane).not.toHaveBeenCalled();
  });
});
