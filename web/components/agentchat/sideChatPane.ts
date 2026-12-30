// 侧边对话开在哪：主对话所在窗格的右边；同一个主对话已有侧边对话时放进同一格，不越拆越窄。
import { focusTab } from "@/hooks/useFocusTab";
import { usePanesStore } from "@/stores";
import { useSideChatStore } from "@/stores/useSideChatStore";
import { asTabId } from "@/types/ids";

function siblingPane(parentId: string, chatId: string, layoutId: string, parentPaneId?: string): string | null {
  for (const [id, link] of Object.entries(useSideChatStore.getState().links)) {
    if (id === chatId || link.parentId !== parentId) continue;
    const location = usePanesStore.getState().findTabAcrossLayouts(id);
    if (location && location.layoutId === layoutId && location.panel.id !== parentPaneId) return location.panel.id;
  }
  return null;
}

export function openSideChatBeside(options: { chatId: string; parentId: string; cwd: string; title: string; engineId: string }): boolean {
  const { chatId, parentId, cwd, title, engineId } = options;
  const store = usePanesStore.getState();
  // 右侧面板里的对话不在窗格树里：开在当前活动窗格旁边。
  const parent = store.findTabAcrossLayouts(parentId);
  const layoutId = parent?.layoutId ?? store.currentLayoutId;
  const sibling = siblingPane(parentId, chatId, layoutId, parent?.panel.id);
  const opened = store.openAgentChat(cwd, {
    tabId: chatId, title, engineId, layoutId,
    paneId: sibling ?? parent?.panel.id,
    parentTabId: parent ? parentId : undefined,
  });
  if (!opened) return false;
  // 打开期间用户切走了布局：标签留在原布局，不拉他回来。
  if (layoutId !== usePanesStore.getState().currentLayoutId) return true;
  if (!sibling) {
    const location = usePanesStore.getState().findTabAcrossLayouts(chatId);
    if (location) usePanesStore.getState().splitAndMoveTab(location.panel.id, chatId, "right");
  }
  focusTab(asTabId(chatId), { focusContent: true });
  return true;
}
