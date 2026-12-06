import { create } from "zustand";
import { usageStatsService } from "@/services/usageStatsService";
import type { UsageActivityResult } from "@/types/usageStats";
import { translateError } from "@/utils";

/** 53 周热力图 = 371 天；趋势图最长看 30 天。 */
export const ACTIVITY_RANGE_DAYS = 371;
export const ACTIVITY_MODEL_DAYS = 30;

interface UsageActivityState {
  workspaceFilter: string | null;
  data: UsageActivityResult | null;
  loading: boolean;
  refreshing: boolean;
  error: string | null;
  load: () => Promise<void>;
  refresh: () => Promise<void>;
  setWorkspaceFilter: (workspaceFilter: string | null) => Promise<void>;
}

/** 首页活跃度面板的数据。离开首页再回来时沿用上次结果，后台静默刷新，不闪骨架。 */
export const useUsageActivityStore = create<UsageActivityState>()((set, get) => ({
  workspaceFilter: null,
  data: null,
  loading: false,
  refreshing: false,
  error: null,

  load: async () => {
    const { workspaceFilter } = get();
    set({ loading: true, error: null });
    try {
      const data = await usageStatsService.queryActivity(ACTIVITY_RANGE_DAYS, ACTIVITY_MODEL_DAYS, workspaceFilter);
      // 加载期间切了工作空间：丢弃过期结果。
      if (get().workspaceFilter === workspaceFilter) set({ data });
    } catch (error) {
      set({ error: translateError(error) });
    } finally {
      set({ loading: false });
    }
  },

  refresh: async () => {
    set({ refreshing: true, error: null });
    try {
      await usageStatsService.refreshUsage();
      await get().load();
    } catch (error) {
      set({ error: translateError(error) });
    } finally {
      set({ refreshing: false });
    }
  },

  setWorkspaceFilter: async (workspaceFilter) => {
    set({ workspaceFilter });
    await get().load();
  },
}));
