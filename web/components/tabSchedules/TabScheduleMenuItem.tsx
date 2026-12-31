import { Clock } from "lucide-react";
import { useTranslation } from "react-i18next";
import { ContextMenuItem } from "@/components/ui/context-menu";
import { canScheduleTab } from "@/lib/tabLifecycle/tabScheduleLifecycle";
import { isTauriRuntime } from "@/services/runtime";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import type { Tab } from "@/types";
import { useTabScheduleDialogStore } from "./tabScheduleDialogStore";

/** 右键菜单「定时任务…」：终端与 Agent 对话标签才有；还没启动过的空白终端标签没有地方可发，不显示。 */
export default function TabScheduleMenuItem({ tab }: { tab: Tab }) {
  const { t } = useTranslation("tabSchedules");
  const count = useTabSchedulesStore((s) => s.schedules.filter((item) => item.tabId === tab.id).length);
  if (!isTauriRuntime() || !canScheduleTab(tab.contentType)) return null;
  if (tab.contentType === "terminal" && !tab.projectPath) return null;
  return (
    <ContextMenuItem data-testid="tab-menu-schedules" onSelect={() => useTabScheduleDialogStore.getState().open(tab.id)}>
      <Clock /> {count > 0 ? t("menuCount", { count }) : t("menu")}
    </ContextMenuItem>
  );
}
