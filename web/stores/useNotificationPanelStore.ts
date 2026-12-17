// 右下角通知区的摆放：固定（点了去处理也不收起面板）和拖到的位置（相对右下角的偏移）。持久化。
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { useNotificationStore } from "./useNotificationStore";

export interface PanelOffset {
  x: number;
  y: number;
}

interface NotificationPanelState {
  pinned: boolean;
  offset: PanelOffset;
  setPinned: (pinned: boolean) => void;
  setOffset: (offset: PanelOffset) => void;
}

export const useNotificationPanelStore = create<NotificationPanelState>()(
  persist(
    (set) => ({
      pinned: false,
      offset: { x: 0, y: 0 },
      setPinned: (pinned) => set({ pinned }),
      setOffset: (offset) => set({ offset }),
    }),
    {
      name: "cc-panes-notification-panel",
      merge: (persisted, current) => {
        const p = (persisted ?? {}) as Partial<NotificationPanelState>;
        const ok = (v: unknown) => typeof v === "number" && Number.isFinite(v);
        return {
          ...current,
          pinned: p.pinned === true,
          offset: p.offset && ok(p.offset.x) && ok(p.offset.y) ? { x: p.offset.x, y: p.offset.y } : current.offset,
        };
      },
    },
  ),
);

/** 点了某条去处理之后：没固定就收起面板。 */
export function closeHistoryAfterAction(): void {
  if (!useNotificationPanelStore.getState().pinned) useNotificationStore.getState().setHistoryOpen(false);
}

/**
 * 拖动后的偏移收在窗口内：面板（宽 w、高 h，默认贴右下角 right/bottom 边距）至少留 margin 在屏幕里。
 * x 往左为负，y 往上为负。
 */
export function clampOffset(
  offset: PanelOffset,
  box: { width: number; height: number },
  viewport: { width: number; height: number },
  base: { right: number; bottom: number },
  margin = 8,
): PanelOffset {
  const minX = -(viewport.width - base.right - box.width - margin);
  const maxX = base.right - margin;
  const minY = -(viewport.height - base.bottom - box.height - margin);
  const maxY = base.bottom - margin;
  const clamp = (v: number, lo: number, hi: number) => Math.round(Math.min(Math.max(v, Math.min(lo, hi)), hi));
  return { x: clamp(offset.x, minX, maxX), y: clamp(offset.y, minY, maxY) };
}
