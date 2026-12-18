import { create } from "zustand";

interface ScheduleDialogState {
  /** 正在为哪张卡设定时；scheduleId = 编辑哪一条（不给 = 新建） */
  target: { taskId: string; scheduleId?: string } | null;
  open: (taskId: string, scheduleId?: string) => void;
  close: () => void;
}

/** 「设置定时…」弹窗的开关：右键菜单、详情面板都能开，弹窗在工作台里只挂一份。 */
export const useScheduleDialogStore = create<ScheduleDialogState>((set) => ({
  target: null,
  open: (taskId, scheduleId) => set({ target: { taskId, scheduleId } }),
  close: () => set({ target: null }),
}));

export function openScheduleDialog(taskId: string, scheduleId?: string): void {
  useScheduleDialogStore.getState().open(taskId, scheduleId);
}
