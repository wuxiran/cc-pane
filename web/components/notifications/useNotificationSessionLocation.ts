// 通知卡 / 回复卡 / 历史面板共用的「会话在哪」响应式读取。
// locateNotificationSession 是一次性反查；卡片常驻期间布局会被改名、tab 会被挪窗格 / 挪布局，
// 不订阅这些变化的话「去布局：<布局> · 窗格 n」提示就停在挂载那一刻。
import { useMemo } from "react";
import { usePanesStore } from "@/stores";
import { useQuickTerminalSessionStore } from "@/stores/useQuickTerminalSessionStore";
import { locateNotificationSession, type NotificationSessionLocation } from "./notificationActions";

/**
 * 订阅定位所依赖的全部状态，返回一个随之变化的版本号。
 * 布局列表（含改名）、当前布局的实时树、当前布局 id、快捷终端登记任一变化都会让版本号变。
 */
export function useNotificationLocationVersion(): readonly unknown[] {
  const layouts = usePanesStore((s) => s.layouts);
  const rootPane = usePanesStore((s) => s.rootPane);
  const currentLayoutId = usePanesStore((s) => s.currentLayoutId);
  // 选中 id 而非整条记录：登记项换引用不必重算（回退结论只取决于是否匹配这条会话）。
  const quickTerminalSessionId = useQuickTerminalSessionStore((s) => s.session?.sessionId);
  return useMemo(
    () => [layouts, rootPane, currentLayoutId, quickTerminalSessionId],
    [layouts, rootPane, currentLayoutId, quickTerminalSessionId],
  );
}

export function useNotificationSessionLocation(
  sessionId: string | undefined,
): NotificationSessionLocation | null {
  const version = useNotificationLocationVersion();
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => locateNotificationSession(sessionId), [sessionId, version]);
}
