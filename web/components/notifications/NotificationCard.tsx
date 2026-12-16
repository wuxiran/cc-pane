import { NotificationSoundControl, NotificationSnoozeControl } from "./NotificationPreferenceControls";
// 标准通知卡：淡底 severity 图标块 + 标题行 + 定位元信息 + 正文截断/展开。
// askInput 的输入区由 NotificationInputCard 包装追加，本组件只负责公共骨架。
import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertCircle,
  CheckCircle2,
  CircleHelp,
  Info,
  X,
  type LucideIcon,
} from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { Button } from "@/components/ui/button";
import { classifyNotification, type NotificationSeverity } from "@/lib/notificationTaxonomy";
import { notificationBody } from "@/lib/notificationText";
import type { NotificationRecord } from "@/stores/useNotificationStore";
import {
  displayTitle,
  focusNotificationSession,
  formatRelativeTime,
  goToNotificationLayout,
  handleAdoptQuickTerminal,
  jumpToNotificationTask,
  popOutOrFocusNotificationSession,
} from "./notificationActions";
import SessionLocationActions from "./SessionLocationActions";
import NotificationPromptLine from "./NotificationPromptLine";
import { useNotificationSessionLocation } from "./useNotificationSessionLocation";

/** 正文超过此长度或行数才出现「展开全文」；3 行 clamp 大约容纳 90 个中文字符 */
const EXPANDABLE_BODY_LENGTH = 84;
const COLLAPSED_BODY_LINES = 3;

// 等级只靠标题前的淡底图标块表达：原来的左侧 3px 色条和圆角卡片边缘打架，显得粗糙。
const SEVERITY_STYLE: Record<NotificationSeverity, { tone: string; Icon: LucideIcon }> = {
  error: { tone: "var(--app-status-danger)", Icon: AlertCircle },
  warning: { tone: "var(--app-status-warning)", Icon: CircleHelp },
  success: { tone: "var(--app-status-success)", Icon: CheckCircle2 },
  info: { tone: "var(--app-accent)", Icon: Info },
};

export interface NotificationCardProps {
  record: NotificationRecord;
  onDismiss: (id: string) => void;
  /** askInput 包装组件把输入区从这里塞进来（位于正文与动作行之间） */
  footer?: ReactNode;
  /** 覆盖动作行右侧按钮（askInput 的「忽略/聚焦会话」由包装组件提供）；null = 不渲染 */
  actions?: ReactNode | null;
  /** 覆盖标题（通知卡片窗口用「状态 · 任务标题」）；缺省按 kind 本地化 */
  heading?: string;
  /** 覆盖元信息行（通知卡片窗口读不到主窗口布局，改用会话目录拼的「项目 · CLI · 耗时」） */
  meta?: ReactNode;
  /** 提示音 / 暂不提醒控件；它们依赖主窗口布局，独立窗口里关掉。默认 true */
  showPreferenceControls?: boolean;
}

export default function NotificationCard({
  record,
  onDismiss,
  footer,
  actions,
  heading,
  meta,
  showPreferenceControls = true,
}: NotificationCardProps) {
  const { t } = useTranslation("notifications");
  const [expanded, setExpanded] = useState(false);
  const severity = classifyNotification(record).severity;
  const style = SEVERITY_STYLE[severity];
  // 响应式定位：快捷终端登记（F1.4）、布局改名 / tab 挪动都会让它重算，
  // 定位段与「去布局」提示不会停在卡片挂载那一刻。
  const location = useNotificationSessionLocation(record.sessionId);
  const body = notificationBody(record);
  const expandable = Boolean(
    body && (body.length > EXPANDABLE_BODY_LENGTH || body.split("\n").length > COLLAPSED_BODY_LINES),
  );
  const canFocusSession = Boolean(record.sessionId && location);
  const canViewTask = Boolean(record.taskBindingId);
  // 只有住在快捷窗口的会话才给「在主窗口打开」：布局里的会话本来就在那儿。
  const canAdoptFromQuickTerminal = location?.kind === "quickTerminal";

  const defaultActions = canFocusSession || canViewTask || canAdoptFromQuickTerminal ? (
    <>
      {canViewTask && (
        <Button
          size="sm"
          variant="ghost"
          className="h-6 px-2 text-[length:var(--text-small)]"
          onClick={() => jumpToNotificationTask(record.taskBindingId as string)}
        >
          {t("center.viewTask")}
        </Button>
      )}
      {canAdoptFromQuickTerminal && (
        <Button
          size="sm"
          variant="ghost"
          className="h-6 px-2 text-[length:var(--text-small)]"
          onClick={() => {
            // 接管成功才 dismiss：失败时卡片要留着，用户还得再试或改走「聚焦会话」。
            void handleAdoptQuickTerminal(record.sessionId, t).then((adopted) => {
              if (adopted) onDismiss(record.id);
            });
          }}
        >
          {t("center.adoptToMainWindow")}
        </Button>
      )}
      {canFocusSession && location?.kind === "layout" && (
        <SessionLocationActions
          layoutName={location.layoutName}
          paneIndex={location.paneIndex}
          onPopOut={() => {
            void popOutOrFocusNotificationSession(record.sessionId as string, t);
            onDismiss(record.id);
          }}
          onGoToLayout={() => {
            void goToNotificationLayout(record.sessionId as string);
            onDismiss(record.id);
          }}
        />
      )}
      {/* 快捷终端会话没有布局：保留「聚焦会话」（唤出快捷窗口），放进布局走上面的「在主窗口打开」。 */}
      {canFocusSession && location?.kind !== "layout" && (
        <Button
          size="sm"
          variant="secondary"
          className="h-6 px-2 text-[length:var(--text-small)]"
          onClick={() => {
            // 聚焦现在异步（F7.3 弹出窗口），但 dismiss 与聚焦结果无关，照旧立即执行。
            void focusNotificationSession(record.sessionId as string);
            onDismiss(record.id);
          }}
        >
          {t("center.focusSession")}
        </Button>
      )}
    </>
  ) : null;
  const rightActions = actions === undefined ? defaultActions : actions;
  const hasSnooze = showPreferenceControls && Boolean(record.sessionId);

  return (
    <div
      data-testid={`notification-card-${record.id}`}
      className="relative w-full overflow-hidden rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] shadow-lg motion-safe:animate-in motion-safe:slide-in-from-bottom-2 motion-safe:fade-in motion-safe:duration-[var(--dur-slow)] motion-safe:ease-[var(--ease-out)]"
    >
      <div className="px-3 py-3">
        <div className="flex items-center gap-2">
          <span
            aria-hidden="true"
            className="flex size-5 shrink-0 items-center justify-center rounded-md"
            style={{
              color: style.tone,
              background: `color-mix(in srgb, ${style.tone} 16%, transparent)`,
            }}
          >
            <style.Icon size={13} strokeWidth={2.2} />
          </span>
          <span className="min-w-0 flex-1 truncate text-[length:var(--text-row)] font-semibold text-[var(--app-text-primary)]">
            {heading ?? displayTitle(record.kind, record.title, t)}
          </span>
          <div className="-mr-1 flex shrink-0 items-center text-[var(--app-text-tertiary)]">
            {showPreferenceControls && <NotificationSoundControl sessionId={record.sessionId} />}
            <IconTooltipButton label={t("center.close")} side="left" onClick={() => onDismiss(record.id)}>
              <X aria-hidden="true" size={14} />
            </IconTooltipButton>
          </div>
        </div>

        {/* 「你的输入」：触发这一轮的那句，标题之下、元信息之上（拿不到就不占位）。 */}
        {record.lastPrompt && (
          <NotificationPromptLine prompt={record.lastPrompt} className="ml-7 mt-0.5" />
        )}

        {/* 元信息一行收齐：位置 · 来源 · 时间。来源不再单独做胶囊，避免和标题抢视线。 */}
        <p className="ml-7 mt-0.5 truncate text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
          {meta !== undefined ? meta : <>
          {location && (
            <span className="text-[var(--app-text-secondary)]">
              {location.kind === "layout"
                ? `${location.layoutName} · ${t("center.paneLocation", { index: location.paneIndex })}`
                : t("center.quickTerminalLocation")}
            </span>
          )}
          {location && " · "}
          {record.source && <>{record.source}{" · "}</>}
          {formatRelativeTime(record.timestamp, t)}
          </>}
        </p>

        {body && (
          <>
            <p
              className={
                expanded
                  ? "ml-7 mt-1.5 max-h-[150px] overflow-y-auto whitespace-pre-wrap pr-1 text-[length:var(--text-row)] leading-5 text-[var(--app-text-secondary)]"
                  : "ml-7 mt-1.5 line-clamp-3 whitespace-pre-wrap text-[length:var(--text-row)] leading-5 text-[var(--app-text-secondary)]"
              }
            >
              {body}
            </p>
            {expandable && (
              <button
                type="button"
                aria-expanded={expanded}
                className="ml-7 mt-1 text-[length:var(--text-small)] text-[var(--app-accent)] hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
                onClick={() => setExpanded((value) => !value)}
              >
                {expanded ? t("center.collapse") : t("center.expand")}
              </button>
            )}
          </>
        )}

        {footer}

        {/* 唯一动作行：左「暂不提醒」，右侧主操作；不再拆成多行。 */}
        {(hasSnooze || rightActions) && (
          <div className="ml-7 mt-2.5 flex items-center gap-1.5">
            {showPreferenceControls && <NotificationSnoozeControl sessionId={record.sessionId} />}
            <span className="flex-1" />
            {rightActions}
          </div>
        )}
      </div>
    </div>
  );
}
