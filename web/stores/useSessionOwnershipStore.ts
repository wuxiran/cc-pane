// 会话归属登记（运行时，不持久化）：sessionId → 拥有它的终端格子
// （layoutId::tabId::leafId）+ 认领它的挂载实例（instance）。
//
// 只是「谁先认领」的记录；归属是否仍然有效由 stores/panes/sessionReferences.ts 的
// resolveSessionOwner 对照布局树判定（格子被关 / 改挂别的会话 / 被阻断后登记自动失效），
// 所以这里不需要、也不应该在关标签时手动清理。
//
// instance 区分同一格子的新旧挂载（remount 时旧实例的创建请求可能晚到）：旧实例回滚
// 绝不能杀新实例已认领/绑定的会话；release 也只释放自己那次认领。
import { create } from "zustand";

export interface SessionOwnerClaim {
  leafKey: string;
  instance: string;
}

interface SessionOwnershipState {
  owners: Readonly<Record<string, SessionOwnerClaim>>;
  setOwner: (sessionId: string, leafKey: string, instance?: string) => void;
  clearOwner: (sessionId: string, leafKey: string, instance?: string) => void;
}

/** 店内动作（非挂载实例）认领时用的实例名。 */
export const STORE_CLAIM_INSTANCE = "store";

let instanceCounter = 0;
/** 每个挂载实例（TerminalView 组件实例）取一个新 token。 */
export function nextMountInstance(): string {
  instanceCounter += 1;
  return `mount-${instanceCounter}`;
}

/** 存活挂载实例 → 它所在格子的键。挂载时登记、卸载时注销。 */
const liveMounts = new Map<string, string>();

export function markMountLive(instance: string, leafKey: string): void {
  liveMounts.set(instance, leafKey);
}

export function markMountDead(instance: string): void {
  liveMounts.delete(instance);
}

export function isMountLive(instance: string): boolean {
  return liveMounts.has(instance);
}

/** 同一格子是否有 except 之外的存活挂载实例。 */
export function hasLiveMountFor(leafKey: string, except: string): boolean {
  for (const [instance, key] of liveMounts) {
    if (key === leafKey && instance !== except) return true;
  }
  return false;
}

export const useSessionOwnershipStore = create<SessionOwnershipState>((set) => ({
  owners: {},
  setOwner: (sessionId, leafKey, instance = STORE_CLAIM_INSTANCE) => set((state) => {
    const current = state.owners[sessionId];
    if (current && current.leafKey === leafKey && current.instance === instance) return state;
    return { owners: { ...state.owners, [sessionId]: { leafKey, instance } } };
  }),
  clearOwner: (sessionId, leafKey, instance) => set((state) => {
    const current = state.owners[sessionId];
    if (!current || current.leafKey !== leafKey) return state;
    if (instance !== undefined && current.instance !== instance) return state;
    const owners = { ...state.owners };
    delete owners[sessionId];
    return { owners };
  }),
}));
