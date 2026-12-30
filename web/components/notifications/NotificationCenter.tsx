import { isSessionSnoozed, listenNotificationPreferences, useNotificationPreferencesStore } from "@/stores/useNotificationPreferencesStore";
// 右下角统一通知中心：update 卡（置顶、保留独立状态机）+ 通知卡片栈 + 历史面板。
// 职责：持有 fixed 定位容器；新通知过闸门后准入栈；调度自动消失。
// 被闸门挡下的通知不丢——已在历史里（未读），StatusBar 铃铛 badge 可见。
import { useCallback, useEffect, useRef, type PointerEvent as ReactPointerEvent } from "react";
import UpdateNotification from "@/components/update/UpdateNotification";
import { checkInterruptGateLive } from "@/lib/interruptGate";
import { autoDismissMs, classifyNotification } from "@/lib/notificationTaxonomy";
import { useNotificationStore } from "@/stores/useNotificationStore";
import type { OpenTerminal } from "@/components/workbench/workbenchActions";
import { clampOffset, useNotificationPanelStore } from "@/stores/useNotificationPanelStore";
import NotificationHistoryPanel from "./NotificationHistoryPanel";
import LowDiskNotification from "./LowDiskNotification";
import NotificationToastStack from "./NotificationToastStack";

/** 默认贴右下角的边距（原 bottom-11 right-3）。 */
const BASE = { right: 12, bottom: 44 };

export default function NotificationCenter({ onOpenTerminal }: { onOpenTerminal?: OpenTerminal }) {
  const notifications = useNotificationStore((state) => state.notifications);
  const activeToastIds = useNotificationStore((state) => state.activeToastIds);
  const historyOpen = useNotificationStore((state) => state.historyOpen);
  const preferences = useNotificationPreferencesStore(s => s.preferences);
  const offset = useNotificationPanelStore((state) => state.offset);
  const boxRef = useRef<HTMLDivElement>(null);

  // 拖面板标题栏挪动整个通知区（面板与通知卡一起）；双击标题栏回到右下角
  const onPointerDown = useCallback((event: ReactPointerEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement;
    if (event.button !== 0 || !target.closest("[data-notification-drag-handle]") || target.closest("button,input,textarea,a")) return;
    const box = boxRef.current;
    if (!box) return;
    event.preventDefault();
    const start = { x: event.clientX, y: event.clientY };
    const from = useNotificationPanelStore.getState().offset;
    const move = (e: PointerEvent) => {
      const rect = box.getBoundingClientRect();
      useNotificationPanelStore.getState().setOffset(
        clampOffset(
          { x: from.x + e.clientX - start.x, y: from.y + e.clientY - start.y },
          { width: rect.width, height: rect.height },
          { width: window.innerWidth, height: window.innerHeight },
          BASE,
        ),
      );
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  }, []);

  // 窗口缩小后把拖远的位置收回来
  useEffect(() => {
    const refit = () => {
      const box = boxRef.current;
      if (!box) return;
      const rect = box.getBoundingClientRect();
      const store = useNotificationPanelStore.getState();
      const next = clampOffset(store.offset, rect, { width: window.innerWidth, height: window.innerHeight }, BASE);
      if (next.x !== store.offset.x || next.y !== store.offset.y) store.setOffset(next);
    };
    refit();
    window.addEventListener("resize", refit);
    return () => window.removeEventListener("resize", refit);
  }, [historyOpen]);
  // 开始静音（不论从面板、卡片窗口还是托盘）：主窗口里已经弹着的卡片也一并收起，仍留在历史里
  const mutedUntil = preferences.globalPauseUntil;
  useEffect(() => {
    if (mutedUntil && mutedUntil > Date.now()) useNotificationStore.setState({ activeToastIds: [] });
  }, [mutedUntil]);
  const preferencesReady = useNotificationPreferencesStore(s => s.ready);
  useEffect(() => {
    let stopped = false; let unlisten: (() => void) | null = null;
    void useNotificationPreferencesStore.getState().load();
    void listenNotificationPreferences().then(fn => { if (stopped) fn(); else unlisten = fn; })
      .catch(error => console.warn("Notification preference listener failed", error));
    return () => { stopped = true; unlisten?.(); };
  }, []);
  useEffect(() => {
    const ends = Object.values(preferences.sessionSnoozes);
    if (!ends.length) return;
    const timer = setTimeout(() => useNotificationPreferencesStore.getState().prune(), Math.max(1, Math.min(...ends) - Date.now()));
    return () => clearTimeout(timer);
  }, [preferences]);

  // 已做过准入判定的通知（无论过没过闸门）不再重判：被挡的静默留在历史，不补弹
  const processedIdsRef = useRef<Set<string>>(new Set());
  // 每张卡的入栈时刻，自动消失的计时基准
  const shownAtRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    if (!preferencesReady) return;
    const { showToast } = useNotificationStore.getState();
    for (const record of notifications) {
      if (processedIdsRef.current.has(record.id)) continue;
      processedIdsRef.current.add(record.id);
      if (record.localSuppressed || isSessionSnoozed(record.sessionId)) continue;
      // 已由独立通知卡片窗口接手（docs: notify-popup）：同一件事不在主窗口再弹一张。
      if (record.popupDelivered) continue;
      if (record.read) continue; // sessionStorage 恢复的历史不重新弹
      const { interruptClass } = classifyNotification(record);
      if (checkInterruptGateLive(interruptClass) !== null) continue;
      shownAtRef.current.set(record.id, Date.now());
      showToast(record.id);
    }
    // 防泄漏：ring 截断后同步收缩
    if (processedIdsRef.current.size > 300) {
      const alive = new Set(notifications.map((n) => n.id));
      processedIdsRef.current = new Set(
        [...processedIdsRef.current].filter((id) => alive.has(id)),
      );
    }
  }, [notifications, preferencesReady, preferences]);

  // 自动消失：info/success 按入栈时刻 + 8s；askInput 已回传后按 respondedAt + 8s
  useEffect(() => {
    const timers: number[] = [];
    const now = Date.now();
    for (const id of activeToastIds) {
      const record = notifications.find((n) => n.id === id);
      if (!record) continue;
      const classification = classifyNotification(record);
      let dismissAt: number | null = null;
      if (record.respondedAt !== undefined) {
        dismissAt = record.respondedAt + 8_000;
      } else {
        const ttl = autoDismissMs(classification);
        if (ttl !== null) {
          dismissAt = (shownAtRef.current.get(id) ?? now) + ttl;
        }
      }
      if (dismissAt === null) continue;
      timers.push(
        window.setTimeout(() => {
          useNotificationStore.getState().dismissToast(id);
          shownAtRef.current.delete(id);
        }, Math.max(0, dismissAt - now)),
      );
    }
    return () => timers.forEach((timer) => window.clearTimeout(timer));
  }, [activeToastIds, notifications]);

  return (
    <div
      ref={boxRef}
      data-testid="notification-center"
      className="fixed z-40 flex w-[min(380px,calc(100vw-24px))] flex-col items-stretch gap-2"
      style={{ right: BASE.right, bottom: BASE.bottom, transform: offset.x || offset.y ? `translate(${offset.x}px, ${offset.y}px)` : undefined }}
      onPointerDown={onPointerDown}
      onDoubleClick={(event) => {
        const target = event.target as HTMLElement;
        if (target.closest("[data-notification-drag-handle]") && !target.closest("button")) {
          useNotificationPanelStore.getState().setOffset({ x: 0, y: 0 });
        }
      }}
    >
      {historyOpen ? (
        <NotificationHistoryPanel onOpenTerminal={onOpenTerminal} />
      ) : (
        <>
          {/* update 卡永远置顶、不受栈容量折叠；显示时机由其自身状态机 + 闸门决定 */}
          <UpdateNotification />
          <LowDiskNotification />
          <NotificationToastStack />
        </>
      )}
    </div>
  );
}
