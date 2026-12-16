// 工作台画布同一时刻只挂一份。
//
// 首页（主区 keep-alive 层）和右侧面板都能显示工作台，但 WorkbenchView 不是多实例安全的：
// - 画布本（卡片位置 / 区域框 / 相机）在 useCanvasModel 里各持一份内存副本，挂载时读 localStorage、
//   防抖写回，两份同时编辑会互相覆盖（后写的赢）；
// - focusRequest（侧栏「去工作台」等入口）会让两块画布同时飞；
// - 撤销历史按实例，两边各撤各的会把画布撤乱。
// 所以右侧面板正在显示工作台时，首页那一层只放占位（见 HomeRoot）；面板收起或切走，首页再挂回画布。
// 两次挂载之间的画布本由 useCanvasModel 卸载时落盘 + 未落盘副本交接保证不丢改动。
import { useModulePrefsStore, type ModulePreferences } from "@/stores/useModulePrefsStore";
import { useRightDockStore, type RightDockView } from "@/stores/useRightDockStore";

export function isWorkbenchShownInDock(
  dock: { visible: boolean; activeView: RightDockView },
  preferences: ModulePreferences,
): boolean {
  const preference = preferences.workbench;
  return dock.visible
    && dock.activeView === "workbench"
    && preference.enabled
    && preference.position === "rightDock";
}

export function useWorkbenchShownInDock(): boolean {
  const visible = useRightDockStore((state) => state.visible);
  const activeView = useRightDockStore((state) => state.activeView);
  const preferences = useModulePrefsStore((state) => state.preferences);
  return isWorkbenchShownInDock({ visible, activeView }, preferences);
}

/** 把工作台从右侧面板「请回」主区：面板切回对话视图，首页随即挂回画布。 */
export function moveWorkbenchOutOfDock(): void {
  useRightDockStore.setState({ activeView: "chat" });
}
