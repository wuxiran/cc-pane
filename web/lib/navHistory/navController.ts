/**
 * 导航历史的采集与落地：订阅视图 / 分屏 store 记录位置，后退 / 前进时切回去。
 *
 * 一次跳转往往连着改好几个 store（「带我去」= 切到分屏 → 切布局 → 选标签），
 * 所以变化先攒到微任务里，读最终状态再记一条，避免中间态各占一格。
 */
import { focusTab } from "@/hooks/useFocusTab";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { useNavHistoryStore } from "@/stores/useNavHistoryStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { asTabId } from "@/types/ids";
import type { NavLocation } from "./history";

let workbenchSelection: string | null = null;
let flushScheduled = false;
/** 下一次落盘是后退 / 前进造成的：只替换当前项，不入栈、不清前进栈。 */
let restoring = false;
let stopTracking: (() => void) | null = null;

/** 读当前位置；编排浮层这类非页面状态返回 null（不记）。 */
export function captureNavLocation(): NavLocation | null {
  const view = useActivityBarStore.getState().appViewMode;
  if (view === "orchestration") return null;
  let tabId: string | null = null;
  if (view === "panes") {
    const panel = usePanesStore.getState().activePane();
    tabId = panel?.activeTabId || null;
  }
  return { view, tabId, taskId: view === "home" ? workbenchSelection : null };
}

export function flushNavLocation(): void {
  flushScheduled = false;
  const wasRestoring = restoring;
  restoring = false;
  const location = captureNavLocation();
  if (!location) return;
  const store = useNavHistoryStore.getState();
  if (wasRestoring) store.replace(location);
  else store.record(location);
}

function scheduleFlush(): void {
  if (flushScheduled) return;
  flushScheduled = true;
  queueMicrotask(flushNavLocation);
}

/** 工作台选中卡片变化（WorkbenchView 上报）：更新当前项的细节，不单独占一格历史。 */
export function noteWorkbenchSelection(taskId: string | null): void {
  if (workbenchSelection === taskId) return;
  workbenchSelection = taskId;
  scheduleFlush();
}

/** 历史项现在还能不能去：标签关了 → 回分屏但不切标签；卡片删了 → 去工作台但不选中。 */
export function resolveNavLocation(location: NavLocation): NavLocation | null {
  if (location.tabId && !usePanesStore.getState().findTabAcrossLayouts(location.tabId)) {
    location = { ...location, tabId: null };
  }
  if (location.taskId) {
    const { loaded, threads } = useWorkbenchStore.getState();
    if (loaded && !threads.some((thread) => thread.id === location.taskId)) {
      return { ...location, taskId: null };
    }
  }
  return location;
}

function applyNavLocation(target: NavLocation): void {
  const activity = useActivityBarStore.getState();
  if (activity.appViewMode !== target.view) activity.setAppViewMode(target.view);
  if (target.view === "panes" && target.tabId) {
    focusTab(asTabId(target.tabId), { switchAppView: false });
  }
  if (target.view === "home" && target.taskId && target.taskId !== workbenchSelection) {
    useWorkbenchStore.getState().requestFocus(target.taskId);
  }
}

function go(direction: "back" | "forward"): boolean {
  // 先把还没落盘的变化记上，后退的起点才是用户眼前的位置。
  if (flushScheduled) flushNavLocation();
  const store = useNavHistoryStore.getState();
  const target = direction === "back" ? store.goBack(resolveNavLocation) : store.goForward(resolveNavLocation);
  if (!target) return false;
  restoring = true;
  applyNavLocation(target);
  scheduleFlush();
  return true;
}

export function navigateHistoryBack(): boolean {
  return go("back");
}

export function navigateHistoryForward(): boolean {
  return go("forward");
}

/** 开始记录（幂等）。返回停止函数。 */
export function startNavHistoryTracking(): () => void {
  if (stopTracking) return stopTracking;
  const unsubs = [
    useActivityBarStore.subscribe(scheduleFlush),
    usePanesStore.subscribe(scheduleFlush),
  ];
  flushNavLocation();
  stopTracking = () => {
    for (const unsub of unsubs) unsub();
    stopTracking = null;
  };
  return stopTracking;
}

/** 测试用：清掉模块级状态。 */
export function resetNavControllerForTests(): void {
  stopTracking?.();
  workbenchSelection = null;
  flushScheduled = false;
  restoring = false;
  useNavHistoryStore.getState().reset();
}
