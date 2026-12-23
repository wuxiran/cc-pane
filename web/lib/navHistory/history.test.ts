import { describe, expect, it } from "vitest";
import {
  EMPTY_NAV_HISTORY,
  NAV_HISTORY_LIMIT,
  navigateBack,
  navigateForward,
  recordNavigation,
  type NavHistoryState,
  type NavLocation,
} from "./history";

const home = (taskId: string | null = null): NavLocation => ({ view: "home", tabId: null, taskId });
const tab = (tabId: string | null): NavLocation => ({ view: "panes", tabId, taskId: null });
const todo = (): NavLocation => ({ view: "todo", tabId: null, taskId: null });
const all = (location: NavLocation) => location;

function visit(...locations: NavLocation[]): NavHistoryState {
  return locations.reduce(recordNavigation, EMPTY_NAV_HISTORY);
}

describe("navigation history", () => {
  it("push：换了大页面才进后退栈", () => {
    const state = visit(home(), tab("a"), todo());
    expect(state.back).toEqual([home(), tab("a")]);
    expect(state.current).toEqual(todo());
    expect(state.forward).toEqual([]);
  });

  it("分屏里切窗格 / 标签不新增条目，只更新当前项的活动标签", () => {
    const state = visit(home(), tab("a"), tab("b"), tab("c"));
    expect(state.back).toEqual([home()]);
    expect(state.current).toEqual(tab("c"));
    // 后退直接回大页面，不在窗格之间跳
    expect(navigateBack(state, all).target).toEqual(home());
  });

  it("back / forward 往返", () => {
    const state = visit(home("card-1"), tab("a"));
    const back = navigateBack(state, all);
    expect(back.target).toEqual(home("card-1"));
    expect(back.state.forward).toEqual([tab("a")]);
    const forward = navigateForward(back.state, all);
    expect(forward.target).toEqual(tab("a"));
    expect(forward.state.back).toEqual([home("card-1")]);
    expect(forward.state.forward).toEqual([]);
  });

  it("没有历史时返回 null", () => {
    expect(navigateBack(visit(home()), all).target).toBeNull();
    expect(navigateForward(visit(home()), all).target).toBeNull();
  });

  it("后退后再做新导航：清空前进栈", () => {
    const back = navigateBack(visit(home(), tab("a"), todo()), all).state;
    expect(back.forward).toEqual([todo()]);
    const next = recordNavigation(back, home());
    expect(next.forward).toEqual([]);
    expect(next.back).toEqual([home(), tab("a")]);
  });

  it("同一处（同视图）不新增条目；卡片选中只更新当前项", () => {
    const state = visit(home(), home(), home("card-1"), home("card-2"));
    expect(state.back).toEqual([]);
    expect(state.current).toEqual(home("card-2"));
    const same = recordNavigation(state, home("card-2"));
    expect(same).toBe(state);
  });

  it("目标没了的条目跳过并丢弃", () => {
    const state = visit(home(), todo(), tab("b"));
    const result = navigateBack(state, (location) => (location.view === "todo" ? null : location));
    expect(result.target).toEqual(home());
    expect(result.state.back).toEqual([]);
    expect(result.state.forward).toEqual([tab("b")]);
  });

  it("卡片删了：退化成「去工作台不选中」", () => {
    const state = visit(home("gone"), tab("a"));
    const result = navigateBack(state, (location) => (location.taskId === "gone" ? { ...location, taskId: null } : location));
    expect(result.target).toEqual(home());
  });

  it("修正后与当前位置相同的条目也跳过", () => {
    const state = visit(tab("a"), home("gone"), home());
    // home("gone") 与 home() 同处，被折叠成一项；后退直接回到 tab a。
    expect(state.back).toEqual([tab("a")]);
    expect(navigateBack(state, all).target).toEqual(tab("a"));
    // 后退栈顶修正后和当前同一页：跳过
    const stale: NavHistoryState = { back: [home(), tab("x")], current: tab("y"), forward: [] };
    expect(navigateBack(stale, all).target).toEqual(home());
  });

  it("全是失效项：清空，位置不变", () => {
    const state = visit(tab("x"), todo(), home());
    const result = navigateBack(state, (location) => (location.view === "home" ? location : null));
    expect(result.target).toBeNull();
    expect(result.state.back).toEqual([]);
    expect(result.state.current).toEqual(home());
  });

  it("后退栈封顶", () => {
    let state = EMPTY_NAV_HISTORY;
    for (let i = 0; i < NAV_HISTORY_LIMIT + 20; i++) {
      state = recordNavigation(state, i % 2 === 0 ? tab(`t${i}`) : home(`c${i}`));
    }
    expect(state.back).toHaveLength(NAV_HISTORY_LIMIT);
    expect(state.back[0]).toEqual(home("c19"));
  });
});
