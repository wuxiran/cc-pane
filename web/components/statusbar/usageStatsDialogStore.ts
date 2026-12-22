// 状态栏用量预览「更多」打开的详细使用统计弹窗开关（原设置 → 使用统计页，已移出设置）。
import { create } from "zustand";

interface UsageStatsDialogState {
  open: boolean;
  setOpen: (open: boolean) => void;
}

export const useUsageStatsDialogStore = create<UsageStatsDialogState>((set) => ({
  open: false,
  setOpen: (open) => set({ open }),
}));

export function openUsageStatsDialog(): void {
  useUsageStatsDialogStore.getState().setOpen(true);
}
