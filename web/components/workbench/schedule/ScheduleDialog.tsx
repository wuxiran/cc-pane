// 「设置定时…」弹窗：新建或编辑卡上的一条定时。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { toast } from "@/components/ui/toast";
import { draftFromSchedule, emptyScheduleDraft, requestFromDraft, type ScheduleDraft } from "@/lib/workbench/scheduleRules";
import { workbenchScheduleService } from "@/services/workbenchScheduleService";
import type { TaskThread } from "@/types/workbench";
import { runWorkbenchAction } from "../workbenchActions";
import { ScheduleEditor } from "./ScheduleEditor";
import { useScheduleDialogStore } from "./scheduleDialogStore";

/** 定时 prompt 留空时会发的话（与后端 resolve_prompt 同序：目标 → 第一句话 → 标题）。 */
export function fallbackPromptOf(thread: TaskThread): string {
  const first = thread.timeline.find((entry) => entry.kind === "goal" && !entry.code)?.text;
  return thread.goal ?? first ?? thread.title;
}

export function ScheduleDialog({ threads }: { threads: readonly TaskThread[] }) {
  const { t } = useTranslation("workbench");
  const target = useScheduleDialogStore((s) => s.target);
  const close = useScheduleDialogStore((s) => s.close);
  const thread = target ? threads.find((item) => item.id === target.taskId) ?? null : null;
  const [draft, setDraft] = useState<ScheduleDraft>(() => emptyScheduleDraft());
  const [valid, setValid] = useState(false);
  const [saving, setSaving] = useState(false);

  // 打开时按目标初始化一次（之后 thread 刷新不覆盖正在编辑的内容）
  useEffect(() => {
    if (!target) return;
    const existing = thread?.schedules.find((schedule) => schedule.id === target.scheduleId);
    setDraft(existing ? draftFromSchedule(existing) : emptyScheduleDraft());
    setSaving(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target]);

  const save = async () => {
    if (!thread || !valid) return;
    setSaving(true);
    const saved = await runWorkbenchAction(() => workbenchScheduleService.setSchedule(thread.id, requestFromDraft(draft)));
    setSaving(false);
    if (saved) {
      toast.success(t("schedule.toasts.saved"));
      close();
    }
  };

  return (
    <Dialog open={thread !== null} onOpenChange={(open) => !open && close()}>
      <DialogContent className="w-[min(560px,calc(100vw-2rem))] sm:max-w-none" data-testid="workbench-schedule-dialog">
        <DialogHeader>
          <DialogTitle className="line-clamp-2 pr-6 leading-snug">{t("schedule.dialogTitle", { title: thread?.title ?? "" })}</DialogTitle>
          <DialogDescription>{t("schedule.dialogDescription")}</DialogDescription>
        </DialogHeader>
        {thread && (
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              void save();
            }}
          >
            <ScheduleEditor draft={draft} onChange={setDraft} fallbackPrompt={fallbackPromptOf(thread)} onValidity={setValid} />
            <DialogFooter>
              <Button type="button" variant="outline" onClick={close}>
                {t("schedule.cancel")}
              </Button>
              <Button type="submit" disabled={!valid || saving}>
                {t("schedule.save")}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
