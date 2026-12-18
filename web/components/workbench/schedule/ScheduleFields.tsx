// 定时编辑器的小部件：星期多选、时间列表。
import { useTranslation } from "react-i18next";
import { Plus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { weekdayLabels } from "@/components/settings/automationsCron";

/** 周一排在最前（0 = 周日放最后），跟日历习惯一致。 */
const DAY_ORDER = [1, 2, 3, 4, 5, 6, 0];

export function DayPicker({ value, onChange, label }: { value: number[]; onChange: (days: number[]) => void; label: string }) {
  const { i18n } = useTranslation("workbench");
  const names = weekdayLabels(i18n.language);
  return (
    <div className="flex flex-wrap gap-1" role="group" aria-label={label}>
      {DAY_ORDER.map((day) => {
        const on = value.includes(day);
        return (
          <button
            key={day}
            type="button"
            aria-pressed={on}
            data-testid={`schedule-day-${day}`}
            className={cn(
              "h-6 min-w-8 rounded border px-1.5 text-[length:var(--text-caption)]",
              on
                ? "border-[var(--app-accent)] bg-[var(--app-accent)] text-white"
                : "border-[var(--app-border)] text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)]",
            )}
            onClick={() => onChange(on ? value.filter((item) => item !== day) : [...value, day])}
          >
            {names[day]}
          </button>
        );
      })}
    </div>
  );
}

export function TimeList({ value, onChange }: { value: string[]; onChange: (times: string[]) => void }) {
  const { t } = useTranslation("workbench");
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {value.map((time, index) => (
        <span key={index} className="flex items-center gap-0.5">
          <Input
            type="time"
            className="h-7 w-[6.5rem]"
            value={time}
            aria-label={t("schedule.fields.times")}
            onChange={(event) => onChange(value.map((item, i) => (i === index ? event.target.value : item)))}
          />
          {value.length > 1 && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="size-6 p-0"
              aria-label={t("schedule.fields.removeTime")}
              onClick={() => onChange(value.filter((_, i) => i !== index))}
            >
              <X className="size-3" aria-hidden="true" />
            </Button>
          )}
        </span>
      ))}
      <Button
        type="button"
        size="sm"
        variant="ghost"
        className="h-7 gap-1 px-2 text-[length:var(--text-small)]"
        onClick={() => onChange([...value, "12:00"])}
      >
        <Plus className="size-3" aria-hidden="true" />
        {t("schedule.fields.addTime")}
      </Button>
    </div>
  );
}
