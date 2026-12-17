// askInput 卡：标准卡骨架 + 输入回传区。
// 三个终态：已发送（✓ 已回传，随后 8s 自动消失，由 NotificationCenter 调度）、
// 会话失效降级（输入框不渲染）、提交失败（卡内错误行，可重试）。
import { useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check, CornerDownLeft, LoaderCircle } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  isNotificationSessionAlive,
  useNotificationStore,
  type NotificationRecord,
} from "@/stores/useNotificationStore";
import { getErrorMessage } from "@/utils";
import NotificationCard, { type NotificationCardProps } from "./NotificationCard";
import {
  focusNotificationSession,
  goToNotificationLayout,
  popOutOrFocusNotificationSession,
} from "./notificationActions";
import { useNotificationSessionLocation } from "./useNotificationSessionLocation";
import SessionLocationActions from "./SessionLocationActions";

export interface NotificationInputCardProps {
  record: NotificationRecord;
  onDismiss: (id: string) => void;
  /** 覆盖会话存活判断（独立窗口读不到主窗口的终端状态表，由调用方给出） */
  sessionAlive?: boolean;
  /** 覆盖回传动作；缺省走 useNotificationStore.respond（校验 → submitToSession → 标 respondedAt） */
  onRespond?: (text: string) => Promise<void>;
  /** 覆盖动作行右侧按钮 */
  actions?: ReactNode | null;
  /** 透传给卡片骨架的展示覆盖 */
  cardProps?: Pick<NotificationCardProps, "heading" | "meta" | "showPreferenceControls">;
}

export default function NotificationInputCard({
  record,
  onDismiss,
  sessionAlive: sessionAliveOverride,
  onRespond,
  actions: actionsOverride,
  cardProps,
}: NotificationInputCardProps) {
  const { t } = useTranslation("notifications");
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // 输入法组字中（拼音按空格 / 回车选字）不是发送。WebKit 选字那一下的 keydown 常常已经
  // isComposing=false、keyCode=229，甚至 key 报成 Enter；compositionend 之后同一帧里的回车也要放过。
  const composingRef = useRef(false);
  // 订阅 statusMap 变化会导致每条状态事件都重渲染；askInput 卡生命周期短，
  // 渲染时读一次 + 提交时 respond 内二次校验已够
  const sessionAlive = sessionAliveOverride ?? isNotificationSessionAlive(record.sessionId);
  const responded = record.respondedAt !== undefined;

  const submit = async () => {
    const trimmed = text.trim();
    if (!trimmed || sending) return;
    setSending(true);
    setError(null);
    try {
      if (onRespond) await onRespond(trimmed);
      else await useNotificationStore.getState().respond(record.id, trimmed);
    } catch (reason) {
      setError(getErrorMessage(reason));
    } finally {
      setSending(false);
    }
  };

  const footer = responded ? (
    <p className="ml-7 mt-2 flex items-center gap-1.5 text-[length:var(--text-small)] font-medium text-[var(--app-status-success)]">
      <Check aria-hidden="true" size={13} />
      {t("center.responded")}
    </p>
  ) : !sessionAlive ? (
    <p className="ml-7 mt-2 rounded-md border border-dashed border-[var(--app-border)] bg-[var(--app-input-bg)] px-2 py-1 text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
      {t("center.sessionGone")}
    </p>
  ) : (
    <div className="ml-7 mt-2.5">
      {/* 输入框与发送键合成一个整体：发送是框内的图标键，不再单独占一块彩色按钮。 */}
      <div className="flex items-center gap-1 rounded-md border border-[var(--app-border)] bg-[var(--app-input-bg)] py-0.5 pl-2.5 pr-0.5 focus-within:border-[var(--app-accent)] focus-within:ring-1 focus-within:ring-[var(--app-accent)]">
        <input
          type="text"
          value={text}
          disabled={sending}
          placeholder={record.inputPlaceholder || t("center.inputPlaceholder")}
          className="h-7 min-w-0 flex-1 bg-transparent text-[length:var(--text-row)] text-[var(--app-text-primary)] placeholder:text-[var(--app-text-tertiary)] focus-visible:outline-none"
          onChange={(event) => setText(event.target.value)}
          onCompositionStart={() => {
            composingRef.current = true;
          }}
          onCompositionEnd={() => {
            setTimeout(() => {
              composingRef.current = false;
            }, 0);
          }}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.shiftKey) return;
            if (event.nativeEvent.isComposing || event.keyCode === 229 || composingRef.current) return;
            event.preventDefault();
            void submit();
          }}
        />
        <Button
          size="icon"
          aria-label={sending ? t("center.sending") : t("center.send")}
          title={sending ? t("center.sending") : t("center.send")}
          className="size-7 shrink-0 rounded-[5px]"
          disabled={sending || !text.trim()}
          onClick={() => void submit()}
        >
          {sending ? (
            <LoaderCircle aria-hidden="true" size={14} className="motion-safe:animate-spin" />
          ) : (
            <CornerDownLeft aria-hidden="true" size={14} />
          )}
        </Button>
      </div>
      {error && (
        <p className="mt-1 text-[length:var(--text-small)] text-[var(--app-status-danger)]">{error}</p>
      )}
    </div>
  );

  // 响应式定位（布局改名 / tab 挪动后提示随之更新）。调用方覆盖 actions 时（通知卡片窗口）不用它。
  const location = useNotificationSessionLocation(record.sessionId);

  const defaultActions = responded ? null : (
    <>
      <Button
        size="sm"
        variant="ghost"
        className="h-6 px-2 text-[length:var(--text-small)]"
        onClick={() => onDismiss(record.id)}
      >
        {t("center.ignore")}
      </Button>
      {record.sessionId && sessionAlive && location?.kind === "layout" && (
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
      {record.sessionId && sessionAlive && location?.kind !== "layout" && (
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
  );

  const actions = actionsOverride === undefined ? defaultActions : actionsOverride;

  return (
    <NotificationCard
      record={record}
      onDismiss={onDismiss}
      footer={footer}
      actions={actions}
      {...cardProps}
    />
  );
}
