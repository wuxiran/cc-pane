// 「聚焦某个 tab」的公共实现。此前同一段逻辑在 SessionsView / HomeActiveSessions /
// LayoutTopBar 等多处复制粘贴（docs/78 §0 提到的重复之一），此处收敛；
// 本次先接新调用方 + SessionsView，其余标记后续迁移。
import { usePanesStore } from "@/stores";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import { cancelPaneContentFocus, requestPaneContentFocus } from "@/lib/paneContentFocus";
import type { TabId } from "@/types/ids";

export interface FocusTabOptions {
  /** 从 Home/资源等非分屏视图跳转时需要切回 panes 视图（默认 true） */
  switchAppView?: boolean;
  /**
   * 同时把键盘焦点移进目标 tab 内容（终端 xterm / Chat 输入框 / 编辑器主体）。
   * 默认 false：只有用户主动跳转（点会话行、点通知、桌宠/托盘跳转）才该开；
   * 先切过去再做别的动作（重命名、固定、关闭）的调用方不能开，否则会抢走
   * 侧栏里的重命名输入框等焦点。
   */
  focusContent?: boolean;
  /**
   * 分屏终端 tab 里要激活的那个终端 leaf（按会话定位时传：通知指向的可能不是当前激活的 leaf）。
   * 不传 = 保持 tab 当前激活的 leaf。
   */
  terminalLeafId?: string;
}

/** 跨布局定位 tab 并聚焦：切布局 → 激活 pane → 选中 tab。非 hook，可在事件回调直接调用。 */
export function focusTab(tabId: TabId, options: FocusTabOptions = {}): boolean {
  const { switchAppView = true, focusContent = false, terminalLeafId } = options;
  const store = usePanesStore.getState();
  const location = store.findTabAcrossLayouts(tabId);
  if (!location) return false;
  if (switchAppView) {
    useActivityBarStore.getState().setAppViewMode("panes");
  }
  if (location.layoutId !== store.currentLayoutId) {
    store.switchLayout(location.layoutId);
  }
  // 布局内 zoom 只留被放大的那格可见，其余挤到 0 宽：目标不是那格就得先退出 zoom，
  // 否则「定位」到的是一个看不见的面板。
  const zoomedPaneId = usePanesStore.getState().zoomedPaneId;
  if (zoomedPaneId && zoomedPaneId !== location.panel.id) {
    usePanesStore.getState().togglePaneZoom(zoomedPaneId);
  }
  store.setActivePane(location.panel.id);
  store.selectTab(location.panel.id, location.tab.id);
  if (terminalLeafId && location.tab.contentType === "terminal" && location.tab.terminalRootPane) {
    // 切布局后 tab 才在 rootPane 里，setActiveTerminalPane 只认当前布局。
    usePanesStore.getState().setActiveTerminalPane(location.tab.id, terminalLeafId);
  }
  if (focusContent) {
    requestPaneContentFocus(location.panel.id, { tabId: location.tab.id });
  } else {
    // 不带内容聚焦的跳转（重命名/固定/关闭前先切过去）：此前挂起的请求一律作废，
    // 否则它会在稍后把焦点从调用方刚打开的输入框里拽走。
    cancelPaneContentFocus();
  }
  return true;
}
