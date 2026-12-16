/**
 * 通知卡片窗口（notify-popup）服务：invoke 封装 + 跨窗口事件名。
 *
 * 窗口由后端按需创建 / 无卡即销毁（src-tauri/src/services/notify_popup_window.rs）。
 * 卡片窗口是独立 WebView，读不到主窗口 store：会话命名、定位、弹出终端都要请主窗口代办，
 * 走下面这些事件（emitTo("main", ...)），主窗口侧的处理在 useNotifyPopupBridge。
 * Web 运行时没有多窗口：invokeIfTauri 全部空转，通知照旧走主窗口内 toast。
 */
import { invokeIfTauri } from "./runtime";

export const NOTIFY_POPUP_LABEL = "notify-popup";

/** 后端 → 卡片窗口：全量卡片。 */
export const NOTIFY_POPUP_CARDS_EVENT = "notify-popup:cards";
/** 后端 → 主窗口：卡片窗口已销毁。 */
export const NOTIFY_POPUP_CLOSED_EVENT = "notify-popup:closed";
/** 后端 → 主窗口：这些卡片（= 通知 id）已关闭，标已读。 */
export const NOTIFY_POPUP_DISMISSED_EVENT = "notify-popup:dismissed";
/** 后端 → 主窗口：完成时直接弹出终端。 */
export const NOTIFY_POPUP_AUTO_POP_OUT_EVENT = "notify-popup:auto-pop-out";

/** 卡片窗口 → 主窗口：查看（唤起主窗口并定位会话）。 */
export const NOTIFY_POPUP_VIEW_EVENT = "notify-popup:view";
/** 卡片窗口 → 主窗口：把会话所在终端标签弹成独立窗口。 */
export const NOTIFY_POPUP_POP_OUT_EVENT = "notify-popup:pop-out";
/** 卡片窗口 → 主窗口：去布局（唤起主窗口、切到会话所在布局并聚焦；已弹出的先收回）。 */
export const NOTIFY_POPUP_GO_TO_LAYOUT_EVENT = "notify-popup:go-to-layout";
/** 卡片窗口 → 主窗口：请推一次会话目录。 */
export const NOTIFY_POPUP_REQUEST_DIRECTORY_EVENT = "notify-popup:request-directory";

export type NotifyPopupCategory = "completed" | "failed" | "waiting";

/** 镜像 Rust `PopupCard`。 */
export interface NotifyPopupCard {
  id: string;
  sessionId: string;
  category: NotifyPopupCategory;
  kind: string;
  title: string;
  body?: string | null;
  timestamp: number;
  durationMs?: number | null;
  inputPlaceholder?: string | null;
}

/** 镜像 Rust `WatchEntry`：会话在哪个窗口里当前可见。 */
export interface NotifyWatchEntry {
  sessionId: string;
  windowLabel: string;
}

export interface NotifyPopupSessionRequest {
  sessionId: string;
}

export interface NotifyPopupAutoPopOutRequest {
  cardId: string;
  sessionId: string;
}

export const notifyPopupService = {
  async getCards(): Promise<NotifyPopupCard[]> {
    return (await invokeIfTauri<NotifyPopupCard[]>("get_notify_popup_cards")) ?? [];
  },
  async dismiss(id: string): Promise<void> {
    await invokeIfTauri("dismiss_notify_popup_card", { id });
  },
  async resize(height: number): Promise<void> {
    await invokeIfTauri("resize_notify_popup", { height });
  },
  async reportWatchState(entries: NotifyWatchEntry[]): Promise<void> {
    await invokeIfTauri("report_notify_watch_state", { entries });
  },
  async resolvePopOut(cardId: string, poppedOut: boolean): Promise<void> {
    await invokeIfTauri("resolve_notify_popup_pop_out", { cardId, poppedOut });
  },
};
