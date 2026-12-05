import { create } from "zustand";
import type { Update } from "@tauri-apps/plugin-updater";

/**
 * 应用内更新弹框的状态。服务层（updaterService）不依赖 React context，
 * 直接 show() 打开；弹框组件挂在 AppShell 一次，负责下载进度与错误展示。
 */
interface UpdateDialogState {
  /** 弹框组件是否已挂载；未挂载时服务层退回原生确认框 */
  mounted: boolean;
  open: boolean;
  update: Update | null;
  /** 打开时是否有会话在跑（决定是否显示中断警告） */
  busy: boolean;
  /** 关闭时通知等待方（triggerUpdate 的调用者据此解除按钮禁用） */
  onClosed: (() => void) | null;
}

interface UpdateDialogActions {
  setMounted: (mounted: boolean) => void;
  /** 打开弹框；返回的 Promise 在弹框关闭时 resolve（安装成功会直接重启，不再 resolve） */
  show: (update: Update, busy: boolean) => Promise<void>;
  close: () => void;
}

export const useUpdateDialogStore = create<UpdateDialogState & UpdateDialogActions>((set, get) => ({
  mounted: false,
  open: false,
  update: null,
  busy: false,
  onClosed: null,
  setMounted: (mounted) => set({ mounted }),
  show: (update, busy) =>
    new Promise<void>((resolve) => {
      // 已有弹框在等待：先让旧的等待方结束，避免它永远挂着
      get().onClosed?.();
      set({ open: true, update, busy, onClosed: resolve });
    }),
  close: () => {
    const { onClosed } = get();
    set({ open: false, update: null, busy: false, onClosed: null });
    onClosed?.();
  },
}));
