import { create } from "zustand";

interface TabScheduleDialogState {
  /** 正在看哪个标签的定时；null = 关着 */
  tabId: string | null;
  open: (tabId: string) => void;
  close: () => void;
}

/** 「定时任务」弹窗的开关：右键菜单、标签上的时钟都能开，弹窗在主窗口里只挂一份。 */
export const useTabScheduleDialogStore = create<TabScheduleDialogState>((set) => ({
  tabId: null,
  open: (tabId) => set({ tabId }),
  close: () => set({ tabId: null }),
}));
