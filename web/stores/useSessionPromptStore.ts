// 布局条气泡的数据：每个会话最后一次用户输入、「做完/出错但你还没看」标记、
// 以及每个布局被点掉的气泡签名（状态或输入变了签名就变，气泡重新展开）。
// 只放内存：重启后输入由 get_session_last_prompt 补读，未读标记不跨重启。
import { create } from "zustand";

export type UnseenKind = "done" | "failed";

interface SessionPromptState {
  prompts: Record<string, string>;
  /** 最近一次收到 hook 实时推送的时间，有它就不必再去读转录。 */
  liveAt: Record<string, number>;
  unseen: Record<string, UnseenKind>;
  dismissed: Record<string, string>;
  setPrompt: (sessionId: string, prompt: string, live?: boolean) => void;
  markUnseen: (sessionId: string, kind: UnseenKind) => void;
  clearUnseen: (sessionIds: readonly string[]) => void;
  dismiss: (layoutId: string, signature: string) => void;
}

export const useSessionPromptStore = create<SessionPromptState>((set) => ({
  prompts: {},
  liveAt: {},
  unseen: {},
  dismissed: {},
  setPrompt: (sessionId, prompt, live = false) =>
    set((state) => {
      if (state.prompts[sessionId] === prompt && !live) return state;
      return {
        prompts: { ...state.prompts, [sessionId]: prompt },
        liveAt: live ? { ...state.liveAt, [sessionId]: Date.now() } : state.liveAt,
      };
    }),
  markUnseen: (sessionId, kind) =>
    set((state) =>
      state.unseen[sessionId] === kind ? state : { unseen: { ...state.unseen, [sessionId]: kind } },
    ),
  clearUnseen: (sessionIds) =>
    set((state) => {
      const hit = sessionIds.filter((id) => id in state.unseen);
      if (hit.length === 0) return state;
      const unseen = { ...state.unseen };
      for (const id of hit) delete unseen[id];
      return { unseen };
    }),
  dismiss: (layoutId, signature) =>
    set((state) => ({ dismissed: { ...state.dismissed, [layoutId]: signature } })),
}));
