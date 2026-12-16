// 工作台画布同一时刻只挂一份。
//
// 首页（主区 keep-alive 层）和右侧面板都能显示工作台。画布本与撤销历史已经是模块级的一份
// （canvas/canvasStore.ts），两边看的是同一份数据；但两块画布同时挂着仍然没有意义且会打架：
// - focusRequest（侧栏「去工作台」等入口）会让两块画布同时飞；
// - 两个 xyflow 实例同时把拖动中的连续更新写进同一份画布本，互相抢位置。
// 所以右侧面板正在显示工作台时，首页那一层只放占位（见 HomeRoot）；面板收起或切走，首页再挂回画布。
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
