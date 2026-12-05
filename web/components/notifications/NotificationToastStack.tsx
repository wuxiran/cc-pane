// 右下角卡片竖排栈：activeToastIds（新在前）自上而下渲染。
// 栈外的未读不再常驻一条「还有更早的通知」——状态栏铃铛的红点计数已经说明了，
// 常驻条只会一直压在输入框上。
// 容器定位由 NotificationCenter 持有；本组件只负责列表本身。
import { classifyNotification } from "@/lib/notificationTaxonomy";
import { useNotificationStore } from "@/stores/useNotificationStore";
import NotificationCard from "./NotificationCard";
import NotificationInputCard from "./NotificationInputCard";

export default function NotificationToastStack() {
  const notifications = useNotificationStore((state) => state.notifications);
  const activeToastIds = useNotificationStore((state) => state.activeToastIds);
  const dismissToast = useNotificationStore((state) => state.dismissToast);

  const records = activeToastIds
    .map((id) => notifications.find((n) => n.id === id))
    .filter((record): record is NonNullable<typeof record> => Boolean(record));
  if (records.length === 0) return null;

  return (
    <div className="flex w-full flex-col gap-2" data-testid="notification-toast-stack">
      {records.map((record) =>
        classifyNotification(record).interruptClass === "askInput" ? (
          <NotificationInputCard key={record.id} record={record} onDismiss={dismissToast} />
        ) : (
          <NotificationCard key={record.id} record={record} onDismiss={dismissToast} />
        ),
      )}
    </div>
  );
}
