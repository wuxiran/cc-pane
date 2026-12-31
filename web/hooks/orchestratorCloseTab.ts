/**
 * MCP `close_tab` 的前端入口：后端发 `orchestrator-close-tab`（带 requestId + tabId），
 * 这里在全部布局里找到标签、经统一销毁出口关掉，再把结果经 `respond_orchestrator_query` 回包。
 *
 * 能关非当前布局里的标签（含 list_panes 报 detached 的）：那些标签只在布局数据里，
 * UI 上看不到，用户和 agent 都没有别的办法关掉它们。
 */
import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { collectPanels, eachLayoutTreeWithStarred } from "@/lib/paneTree";
import { usePanesStore } from "@/stores/usePanesStore";
import { activeTabSchedules } from "@/stores/useTabSchedulesStore";
import type { PanesState } from "@/stores/panesStoreTypes";
import type { LayoutEntry, Tab } from "@/types";

export const CLOSE_TAB_EVENT = "orchestrator-close-tab";

export interface CloseTabEvent {
  requestId: string;
  tabId: string;
}

export type CloseTabReply =
  | { closed: true; tabId: string; title: string; layoutId: string; layoutName: string;
      /** 随标签停下的定时；没有就不带这个字段。 */
      stoppedSchedules?: { id: string; prompt: string }[] }
  | { closed: false; tabId: string; error: string };

interface Found {
  tab: Tab;
  layout: LayoutEntry;
}

type LayoutSource = Pick<PanesState, "layouts" | "currentLayoutId" | "rootPane">;

/** 在全部布局（含非当前布局、星标布局）里找 tabId 的所有副本。当前布局的树在 `rootPane`。 */
function findTab(state: LayoutSource, tabId: string): Found[] {
  const found: Found[] = [];
  eachLayoutTreeWithStarred(state, (tree, layout) => {
    for (const panel of collectPanels(tree)) {
      for (const tab of panel.tabs) {
        if (tab.id === tabId) found.push({ tab, layout });
      }
    }
  });
  return found;
}

function stillThere(tabId: string): boolean {
  return findTab(usePanesStore.getState(), tabId).length > 0;
}

/** 关掉 tabId 指向的标签，返回回包。纯 store 逻辑，便于测试。 */
export function closeTabById(rawTabId: string): CloseTabReply {
  const tabId = rawTabId.trim();
  if (!tabId) return { closed: false, tabId, error: "tabId is required" };
  const store = usePanesStore.getState();
  const found = findTab(store, tabId);
  if (found.length === 0) {
    return { closed: false, tabId, error: "tab not found (get tabs[].id from list_panes)" };
  }
  const normal = found.filter(({ layout }) => layout.kind !== "starred");
  if (normal.length === 0) {
    return { closed: false, tabId, error: "this tab only exists in a starred layout (a mirror); close the original tab" };
  }
  const first = normal[0];
  if (normal.some(({ tab }) => tab.pinned)) {
    return { closed: false, tabId, error: `tab "${first.tab.title}" is pinned; unpin it first` };
  }
  const stopped = activeTabSchedules(tabId).map(({ id, prompt }) => ({ id, prompt }));
  store.removeTabsInternal([tabId], "mcp-close");
  if (stillThere(tabId)) {
    return { closed: false, tabId, error: `tab "${first.tab.title}" was not closed` };
  }
  return {
    closed: true,
    tabId,
    title: first.tab.title,
    layoutId: first.layout.id,
    layoutName: first.layout.name,
    ...(stopped.length > 0 ? { stoppedSchedules: stopped } : {}),
  };
}

export async function answerCloseTab(payload: CloseTabEvent): Promise<void> {
  let reply: CloseTabReply;
  try {
    reply = closeTabById(payload.tabId);
  } catch (error: unknown) {
    reply = { closed: false, tabId: payload.tabId, error: String(error) };
  }
  await invoke("respond_orchestrator_query", {
    requestId: payload.requestId,
    data: JSON.stringify(reply),
  }).catch((error: unknown) => console.error("[Orchestrator] respond close-tab failed:", error));
}

export function listenCloseTab(webview: {
  listen: <T>(event: string, handler: (event: { payload: T }) => void) => Promise<UnlistenFn>;
}): Promise<UnlistenFn> {
  return webview.listen<CloseTabEvent>(CLOSE_TAB_EVENT, (event) => void answerCloseTab(event.payload));
}
