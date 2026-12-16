// 主窗口 ↔ 通知卡片窗口（notify-popup）的桥。
//
// 卡片窗口是独立 WebView，读不到主窗口的布局 / 终端状态，所以：
// - 「查看」「弹出终端」由卡片窗口发事件，主窗口在这里代办（复用通知点击 / 标签弹出的现有路径）；
// - 「完成时直接弹出终端」由后端发事件，主窗口弹出后回执，失败时后端回退成卡片；
// - 卡片关闭后主窗口把对应通知标已读；
// - 主窗口持续上报「哪些会话在哪个窗口可见」，后端据此判断「正盯着」（不弹 / 看到即收卡）。
// 会话目录（标题 / 项目 / CLI）由 useCCChanActions 的目录发布器一并推给卡片窗口。
import { useEffect } from "react";
import { listenCCChan } from "@/ccchan/listen";
import {
  focusNotificationSession,
  goToNotificationLayout,
  popOutNotificationSession,
} from "@/components/notifications/notificationActions";
import { toastErr } from "@/lib/feedback";
import i18n from "@/i18n";
import { collectTabs, collectTerminalSessionIdsWithSaved } from "@/lib/paneSessions";
import { eachLayoutTreeWithStarred } from "@/lib/paneTree";
import {
  NOTIFY_POPUP_AUTO_POP_OUT_EVENT,
  NOTIFY_POPUP_DISMISSED_EVENT,
  NOTIFY_POPUP_GO_TO_LAYOUT_EVENT,
  NOTIFY_POPUP_POP_OUT_EVENT,
  NOTIFY_POPUP_VIEW_EVENT,
  notifyPopupService,
  type NotifyPopupAutoPopOutRequest,
  type NotifyPopupSessionRequest,
  type NotifyWatchEntry,
} from "@/services/notifyPopupService";
import { QUICK_TERMINAL_LABEL } from "@/services/quickTerminalService";
import { invokeIfTauri, isTauriRuntime } from "@/services/runtime";
import { usePanesStore } from "@/stores";
import { useNotificationStore } from "@/stores/useNotificationStore";
import { getQuickTerminalSessionId, useQuickTerminalSessionStore } from "@/stores/useQuickTerminalSessionStore";
import { useTabViewStateStore, type ViewAggregate } from "@/stores/useTabViewStateStore";
import type { LayoutEntry, PaneNode } from "@/types";

const WATCH_REPORT_DEBOUNCE_MS = 150;

export interface WatchDerivationInput {
  aggregate: Record<string, ViewAggregate>;
  layouts: Array<Pick<LayoutEntry, "id" | "rootPane">>;
  currentLayoutId: string;
  currentRootPane: PaneNode;
  poppedOutTabs: ReadonlySet<string>;
  quickTerminalSessionId: string | null;
}

/**
 * 「会话 → 可见于哪个窗口」。纯函数，便于测试。
 * - 弹出的标签：在 `popup-<tabId>` 窗口里（弹出期间主窗口只剩占位符，不算主窗口可见）；
 * - 主窗口里可见（任一视图可见）的标签：在 `main`；
 * - 快捷终端会话：在快捷终端窗口。
 * 是否「正盯着」还要看该窗口有没有焦点，那一步在后端判断（焦点是后端确知的事实）。
 */
export function deriveWatchEntries(input: WatchDerivationInput): NotifyWatchEntry[] {
  const entries: NotifyWatchEntry[] = [];
  const seen = new Set<string>();
  const push = (sessionId: string, windowLabel: string) => {
    const key = `${sessionId}\u0000${windowLabel}`;
    if (seen.has(key)) return;
    seen.add(key);
    entries.push({ sessionId, windowLabel });
  };
  // 含星标镜像布局：镜像标签可见同样算「在主窗口可见」。
  eachLayoutTreeWithStarred({
    layouts: input.layouts,
    currentLayoutId: input.currentLayoutId,
    rootPane: input.currentRootPane,
  }, (tree) => {
    for (const tab of collectTabs(tree)) {
      const label = input.poppedOutTabs.has(tab.id)
        ? `popup-${tab.id}`
        : input.aggregate[tab.id]?.anyVisible ? "main" : null;
      if (!label) continue;
      for (const sessionId of collectTerminalSessionIdsWithSaved(tab)) push(sessionId, label);
    }
  });
  if (input.quickTerminalSessionId) push(input.quickTerminalSessionId, QUICK_TERMINAL_LABEL);
  return entries.sort((a, b) =>
    a.sessionId === b.sessionId
      ? a.windowLabel.localeCompare(b.windowLabel)
      : a.sessionId.localeCompare(b.sessionId));
}

function currentWatchEntries(): NotifyWatchEntry[] {
  const panes = usePanesStore.getState();
  return deriveWatchEntries({
    aggregate: useTabViewStateStore.getState().aggregate,
    layouts: panes.layouts,
    currentLayoutId: panes.currentLayoutId,
    currentRootPane: panes.rootPane,
    poppedOutTabs: panes.poppedOutTabs,
    quickTerminalSessionId: getQuickTerminalSessionId(),
  });
}

/** 订阅可见性 / 布局变化，去抖后上报；主窗口获得焦点时立即上报（后端借此收起已看到的卡）。 */
function startWatchReporter(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let lastKey = "";
  const report = (force: boolean) => {
    timer = undefined;
    const entries = currentWatchEntries();
    const key = entries.map((e) => `${e.sessionId}@${e.windowLabel}`).join(",");
    if (!force && key === lastKey) return;
    lastKey = key;
    void notifyPopupService.reportWatchState(entries).catch((error) => {
      lastKey = "";
      console.warn("[notify-popup] report watch state failed:", error);
    });
  };
  const schedule = () => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => report(false), WATCH_REPORT_DEBOUNCE_MS);
  };
  const onFocus = () => {
    if (timer) clearTimeout(timer);
    report(true);
  };
  const unsubscribers = [
    useTabViewStateStore.subscribe(schedule),
    usePanesStore.subscribe(schedule),
    useQuickTerminalSessionStore.subscribe(schedule),
  ];
  window.addEventListener("focus", onFocus);
  report(true);
  return () => {
    if (timer) clearTimeout(timer);
    unsubscribers.forEach((fn) => fn());
    window.removeEventListener("focus", onFocus);
  };
}

async function showMainWindow(): Promise<void> {
  await invokeIfTauri("focus_ccchan_main");
}

/** 「查看」：主窗口唤到前台并定位会话（与 ccchan / 通知卡点击同一路径）。 */
export async function viewSessionFromPopup(sessionId: string): Promise<void> {
  await showMainWindow();
  await focusNotificationSession(sessionId);
}

/**
 * 「去布局」：主窗口唤到前台，切到会话所在布局并聚焦；标签已弹出就先收回主窗口。
 * 会话已不在任何布局（卡片发出后标签被关 / 目录过期）时退回「查看」的定位口径。
 */
export async function goToLayoutFromPopup(sessionId: string): Promise<void> {
  await showMainWindow();
  if (await goToNotificationLayout(sessionId)) return;
  await focusNotificationSession(sessionId);
}

/** 「弹出终端」：弹不出（不在布局 / 不是活终端）就退回「查看」，让这一下点击总有结果。 */
export async function popOutSessionFromPopup(sessionId: string): Promise<void> {
  let popped = false;
  try {
    popped = await popOutNotificationSession(sessionId);
  } catch (error) {
    toastErr(i18n.t("notifyPopup.popOutFailed", { ns: "notifications", error: String(error) }));
  }
  if (!popped) await viewSessionFromPopup(sessionId);
}

/** 「完成时直接弹出终端」：结果回执给后端，失败由后端回退成卡片。 */
export async function autoPopOutFromBackend(request: NotifyPopupAutoPopOutRequest): Promise<void> {
  let popped = false;
  try {
    popped = await popOutNotificationSession(request.sessionId);
  } catch (error) {
    console.warn("[notify-popup] auto pop-out failed:", error);
  }
  await notifyPopupService.resolvePopOut(request.cardId, popped);
}

export function useNotifyPopupBridge(): void {
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const dispose = [
      listenCCChan<NotifyPopupSessionRequest>(NOTIFY_POPUP_VIEW_EVENT, ({ payload }) => {
        if (!payload?.sessionId) return;
        void viewSessionFromPopup(payload.sessionId)
          .catch((error) => console.warn("[notify-popup] view session:", error));
      }),
      listenCCChan<NotifyPopupSessionRequest>(NOTIFY_POPUP_POP_OUT_EVENT, ({ payload }) => {
        if (!payload?.sessionId) return;
        void popOutSessionFromPopup(payload.sessionId)
          .catch((error) => console.warn("[notify-popup] pop out session:", error));
      }),
      listenCCChan<NotifyPopupSessionRequest>(NOTIFY_POPUP_GO_TO_LAYOUT_EVENT, ({ payload }) => {
        if (!payload?.sessionId) return;
        void goToLayoutFromPopup(payload.sessionId)
          .catch((error) => console.warn("[notify-popup] go to layout:", error));
      }),
      listenCCChan<NotifyPopupAutoPopOutRequest>(NOTIFY_POPUP_AUTO_POP_OUT_EVENT, ({ payload }) => {
        if (!payload?.cardId || !payload.sessionId) return;
        void autoPopOutFromBackend(payload)
          .catch((error) => console.warn("[notify-popup] auto pop-out:", error));
      }),
      listenCCChan<string[]>(NOTIFY_POPUP_DISMISSED_EVENT, ({ payload }) => {
        if (!Array.isArray(payload)) return;
        const { markRead } = useNotificationStore.getState();
        payload.forEach((id) => markRead(id));
      }),
      startWatchReporter(),
    ];
    return () => dispose.forEach((fn) => fn());
  }, []);
}
