// 「从这里编辑」正在改的内容。只存内存；流程在 components/agentchat/chatRewind.ts。
import { create } from "zustand";
import type { TurnCheckpointReview } from "@/types/turnCheckpoint";
import type { EditableMessage } from "@/components/agentchat/chatRewindMessage";

export interface ChatRewindEdit {
  /** 每次打开编辑都不同，过期的异步结果据此丢弃。 */
  token: number;
  itemId: string;
  /** 目标是第几条用户消息；历史回放会换掉条目 id，据此找回。 */
  ordinal: number;
  original: EditableMessage;
  text: string;
  /** native：引擎真正删掉后面的回合；restart：重开会话并交接之前的对话；failed：没检查成，要重新检查。 */
  plan: "checking" | "native" | "restart" | "failed";
  /** 引擎拒绝过一次，之后不再当成 native。 */
  nativeRefused: boolean;
  /** 能恢复文件时才有值。 */
  files: TurnCheckpointReview | null;
  restoreFiles: boolean;
  filesRestored: boolean;
  running: boolean;
  error: string | null;
}

interface ChatRewindStore {
  edits: Record<string, ChatRewindEdit>;
  open: (chatId: string, target: Pick<ChatRewindEdit, "itemId" | "ordinal" | "original">) => void;
  patch: (chatId: string, token: number, change: Partial<ChatRewindEdit>) => void;
  close: (chatId: string, token?: number) => void;
}

let sequence = 0;

export const useChatRewindStore = create<ChatRewindStore>((set) => ({
  edits: {},
  open: (chatId, target) => set((state) => {
    if (state.edits[chatId]?.running) return state;
    const edit: ChatRewindEdit = {
      ...target, token: ++sequence, text: target.original.text, plan: "checking", nativeRefused: false,
      files: null, restoreFiles: false, filesRestored: false, running: false, error: null,
    };
    return { edits: { ...state.edits, [chatId]: edit } };
  }),
  patch: (chatId, token, change) => set((state) => {
    const edit = state.edits[chatId];
    return edit?.token === token ? { edits: { ...state.edits, [chatId]: { ...edit, ...change } } } : state;
  }),
  close: (chatId, token) => set((state) => {
    const edit = state.edits[chatId];
    if (!edit || (token !== undefined && edit.token !== token)) return state;
    const edits = { ...state.edits };
    delete edits[chatId];
    return { edits };
  }),
}));
