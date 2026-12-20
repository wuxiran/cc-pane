// 工作台「主机 / 工作空间 / 项目」筛选。只存隐藏了哪些，之后新出现的取值默认勾上。持久化。
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { EMPTY_HIDDEN, type FilterGroup, type HiddenSets } from "@/lib/workbench/hostFilter";

interface WorkbenchFilterState {
  hidden: HiddenSets;
  /** 勾上 / 取消一个取值 */
  toggle: (group: FilterGroup, key: string) => void;
  /** 整组：全选（visible=true）或全不选（给出要隐藏的全部取值） */
  setGroup: (group: FilterGroup, keys: readonly string[], visible: boolean) => void;
  reset: () => void;
}

function cleanList(value: unknown): string[] {
  return Array.isArray(value) ? [...new Set(value.filter((item): item is string => typeof item === "string"))] : [];
}

export const useWorkbenchFilterStore = create<WorkbenchFilterState>()(
  persist(
    (set) => ({
      hidden: EMPTY_HIDDEN,
      toggle: (group, key) =>
        set((state) => {
          const list = state.hidden[group];
          const next = list.includes(key) ? list.filter((item) => item !== key) : [...list, key];
          return { hidden: { ...state.hidden, [group]: next } };
        }),
      setGroup: (group, keys, visible) =>
        set((state) => {
          const list = state.hidden[group];
          const next = visible ? list.filter((item) => !keys.includes(item)) : [...new Set([...list, ...keys])];
          return { hidden: { ...state.hidden, [group]: next } };
        }),
      reset: () => set({ hidden: EMPTY_HIDDEN }),
    }),
    {
      name: "cc-panes-workbench-filter",
      partialize: (state) => ({ hidden: state.hidden }),
      merge: (persisted, current) => {
        const raw = ((persisted ?? {}) as { hidden?: Partial<Record<FilterGroup, unknown>> }).hidden ?? {};
        const hidden: HiddenSets = { host: cleanList(raw.host), workspace: cleanList(raw.workspace), project: cleanList(raw.project) };
        return { ...current, hidden };
      },
    },
  ),
);
