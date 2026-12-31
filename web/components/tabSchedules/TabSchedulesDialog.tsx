// 「定时任务」弹窗：一个标签上的全部定时，以及新建 / 编辑。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { usePanesStore } from "@/stores/usePanesStore";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import { MAX_TAB_SCHEDULES } from "@/types/tabSchedule";
import TabScheduleForm from "./TabScheduleForm";
import TabScheduleRow from "./TabScheduleRow";
import { useTabScheduleDialogStore } from "./tabScheduleDialogStore";
import { agentCliOf, targetLeaf } from "./tabScheduleTarget";

type View = { kind: "list" } | { kind: "new" } | { kind: "edit"; id: string };

export default function TabSchedulesDialog({ tabId }: { tabId: string }) {
  const { t } = useTranslation("tabSchedules");
  const close = useTabScheduleDialogStore((s) => s.close);
  const tab = usePanesStore((s) => s.findTabAcrossLayouts(tabId)?.tab ?? null);
  const schedules = useTabSchedulesStore(useShallow((s) => s.schedules.filter((item) => item.tabId === tabId)));
  const [view, setView] = useState<View>({ kind: "list" });

  // 打开时对一次账：事件漏了也不会显示旧数据
  useEffect(() => void useTabSchedulesStore.getState().refresh(), []);
  // 弹窗开着时标签被关掉（MCP / 后端）：没有目标了
  useEffect(() => {
    if (!tab) close();
  }, [tab, close]);

  if (!tab) return null;
  const shell = tab.contentType === "terminal" && !agentCliOf(tab, targetLeaf(tab, null));
  const editing = view.kind === "edit" ? schedules.find((item) => item.id === view.id) : undefined;
  const showForm = view.kind === "new" || editing !== undefined;
  const full = schedules.length >= MAX_TAB_SCHEDULES;
  const now = Date.now();

  return (
    <Dialog open onOpenChange={(open) => !open && close()}>
      <DialogContent className="max-h-[85vh] w-[min(560px,calc(100vw-2rem))] overflow-y-auto sm:max-w-none" data-testid="tab-schedules-dialog">
        <DialogHeader>
          <DialogTitle className="line-clamp-2 pr-6 leading-snug">{t("title", { title: tab.title })}</DialogTitle>
          <DialogDescription>{shell ? t("descriptionShell") : t("description")}</DialogDescription>
        </DialogHeader>
        {showForm ? (
          <TabScheduleForm key={editing?.id ?? "new"} tab={tab} schedule={editing} onDone={() => setView({ kind: "list" })} />
        ) : (
          <div className="flex min-w-0 flex-col gap-2">
            {schedules.length === 0 ? (
              <p className="py-4 text-center text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("none")}</p>
            ) : (
              <ul className="flex min-w-0 flex-col gap-1.5">
                {schedules.map((schedule) => (
                  <TabScheduleRow key={schedule.id} tab={tab} schedule={schedule} now={now} onEdit={() => setView({ kind: "edit", id: schedule.id })} />
                ))}
              </ul>
            )}
            <div className="flex items-center gap-2">
              <Button size="sm" disabled={full} onClick={() => setView({ kind: "new" })}>
                <Plus className="size-3.5" aria-hidden="true" />
                {t("add")}
              </Button>
              {full && <span className="text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">{t("limit", { max: MAX_TAB_SCHEDULES })}</span>}
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
