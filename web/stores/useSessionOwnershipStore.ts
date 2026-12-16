// 会话归属登记（运行时，不持久化）：sessionId → 拥有它的终端格子（tabId::leafId）。
//
// 只是「谁先认领」的记录；归属是否仍然有效由 stores/panes/sessionReferences.ts 的
// resolveSessionOwner 对照布局树判定（格子被关 / 改挂别的会话 / 被阻断后登记自动失效），
// 所以这里不需要、也不应该在关标签时手动清理。
import { create } from "zustand";

interface SessionOwnershipState {
  owners: Readonly<Record<string, string>>;
  setOwner: (sessionId: string, leafKey: string) => void;
  clearOwner: (sessionId: string, leafKey: string) => void;
}

export const useSessionOwnershipStore = create<SessionOwnershipState>((set) => ({
  owners: {},
  setOwner: (sessionId, leafKey) => set((state) => (
    state.owners[sessionId] === leafKey ? state : { owners: { ...state.owners, [sessionId]: leafKey } }
  )),
  clearOwner: (sessionId, leafKey) => set((state) => {
    if (state.owners[sessionId] !== leafKey) return state;
    const owners = { ...state.owners };
    delete owners[sessionId];
    return { owners };
  }),
}));
