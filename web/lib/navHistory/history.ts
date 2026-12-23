/**
 * 前进 / 后退导航历史（纯函数，无副作用）：像浏览器一样记录「去过哪里」。
 *
 * - 历史只按顶层大页面（视图）分格：分屏里点别的窗格 / 切标签不算一次导航，
 *   否则鼠标后退键会在窗格之间来回跳（用户只想切大页面）；
 * - 分屏里的活动标签、工作台里选中的卡片只是当前格的细节：随用户操作原地更新，
 *   后退 / 前进回到那一页时顺带恢复；
 * - 新导航推入后退栈并清空前进栈；标签关了 / 卡片删了就退化为「只回到那一页」。
 */
import type { AppViewMode } from "@/stores/useActivityBarStore";

export const NAV_HISTORY_LIMIT = 50;

export interface NavLocation {
  view: AppViewMode;
  /** 分屏视图里的活动标签（细节，不单独占格）；其他视图为 null。 */
  tabId: string | null;
  /** 首页工作台里选中的卡片；其他视图为 null。 */
  taskId: string | null;
}

export interface NavHistoryState {
  back: NavLocation[];
  current: NavLocation | null;
  forward: NavLocation[];
}

export const EMPTY_NAV_HISTORY: NavHistoryState = { back: [], current: null, forward: [] };

/** 判断两个位置是否是「同一处」：同一个顶层视图。活动标签、卡片选中只算同一处的细节。 */
export function sameNavPlace(a: NavLocation | null, b: NavLocation | null): boolean {
  if (!a || !b) return a === b;
  return a.view === b.view;
}

function sameLocation(a: NavLocation, b: NavLocation): boolean {
  return sameNavPlace(a, b) && a.tabId === b.tabId && a.taskId === b.taskId;
}

function capped(stack: NavLocation[]): NavLocation[] {
  return stack.length > NAV_HISTORY_LIMIT ? stack.slice(stack.length - NAV_HISTORY_LIMIT) : stack;
}

/** 用户自己导航到了 next：同一处只更新细节，否则推入后退栈并清空前进栈。 */
export function recordNavigation(state: NavHistoryState, next: NavLocation): NavHistoryState {
  const { current } = state;
  if (!current) return { ...state, current: next };
  if (sameNavPlace(current, next)) {
    return sameLocation(current, next) ? state : { ...state, current: next };
  }
  const top = state.back[state.back.length - 1];
  // 回到紧邻的上一处（A → B → A）也正常入栈；只折叠完全相同的连续项。
  const back = top && sameLocation(top, current) ? state.back : capped([...state.back, current]);
  return { back, current: next, forward: [] };
}

/** 后退 / 前进导航落地后的实际位置：替换当前项，不动两个栈。 */
export function replaceCurrent(state: NavHistoryState, location: NavLocation): NavHistoryState {
  return { ...state, current: location };
}

/**
 * 解析一个历史项现在还能不能去：返回 null = 目标没了（跳过）；可以返回修正过的位置
 * （例如卡片删了，去工作台但不选中）。
 */
export type NavResolver = (location: NavLocation) => NavLocation | null;

export interface NavStepResult {
  state: NavHistoryState;
  /** 要去的位置；null = 没有可去的历史。 */
  target: NavLocation | null;
}

function step(state: NavHistoryState, direction: "back" | "forward", resolve: NavResolver): NavStepResult {
  const from = direction === "back" ? [...state.back] : [...state.forward];
  const to = direction === "back" ? [...state.forward] : [...state.back];
  const current = state.current;
  while (from.length > 0) {
    const candidate = from.pop()!;
    const resolved = resolve(candidate);
    // 目标没了，或者修正后和当前是同一页（等于原地不动）：跳过，继续往下找。
    if (!resolved || (current && sameNavPlace(resolved, current))) continue;
    if (current) to.push(current);
    const next: NavHistoryState = direction === "back"
      ? { back: from, current: resolved, forward: capped(to) }
      : { back: capped(to), current: resolved, forward: from };
    return { state: next, target: resolved };
  }
  // 一路都是失效项：把它们清掉，位置不变。
  return {
    state: direction === "back" ? { ...state, back: [] } : { ...state, forward: [] },
    target: null,
  };
}

export function navigateBack(state: NavHistoryState, resolve: NavResolver): NavStepResult {
  return step(state, "back", resolve);
}

export function navigateForward(state: NavHistoryState, resolve: NavResolver): NavStepResult {
  return step(state, "forward", resolve);
}
