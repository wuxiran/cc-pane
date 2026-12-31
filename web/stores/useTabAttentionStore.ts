// 标签的「请求注意」标记（docs/78）。
//
// 场景：一个 agent 会话在后台跑完了、出错了、或者停下来等你回答，而你正在
// 别的标签干活——现在完全没有提示，只能靠自己想起来去翻。
//
// 与通知系统的分工：通知是**打断**（系统级弹窗，有打扰闸门管着），这里是
// **不打断的标记**（标签上一个红点），用户扫一眼就知道哪个标签有事。
//
// 完成标记保留到用户显式确认；出错和等待输入仍按可见性聚合自动清除。
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";

export type AttentionReason = "completed" | "error" | "waiting-input";

export interface AttentionEntry {
  reason: AttentionReason;
  at: number;
}

interface TabAttentionState {
  /** owner（通常是 tabId）→ 待处理的注意标记 */
  entries: Record<string, AttentionEntry>;
  /** 标记有事发生。已有标记时按优先级覆盖：error > waiting-input > completed。 */
  markAttention: (owner: string, reason: AttentionReason, at?: number) => void;
  clearAttention: (owner: string) => void;
  acknowledgeCompletion: (owner: string, at: number) => void;
  hasAttention: (owner: string) => boolean;
  getAttention: (owner: string) => AttentionEntry | undefined;
}

const PRIORITY: Record<AttentionReason, number> = {
  error: 3,
  "waiting-input": 2,
  completed: 1,
};

export const TAB_ATTENTION_STORAGE_KEY = "cc-panes-tab-attention";

function accessAttentionStorage<Value>(operation: (storage: Storage) => Value, fallback: Value): Value {
  if (typeof window === "undefined") return fallback;
  try {
    return operation(window.localStorage);
  } catch (error) {
    console.warn("[tab-attention] Local storage unavailable", error);
    return fallback;
  }
}

function completedEntries(entries: unknown): Record<string, AttentionEntry> {
  if (!entries || typeof entries !== "object" || Array.isArray(entries)) return {};
  return Object.fromEntries(Object.entries(entries).flatMap(([owner, entry]) => {
    if (!owner.trim() || !entry || typeof entry !== "object" || Array.isArray(entry)) return [];
    if (entry.reason !== "completed" || typeof entry.at !== "number") return [];
    if (!Number.isSafeInteger(entry.at) || entry.at <= 0 || entry.at > 8_640_000_000_000_000) return [];
    return [[owner, { reason: "completed", at: entry.at }]];
  }));
}

export const useTabAttentionStore = create<TabAttentionState>()(
  persist(
    (set, get) => ({
      entries: {},

      markAttention: (owner, reason, at = Date.now()) => {
        const current = get().entries[owner];
        if (current && PRIORITY[current.reason] > PRIORITY[reason]) return;
        if (current && current.reason === reason && (reason !== "completed" || at <= current.at)) return;
        set((state) => ({ entries: { ...state.entries, [owner]: { reason, at } } }));
      },

      clearAttention: (owner) => {
        if (!get().entries[owner]) return;
        set((state) => {
          const entries = { ...state.entries };
          delete entries[owner];
          return { entries };
        });
      },

      acknowledgeCompletion: (owner, at) => {
        const current = get().entries[owner];
        if (current?.reason !== "completed" || current.at !== at) return;
        get().clearAttention(owner);
      },

      hasAttention: (owner) => Boolean(get().entries[owner]),
      getAttention: (owner) => get().entries[owner],
    }),
    {
      name: TAB_ATTENTION_STORAGE_KEY,
      storage: createJSONStorage(() => ({
        getItem: (name) => accessAttentionStorage((storage) => storage.getItem(name), null),
        setItem: (name, value) => accessAttentionStorage((storage) => storage.setItem(name, value), undefined),
        removeItem: (name) => accessAttentionStorage((storage) => storage.removeItem(name), undefined),
      })),
      partialize: (state) => ({ entries: completedEntries(state.entries) }),
      merge: (persistedState, currentState) => ({
        ...currentState,
        entries: {
          ...completedEntries((persistedState as { entries?: unknown } | null)?.entries),
          ...currentState.entries,
        },
      }),
      onRehydrateStorage: () => (_state, error) => {
        if (error) console.warn("[tab-attention] Failed to restore completion attention", error);
      },
    },
  ),
);
