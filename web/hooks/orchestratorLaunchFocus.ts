// 不抢焦点的启动落位（docs/123 §4.5 / S7 review 建议项 6）。
//
// `addTab` / `openSessionBesidePane` 总会把新标签设为所在面板的激活标签、把活动面板
// 指过去。补播（重连快照里的 `replayed: true`）和 `placement: "silent"` 的启动只该
// 落位：这里在落位前后记下并恢复每个布局里的面板选中与活动面板。
import { usePanesStore } from "@/stores";
import { collectPanels } from "@/lib/paneTree";
import { eachLayoutTree } from "@/stores/paneLayoutHelpers";
import type { OrchestratorLaunchPayload } from "./orchestratorLaunchPayload";

/** 这次启动是否必须完全不改动用户当前的选中（只落位）。 */
export function isQuietLaunch(payload: Pick<OrchestratorLaunchPayload, "placement" | "replayed">): boolean {
  return payload.placement === "silent" || payload.replayed === true;
}

/** 执行 `place`，并把它对标签选中 / 活动面板的改动撤回。新建出来的面板不受影响。 */
export function placeWithoutFocus(place: () => void): void {
  const before = usePanesStore.getState();
  const activeTabs = new Map<string, string>();
  const activePanes = new Map<string, string>();
  eachLayoutTree(before, (layout, tree) => {
    activePanes.set(layout.id, layout.activePaneId);
    for (const panel of collectPanels(tree)) activeTabs.set(panel.id, panel.activeTabId);
  });
  for (const panel of collectPanels(before.rootPane)) activeTabs.set(panel.id, panel.activeTabId);
  const activePaneId = before.activePaneId;

  place();

  usePanesStore.setState((state) => {
    const restore = (panel: { id: string; activeTabId: string; tabs: Array<{ id: string }> }) => {
      const previous = activeTabs.get(panel.id);
      // 原来空着的面板没有可恢复的选中：新标签就是它唯一的标签，保持激活。
      if (previous && panel.tabs.some((tab) => tab.id === previous)) panel.activeTabId = previous;
    };
    eachLayoutTree(state, (layout, tree) => {
      const previous = activePanes.get(layout.id);
      if (previous !== undefined) layout.activePaneId = previous;
      collectPanels(tree).forEach(restore);
    });
    collectPanels(state.rootPane).forEach(restore);
    state.activePaneId = activePaneId;
  });
}
