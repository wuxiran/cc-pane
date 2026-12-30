// 侧边对话的来源关系与打开进度。对话内容本身在 useAgentChatStore；只存内存，
// 和它一样刷新后不保留。
import { create } from "zustand";
import { useAgentChatStore } from "./useAgentChatStore";

export interface SideChatLink {
  parentId: string;
  parentTitle: string;
  /** 打开时从主对话带来的最后一段回答：和它相同就说明侧边对话还没有自己的回答。 */
  inheritedReply: string;
}

interface SideChatState {
  /** 侧边对话 id → 来源。 */
  links: Record<string, SideChatLink>;
  /** 主对话 id → 正在打开 / 上次打开失败的原因。 */
  openings: Record<string, { error: string | null }>;
  link: (chatId: string, link: SideChatLink) => void;
  setOpening: (parentId: string, opening: { error: string | null } | null) => void;
}

export const useSideChatStore = create<SideChatState>((set) => ({
  links: {},
  openings: {},
  link: (chatId, link) => set((state) => ({ links: { ...state.links, [chatId]: link } })),
  setOpening: (parentId, opening) => set((state) => {
    const openings = { ...state.openings };
    if (opening) openings[parentId] = opening;
    else delete openings[parentId];
    return { openings };
  }),
}));

// 对话关掉后回收。
useAgentChatStore.subscribe((state, previous) => {
  if (state.chats === previous.chats) return;
  const { links, openings } = useSideChatStore.getState();
  const gone = (id: string) => Boolean(previous.chats[id]) && !state.chats[id];
  if (Object.keys(links).some(gone)) {
    useSideChatStore.setState({ links: Object.fromEntries(Object.entries(links).filter(([id]) => !gone(id))) });
  }
  if (Object.keys(openings).some(gone)) {
    useSideChatStore.setState({ openings: Object.fromEntries(Object.entries(openings).filter(([id]) => !gone(id))) });
  }
});
