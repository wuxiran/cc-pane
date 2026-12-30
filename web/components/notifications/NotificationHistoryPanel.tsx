import { SnoozedNotifications } from "./NotificationPreferenceControls";
// 通知面板：铃铛展开。上半「需要你」（还没处理的），下半「最近」（已发生的）。
// 「最近」按会话合并：一个会话只占一行，显示最新一条，其余可展开；标题是会话名，
// 一眼看出是谁，而不是一排同样的「需要你输入」。
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { BellOff, CheckCheck, Pin, PinOff, Trash2, X } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import {
  classifyNotification,
  isSystemNotification,
  type NotificationSeverity,
} from "@/lib/notificationTaxonomy";
import { notificationBody } from "@/lib/notificationText";
import type { OpenTerminal } from "@/components/workbench/workbenchActions";
import { isTauriRuntime } from "@/services/runtime";
import { useNotificationPreferencesStore } from "@/stores/useNotificationPreferencesStore";
import { usePanesStore } from "@/stores/usePanesStore";
import {
  selectUnreadCount,
  useNotificationStore,
  type NotificationRecord,
} from "@/stores/useNotificationStore";
import {
  displayTitle,
  focusNotificationSession,
  formatRelativeTime,
  goToNotificationLayout,
  jumpToNotificationTask,
  locateNotificationSession,
  popOutOrFocusNotificationSession,
} from "./notificationActions";
import SessionLocationActions from "./SessionLocationActions";
import { closeHistoryAfterAction, useNotificationPanelStore } from "@/stores/useNotificationPanelStore";
import NotificationDoneSection from "./NotificationDoneSection";
import { MutedBanner, MuteDurationPicker, useActiveMute } from "./NotificationMuteControls";
import NotificationPendingSection from "./NotificationPendingSection";
import { usePendingItems } from "./usePendingItems";
import NotificationPromptLine from "./NotificationPromptLine";
import { useNotificationLocationVersion } from "./useNotificationSessionLocation";

type HistoryFilter = "all" | "errors" | "completed" | "system";

const SEVERITY_DOT: Record<NotificationSeverity, string> = {
  error: "var(--app-status-danger)",
  warning: "var(--app-status-warning)",
  success: "var(--app-status-success)",
  info: "var(--app-accent)",
};

function matchesFilter(record: NotificationRecord, filter: HistoryFilter): boolean {
  // 「全部」必须真的是全部。铃铛徽章与折叠条数的是 selectUnreadCount（全量未读，含系统），
  // 这里再减掉系统通知，未读全是系统事件时就会出现"徽章 7 条、默认视图暂无通知"——
  // 人看得见计数却找不到内容，也就无从判断该不该清。降噪交给「系统」这个子集筛选表达，
  // 不靠让「全部」名不副实。
  if (filter === "all") return true;
  if (filter === "system") return isSystemNotification(record);
  const { severity } = classifyNotification(record);
  return filter === "errors" ? severity === "error" : severity === "success";
}

interface HistoryGroup {
  key: string;
  latest: NotificationRecord;
  /** 同一会话（或同 groupKey 短时间连发）里更早的通知。 */
  older: NotificationRecord[];
}

/** 有会话的按会话合并；没有会话的沿用旧口径：同 kind + groupKey 且 5s 内折为一条。 */
export function groupNotifications(notifications: readonly NotificationRecord[]): HistoryGroup[] {
  const groups: HistoryGroup[] = [];
  const open = new Map<string, HistoryGroup>();
  for (const item of notifications) {
    const key = item.sessionId
      ? `session:${item.sessionId}`
      : item.groupKey ? `${item.kind}:${item.groupKey}` : item.id;
    const group = open.get(key);
    if (group && (item.sessionId || Math.abs(group.latest.timestamp - item.timestamp) <= 5_000)) {
      group.older.push(item);
      continue;
    }
    const next = { key: `${key}:${item.id}`, latest: item, older: [] };
    groups.push(next);
    open.set(key, next);
  }
  return groups;
}

export default function NotificationHistoryPanel({ onOpenTerminal }: { onOpenTerminal?: OpenTerminal }) {
  const { t } = useTranslation("notifications");
  const notifications = useNotificationStore((state) => state.notifications);
  const markRead = useNotificationStore((state) => state.markRead);
  const markAllRead = useNotificationStore((state) => state.markAllRead);
  const clear = useNotificationStore((state) => state.clear);
  const setHistoryOpen = useNotificationStore((state) => state.setHistoryOpen);
  const pinned = useNotificationPanelStore((state) => state.pinned);
  const setPinned = useNotificationPanelStore((state) => state.setPinned);
  const mutedUntil = useActiveMute(useNotificationPreferencesStore((state) => state.preferences.globalPauseUntil));
  const setMute = useNotificationPreferencesStore((state) => state.mute);
  const [mutePickerOpen, setMutePickerOpen] = useState(false);
  const [filter, setFilter] = useState<HistoryFilter>("all");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const pending = usePendingItems();
  const pendingSessions = useMemo(
    () => new Set(pending.flatMap((item) => (item.sessionId ? [item.sessionId] : []))),
    [pending],
  );
  // 行尾按钮的布局提示要跟着布局改名 / tab 挪动刷新：订阅定位依赖，变化即重渲染逐行重算。
  useNotificationLocationVersion();

  const unreadCount = selectUnreadCount({ notifications });
  // 还在等你的会话已经列在「需要你」里，它的「需要你输入」记录不在下面再出现一遍。
  const groups = useMemo(() => {
    const waiting = new Set(pending.map((item) => item.sessionId));
    return groupNotifications(
      notifications.filter(
        (n) => matchesFilter(n, filter) && !(n.kind === "waiting_input" && n.sessionId && waiting.has(n.sessionId)),
      ),
    );
  }, [filter, notifications, pending]);

  const filters: Array<{ id: HistoryFilter; label: string }> = [
    { id: "all", label: t("center.filterAll") },
    { id: "errors", label: t("center.filterErrors") },
    { id: "completed", label: t("center.filterCompleted") },
    { id: "system", label: t("center.filterSystem") },
  ];

  const markGroupRead = ({ latest, older }: HistoryGroup) => {
    for (const record of [latest, ...older]) markRead(record.id);
  };

  const openGroup = (group: HistoryGroup) => {
    const record = group.latest;
    markGroupRead(group);
    if (record.taskBindingId) {
      jumpToNotificationTask(record.taskBindingId);
      closeHistoryAfterAction();
      return;
    }
    if (record.sessionId) {
      // focusNotificationSession 现在要等弹出窗口聚焦结果（F7.3），故异步：
      // 定位成功才关面板，会话已不在任何布局则留着面板让用户看到。
      void focusNotificationSession(record.sessionId).then((focused) => {
        if (focused) closeHistoryAfterAction();
      });
    }
  };

  // 行尾的「弹出终端 / 去布局」：与点行（聚焦会话，弹出态唤起弹出窗口）并列的两个显式去向。
  const runSessionAction = (group: HistoryGroup, action: () => Promise<boolean>) => {
    markGroupRead(group);
    void action().then((done) => {
      if (done) closeHistoryAfterAction();
    });
  };

  return (
    <div
      id="notification-history-panel"
      data-testid="notification-history-panel"
      className="flex w-full flex-col overflow-hidden rounded-xl border border-[var(--app-border)] bg-[var(--app-panel-bg)] shadow-lg motion-safe:animate-in motion-safe:slide-in-from-bottom-2 motion-safe:fade-in motion-safe:duration-[var(--dur-slow)] motion-safe:ease-[var(--ease-out)]"
    >
      <SnoozedNotifications />
      <div
        data-notification-drag-handle
        title={t("center.dragHint")}
        className="flex cursor-grab items-center gap-2 border-b border-[var(--app-border)] px-3 py-2 active:cursor-grabbing"
      >
        <span className="text-[length:var(--text-row)] font-semibold text-[var(--app-text-primary)]">
          {t("center.title")}
        </span>
        {unreadCount > 0 && (
          <span className="rounded-full bg-[var(--app-active-bg)] px-1.5 text-[length:var(--text-caption)] font-semibold tabular-nums text-[var(--app-accent)]">
            {t("center.unreadCount", { count: unreadCount })}
          </span>
        )}
        <span className="flex-1" />
        {isTauriRuntime() && (
          <IconTooltipButton
            label={t("mute.title")}
            side="top"
            aria-expanded={mutePickerOpen}
            className={mutedUntil ? "text-[var(--app-accent)]" : undefined}
            onClick={() => setMutePickerOpen((open) => !open)}
          >
            <BellOff aria-hidden="true" size={13} />
          </IconTooltipButton>
        )}
        <IconTooltipButton
          label={pinned ? t("center.unpin") : t("center.pin")}
          side="top"
          aria-pressed={pinned}
          data-testid="notification-pin"
          className={pinned ? "text-[var(--app-accent)]" : undefined}
          onClick={() => setPinned(!pinned)}
        >
          {pinned ? <PinOff aria-hidden="true" size={13} /> : <Pin aria-hidden="true" size={13} />}
        </IconTooltipButton>
        <IconTooltipButton label={t("center.markAllRead")} side="top" disabled={unreadCount === 0} onClick={markAllRead}>
          <CheckCheck aria-hidden="true" size={14} />
        </IconTooltipButton>
        <IconTooltipButton label={t("center.clearAll")} side="top" disabled={notifications.length === 0} onClick={clear}>
          <Trash2 aria-hidden="true" size={13} />
        </IconTooltipButton>
        <IconTooltipButton label={t("center.close")} side="left" onClick={() => setHistoryOpen(false)}>
          <X aria-hidden="true" size={14} />
        </IconTooltipButton>
      </div>

      {mutedUntil !== null && <MutedBanner until={mutedUntil} onResume={() => setMute(null)} />}
      {mutePickerOpen && (
        <div className="border-b border-[var(--app-border)] px-3 py-2">
          <MuteDurationPicker
            onMute={async (until) => {
              await setMute(until);
              setMutePickerOpen(false);
            }}
          />
        </div>
      )}

      <NotificationPendingSection items={pending} onOpenTerminal={onOpenTerminal} />
      <NotificationDoneSection exclude={pendingSessions} />

      <div className="flex items-center gap-1 px-3 pb-1 pt-2" role="group" aria-label={t("center.recentTitle")}>
        <span className="mr-auto text-[length:var(--text-small)] font-semibold text-[var(--app-text-secondary)]">
          {t("center.recentTitle")}
        </span>
        {filters.map(({ id, label }) => (
          <button
            key={id}
            type="button"
            aria-pressed={filter === id}
            className={`rounded-full px-2 py-0.5 text-[length:var(--text-small)] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)] ${
              filter === id
                ? "bg-[var(--app-active-bg)] font-semibold text-[var(--app-accent)]"
                : "text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)]"
            }`}
            onClick={() => setFilter(id)}
          >
            {label}
          </button>
        ))}
      </div>

      <div className="max-h-[320px] overflow-y-auto px-1.5 pb-2">
        {groups.length === 0 ? (
          <p className="px-3 py-6 text-center text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
            {t("center.empty")}
          </p>
        ) : (
          groups.map((group) => {
            const { key, latest, older } = group;
            const { sessionId } = latest;
            const location = locateNotificationSession(sessionId);
            const name = sessionId
              ? usePanesStore.getState().findTabBySessionAcrossLayouts(sessionId)?.tab.title
              : undefined;
            const unread = !latest.read || older.some((item) => !item.read);
            const isOpen = expanded.has(key);
            return (
              <div key={key} data-testid="notification-history-group">
                <div className="flex items-start gap-0.5">
                  <button
                    type="button"
                    className="min-w-0 flex-1 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
                    onClick={() => openGroup(group)}
                  >
                    <span className="flex items-center gap-1.5">
                      <span
                        className={`min-w-0 truncate text-[length:var(--text-row)] ${
                          unread ? "font-medium text-[var(--app-text-primary)]" : "text-[var(--app-text-secondary)]"
                        }`}
                      >
                        {name ?? displayTitle(latest.kind, latest.title, t)}
                      </span>
                      {unread && (
                        <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-[var(--app-accent)]" />
                      )}
                      <span className="ml-auto shrink-0 text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-tertiary)]">
                        {formatRelativeTime(latest.timestamp, t)}
                      </span>
                    </span>
                    <EventLine record={latest} showKind={name !== undefined} />
                    {latest.lastPrompt && <NotificationPromptLine prompt={latest.lastPrompt} compact />}
                    {location?.kind === "layout" && (
                      <span className="block truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
                        {location.layoutName} · {t("center.paneLocation", { index: location.paneIndex })}
                      </span>
                    )}
                  </button>
                  {sessionId && location?.kind === "layout" && (
                    <span className="flex shrink-0 items-center pt-1 text-[var(--app-text-tertiary)]">
                      <SessionLocationActions
                        variant="icon"
                        layoutName={location.layoutName}
                        paneIndex={location.paneIndex}
                        onPopOut={() =>
                          runSessionAction(group, () => popOutOrFocusNotificationSession(sessionId, t))}
                        onGoToLayout={() =>
                          runSessionAction(group, () => goToNotificationLayout(sessionId))}
                      />
                    </span>
                  )}
                </div>
                {older.length > 0 && (
                  <button
                    type="button"
                    aria-expanded={isOpen}
                    className="ml-2 rounded px-1 text-[length:var(--text-caption)] text-[var(--app-accent)] hover:underline"
                    onClick={() =>
                      setExpanded((current) => {
                        const next = new Set(current);
                        if (!next.delete(key)) next.add(key);
                        return next;
                      })}
                  >
                    {isOpen ? t("center.collapse") : t("center.moreFromSession", { count: older.length })}
                  </button>
                )}
                {isOpen && (
                  <ul className="mb-1 ml-3 border-l border-[var(--app-border)] pl-2">
                    {older.map((item) => (
                      <li key={item.id} className="flex items-baseline gap-2 py-0.5">
                        <EventLine record={item} showKind className="min-w-0 flex-1" />
                        <span className="shrink-0 text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-tertiary)]">
                          {formatRelativeTime(item.timestamp, t)}
                        </span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}

/** 「● 任务完成 · 正文」一行；标题已经是事件名时（没有会话）只剩正文。 */
function EventLine({
  record,
  showKind,
  className = "",
}: {
  record: NotificationRecord;
  showKind: boolean;
  className?: string;
}) {
  const { t } = useTranslation("notifications");
  const color = SEVERITY_DOT[classifyNotification(record).severity];
  const body = notificationBody(record);
  const replied = record.respondedAt !== undefined;
  if (!showKind && !body && !replied) return null;
  return (
    <span
      title={body ?? undefined}
      className={`block truncate text-[length:var(--text-small)] text-[var(--app-text-secondary)] ${className}`}
    >
      {showKind && <span style={{ color }}>{displayTitle(record.kind, record.title, t)}</span>}
      {showKind && body ? " · " : ""}
      {body}
      {replied && <span className="text-[var(--app-status-success)]"> · {t("center.respondedShort")}</span>}
    </span>
  );
}
