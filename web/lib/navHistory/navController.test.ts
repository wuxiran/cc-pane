import { beforeEach, describe, expect, it, vi } from "vitest";
import { create } from "zustand";

interface FakePanes {
  activeTabId: string;
  tabs: Set<string>;
  activePane: () => { activeTabId: string } | null;
  findTabAcrossLayouts: (tabId: string) => object | null;
}

const panes = create<FakePanes>((_set, get) => ({
  activeTabId: "tab-a",
  tabs: new Set(["tab-a", "tab-b"]),
  activePane: () => ({ activeTabId: get().activeTabId }),
  findTabAcrossLayouts: (tabId) => (get().tabs.has(tabId) ? {} : null),
}));
const activity = create<{ appViewMode: string; setAppViewMode: (mode: string) => void }>((set) => ({
  appViewMode: "home",
  setAppViewMode: (mode) => set({ appViewMode: mode }),
}));
const requestFocus = vi.fn();
const workbench = { loaded: true, threads: [{ id: "card-1" }], requestFocus };

vi.mock("@/stores/usePanesStore", () => ({ get usePanesStore() { return panes; } }));
vi.mock("@/stores/useActivityBarStore", () => ({ get useActivityBarStore() { return activity; } }));
vi.mock("@/stores/useWorkbenchStore", () => ({ useWorkbenchStore: { getState: () => workbench } }));
const focusTab = vi.fn((tabId: string) => {
  panes.setState({ activeTabId: tabId });
  return true;
});
vi.mock("@/hooks/useFocusTab", () => ({ focusTab: (tabId: string) => focusTab(tabId) }));

import {
  navigateHistoryBack,
  navigateHistoryForward,
  noteWorkbenchSelection,
  resetNavControllerForTests,
  startNavHistoryTracking,
} from "./navController";
import { useNavHistoryStore } from "@/stores/useNavHistoryStore";

const tick = () => Promise.resolve();

/** 「带我去」：一次同步跳转连改多个 store。 */
function takeMeThere(tabId: string) {
  activity.getState().setAppViewMode("panes");
  panes.setState({ activeTabId: tabId });
}

beforeEach(() => {
  resetNavControllerForTests();
  vi.clearAllMocks();
  activity.setState({ appViewMode: "home" });
  panes.setState({ activeTabId: "tab-a", tabs: new Set(["tab-a", "tab-b"]) });
  workbench.threads = [{ id: "card-1" }];
});

describe("nav controller", () => {
  it("一次跳转连改多个 store 只记一条；后退回到工作台并选回卡片，前进再回终端", async () => {
    startNavHistoryTracking();
    noteWorkbenchSelection("card-1");
    await tick();
    takeMeThere("tab-b");
    await tick();
    expect(useNavHistoryStore.getState().back).toEqual([{ view: "home", tabId: null, taskId: "card-1" }]);

    // 工作台换挂载点后选中丢了：后退时要求再选中
    noteWorkbenchSelection(null);
    await tick();
    expect(navigateHistoryBack()).toBe(true);
    await tick();
    expect(activity.getState().appViewMode).toBe("home");
    expect(requestFocus).toHaveBeenCalledWith("card-1");
    expect(useNavHistoryStore.getState().forward).toEqual([{ view: "panes", tabId: "tab-b", taskId: null }]);

    expect(navigateHistoryForward()).toBe(true);
    await tick();
    expect(activity.getState().appViewMode).toBe("panes");
    expect(focusTab).toHaveBeenCalledWith("tab-b");
    expect(useNavHistoryStore.getState().forward).toEqual([]);
    expect(useNavHistoryStore.getState().back).toHaveLength(1);
  });

  it("分屏里点别的窗格不入栈：后退直接回上一个大页面", async () => {
    startNavHistoryTracking();
    takeMeThere("tab-a");
    await tick();
    panes.setState({ activeTabId: "tab-b" });
    await tick();
    panes.setState({ activeTabId: "tab-a" });
    await tick();
    expect(useNavHistoryStore.getState().back).toEqual([{ view: "home", tabId: null, taskId: null }]);
    expect(useNavHistoryStore.getState().current).toEqual({ view: "panes", tabId: "tab-a", taskId: null });

    expect(navigateHistoryBack()).toBe(true);
    await tick();
    expect(activity.getState().appViewMode).toBe("home");
    expect(focusTab).not.toHaveBeenCalled();
    // 前进回分屏时恢复离开时的活动标签
    expect(navigateHistoryForward()).toBe(true);
    await tick();
    expect(activity.getState().appViewMode).toBe("panes");
    expect(focusTab).toHaveBeenCalledWith("tab-a");
  });

  it("后退本身引起的 store 变化不入栈、不清前进栈", async () => {
    startNavHistoryTracking();
    takeMeThere("tab-b");
    await tick();
    navigateHistoryBack();
    await tick();
    const state = useNavHistoryStore.getState();
    expect(state.current).toEqual({ view: "home", tabId: null, taskId: null });
    expect(state.back).toEqual([]);
    expect(state.forward).toEqual([{ view: "panes", tabId: "tab-b", taskId: null }]);
  });

  it("标签关了：仍回到分屏，只是不切标签", async () => {
    startNavHistoryTracking();
    takeMeThere("tab-b");
    await tick();
    navigateHistoryBack();
    await tick();
    panes.setState({ tabs: new Set(["tab-a"]) });
    expect(navigateHistoryForward()).toBe(true);
    await tick();
    expect(activity.getState().appViewMode).toBe("panes");
    expect(focusTab).not.toHaveBeenCalled();
  });

  it("没有历史时返回 false", () => {
    startNavHistoryTracking();
    expect(navigateHistoryBack()).toBe(false);
    expect(navigateHistoryForward()).toBe(false);
  });
});
