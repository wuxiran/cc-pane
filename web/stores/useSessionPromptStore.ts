// 布局条气泡的数据：每个会话最后一次用户输入、「做完/出错但你还没看」标记、
// 以及每个布局被点掉的气泡签名（状态或输入变了签名就变，气泡重新展开）。
// 只放内存：重启后输入由 get_session_last_prompt 补读，未读标记不跨重启。
import { create } from "zustand";

export type UnseenKind = "done" | "failed";

interface SessionPromptState {
  prompts: Record<string, string>;
  /** 最近一次收到 hook 实时推送的时间，有它就不必再去读转录。 */
  liveAt: Record<string, number>;
  /**
   * 这句输入归属的时刻（通知卡「你的输入」做轮次归属用）：hook 实时推送 = 收到时刻；
   * 转录补读 = 发起补读的那一轮的开始时刻；来源不明（重启后补读等）= 不记，不参与归属。
   */
  promptAt: Record<string, number>;
  /** 每个会话最近一轮开始（进入运行态）的时刻。 */
  turnStartedAt: Record<string, number>;
  unseen: Record<string, UnseenKind>;
  dismissed: Record<string, string>;
  /** `at`：这句输入归属的时刻；live 缺省取当前时间，非 live 缺省不记（不参与轮次归属）。 */
  setPrompt: (sessionId: string, prompt: string, live?: boolean, at?: number) => void;
  markTurnStarted: (sessionId: string, at: number) => void;
  markUnseen: (sessionId: string, kind: UnseenKind) => void;
  clearUnseen: (sessionIds: readonly string[]) => void;
  dismiss: (layoutId: string, signature: string) => void;
}

export const useSessionPromptStore = create<SessionPromptState>((set) => ({
  prompts: {},
  liveAt: {},
  promptAt: {},
  turnStartedAt: {},
  unseen: {},
  dismissed: {},
  setPrompt: (sessionId, prompt, live = false, at) =>
    set((state) => {
      const stamp = at ?? (live ? Date.now() : undefined);
      if (state.prompts[sessionId] === prompt && !live && stamp === undefined) return state;
      const promptAt = { ...state.promptAt };
      // 换了一句但来源时刻不明：旧时刻不能张冠李戴到新句子上。
      if (stamp !== undefined) promptAt[sessionId] = stamp;
      else if (state.prompts[sessionId] !== prompt) delete promptAt[sessionId];
      return {
        prompts: { ...state.prompts, [sessionId]: prompt },
        liveAt: live ? { ...state.liveAt, [sessionId]: Date.now() } : state.liveAt,
        promptAt,
      };
    }),
  markTurnStarted: (sessionId, at) =>
    set((state) => ({ turnStartedAt: { ...state.turnStartedAt, [sessionId]: at } })),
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
