// 新建任务弹窗里可折叠的「定时」区：展开即给新卡挂一条定时。
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight, Clock } from "lucide-react";
import type { ScheduleDraft } from "@/lib/workbench/scheduleRules";
import { ScheduleEditor } from "./ScheduleEditor";

interface NewTaskScheduleSectionProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  draft: ScheduleDraft;
  onChange: (draft: ScheduleDraft) => void;
  onValidity: (valid: boolean) => void;
  fallbackPrompt: string | null;
}

export function NewTaskScheduleSection({ open, onOpenChange, draft, onChange, onValidity, fallbackPrompt }: NewTaskScheduleSectionProps) {
  const { t } = useTranslation("workbench");
  return (
    <div className="flex flex-col gap-2 rounded-md border border-[var(--app-border)] px-2.5 py-2">
      <button
        type="button"
        className="flex w-fit items-center gap-1.5 text-[length:var(--text-small)] font-medium text-[var(--app-text-secondary)] hover:text-[var(--app-text-primary)]"
        aria-expanded={open}
        data-testid="new-task-schedule-toggle"
        onClick={() => onOpenChange(!open)}
      >
        {open ? <ChevronDown className="size-3.5" aria-hidden="true" /> : <ChevronRight className="size-3.5" aria-hidden="true" />}
        <Clock className="size-3.5" aria-hidden="true" />
        {t("schedule.newTaskToggle")}
      </button>
      {open && <ScheduleEditor draft={draft} onChange={onChange} onValidity={onValidity} fallbackPrompt={fallbackPrompt} />}
    </div>
  );
}
