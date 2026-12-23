/**
 * 任务卡 → 它的会话标签在哪个布局（双击卡片「去布局」、按布局分区共用）。
 *
 * 认标签：活会话 id、已保存的会话 id（非当前布局里 detached 的标签）、对话 id（resumeId）；
 * 「带我去」的那个会话优先，其次最近的会话。星标布局只是镜像，不算。
 */
import { collectPanels, collectTerminalLeaves, eachLayoutTreeWithStarred } from "@/lib/paneTree";
import type { PanesState } from "@/stores/panesStoreTypes";
import type { TaskThread } from "@/types/workbench";
import { targetSession } from "./threads";

export interface TaskTabRef {
  tabId: string;
  layoutId: string;
  layoutName: string;
}

export type TerminalTabIndex = Map<string, TaskTabRef>;

export type LayoutSource = Pick<PanesState, "layouts" | "currentLayoutId" | "rootPane">;

/** 会话 id / 已保存会话 id / 对话 id → 所在标签和布局。 */
export function indexTerminalTabs(state: LayoutSource): TerminalTabIndex {
  const index: TerminalTabIndex = new Map();
  eachLayoutTreeWithStarred(state, (tree, layout) => {
    if (layout.kind === "starred") return;
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        if (tab.contentType !== "terminal") continue;
        const ref = { tabId: tab.id, layoutId: layout.id, layoutName: layout.name };
        for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
          for (const id of [leaf.sessionId, leaf.savedSessionId, leaf.resumeId]) {
            if (id && !index.has(id)) index.set(id, ref);
          }
        }
      }
    }
  });
  return index;
}

/** 这张卡的会话标签；一个都找不到返回 null。 */
export function findThreadTab(thread: TaskThread, index: TerminalTabIndex): TaskTabRef | null {
  const target = targetSession(thread);
  const ordered = [...(target ? [target] : []), ...[...thread.sessions].reverse()];
  for (const session of ordered) {
    const hit = index.get(session.sessionId) ?? (session.resumeId ? index.get(session.resumeId) : undefined);
    if (hit) return hit;
  }
  return null;
}
