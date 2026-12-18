/**
 * 前进 / 后退导航历史（鼠标侧键、⌘[ / ⌘]、Alt+← / Alt+→）。
 * 纯逻辑在 lib/navHistory/history.ts；位置采集与落地在 lib/navHistory/navController.ts。
 */
import { create } from "zustand";
import {
  EMPTY_NAV_HISTORY,
  navigateBack,
  navigateForward,
  recordNavigation,
  replaceCurrent,
  type NavHistoryState,
  type NavLocation,
  type NavResolver,
} from "@/lib/navHistory/history";

interface NavHistoryStore extends NavHistoryState {
  record: (location: NavLocation) => void;
  replace: (location: NavLocation) => void;
  /** 返回要去的位置（已经成为当前位置）；null = 无处可退 / 可进。 */
  goBack: (resolve: NavResolver) => NavLocation | null;
  goForward: (resolve: NavResolver) => NavLocation | null;
  reset: () => void;
}

function pick(state: NavHistoryStore): NavHistoryState {
  return { back: state.back, current: state.current, forward: state.forward };
}

export const useNavHistoryStore = create<NavHistoryStore>((set, get) => ({
  ...EMPTY_NAV_HISTORY,
  record: (location) => {
    const prev = pick(get());
    const next = recordNavigation(prev, location);
    if (next !== prev) set(next);
  },
  replace: (location) => set(replaceCurrent(pick(get()), location)),
  goBack: (resolve) => {
    const result = navigateBack(pick(get()), resolve);
    set(result.state);
    return result.target;
  },
  goForward: (resolve) => {
    const result = navigateForward(pick(get()), resolve);
    set(result.state);
    return result.target;
  },
  reset: () => set({ ...EMPTY_NAV_HISTORY }),
}));
