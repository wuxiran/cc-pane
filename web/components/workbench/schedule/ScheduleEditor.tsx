// 定时规则编辑器：新建任务弹窗的「定时」折叠区与「设置定时…」弹窗共用。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  formatScheduleSummary,
  optionsFromDraft,
  ruleFromDraft,
  SCHEDULE_DRAFT_KINDS,
  shortTime,
  type ScheduleDraft,
  type ScheduleDraftKind,
} from "@/lib/workbench/scheduleRules";
import type { IntervalUnit, MissedPolicy, OverlapPolicy } from "@/types/workbenchSchedule";
import { DayPicker, TimeList } from "./ScheduleFields";
import { useSchedulePreview } from "./useSchedulePreview";

interface ScheduleEditorProps {
  draft: ScheduleDraft;
  onChange: (draft: ScheduleDraft) => void;
  /** 定时 prompt 留空时会发的话（卡的目标 / 第一句话），只用来提示 */
  fallbackPrompt?: string | null;
  /** 预览出错时告诉外面（保存按钮据此禁用） */
  onValidity?: (valid: boolean) => void;
  /** 标签定时用：prompt 必填，没有「不填就用卡的目标」这回事 */
  requiredPrompt?: { label: string; placeholder: string };
  /** 标签定时用：目标固定为一个标签，不提供「新开会话」 */
  hideNewSession?: boolean;
}

const LABEL = "text-[length:var(--text-small)]";
const SELECT_SM = "h-7 text-[length:var(--text-small)]";

export function ScheduleEditor({ draft, onChange, fallbackPrompt, onValidity, requiredPrompt, hideNewSession = false }: ScheduleEditorProps) {
  const { t, i18n } = useTranslation("workbench");
  const [more, setMore] = useState(
    draft.windowOn || Boolean(draft.startDate || draft.endDate || draft.maxRuns) || draft.missed !== "catch_up" || draft.overlap !== "skip",
  );
  const set = (patch: Partial<ScheduleDraft>) => onChange({ ...draft, ...patch });
  const rule = ruleFromDraft(draft);
  const options = optionsFromDraft(draft);
  const preview = useSchedulePreview(rule, options);
  const valid = !preview.loading && preview.error === null && preview.next.length > 0
    && (!requiredPrompt || draft.prompt.trim() !== "");
  useEffect(() => onValidity?.(valid), [valid, onValidity]);
  const now = Date.now();
  const kind = draft.kind;
  const usesTimes = kind === "daily" || kind === "workdays" || kind === "weekly" || kind === "monthly";

  return (
    <div className="flex flex-col gap-2.5" data-testid="schedule-editor">
      <div className="flex flex-wrap items-end gap-2">
        <div className="flex w-32 flex-col gap-1">
          <Label className={LABEL}>{t("schedule.kind")}</Label>
          <Select value={kind} onValueChange={(value) => set({ kind: value as ScheduleDraftKind })}>
            <SelectTrigger className={SELECT_SM} aria-label={t("schedule.kind")} data-testid="schedule-kind">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {SCHEDULE_DRAFT_KINDS.map((item) => (
                <SelectItem key={item} value={item}>
                  {t(`schedule.kinds.${item}`)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        {kind === "interval" && (
          <div className="flex items-end gap-1.5">
            <Input
              type="number"
              min={1}
              className="h-7 w-20"
              aria-label={t("schedule.fields.every")}
              value={draft.every}
              onChange={(event) => set({ every: Number(event.target.value) || 1 })}
            />
            <Select value={draft.unit} onValueChange={(value) => set({ unit: value as IntervalUnit })}>
              <SelectTrigger className={`${SELECT_SM} w-24`} aria-label={t("schedule.fields.every")}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="minutes">{t("schedule.fields.minutes")}</SelectItem>
                <SelectItem value="hours">{t("schedule.fields.hours")}</SelectItem>
              </SelectContent>
            </Select>
          </div>
        )}
        {kind === "monthly" && (
          <div className="flex flex-col gap-1">
            <Label className={LABEL}>{t("schedule.fields.monthDay")}</Label>
            <Input
              type="number"
              min={1}
              max={31}
              className="h-7 w-20"
              value={draft.monthDay}
              onChange={(event) => set({ monthDay: Math.min(31, Math.max(1, Number(event.target.value) || 1)) })}
            />
          </div>
        )}
        {kind === "once" && (
          <div className="flex flex-col gap-1">
            <Label className={LABEL}>{t("schedule.fields.onceAt")}</Label>
            <Input type="datetime-local" className="h-7 w-52" value={draft.onceAt} onChange={(event) => set({ onceAt: event.target.value })} />
          </div>
        )}
        {kind === "cron" && (
          <div className="flex min-w-0 flex-1 flex-col gap-1">
            <Label className={LABEL}>{t("schedule.fields.cron")}</Label>
            <Input
              className="h-7 font-mono"
              value={draft.cron}
              data-testid="schedule-cron"
              onChange={(event) => set({ cron: event.target.value })}
            />
          </div>
        )}
      </div>

      {kind === "interval" && (
        <div className="flex flex-col gap-1">
          <Label className={LABEL}>{t("schedule.fields.onlyDays")}</Label>
          <DayPicker value={draft.intervalDays} onChange={(intervalDays) => set({ intervalDays })} label={t("schedule.fields.onlyDays")} />
        </div>
      )}
      {kind === "weekly" && (
        <div className="flex flex-col gap-1">
          <Label className={LABEL}>{t("schedule.fields.days")}</Label>
          <DayPicker value={draft.days} onChange={(days) => set({ days })} label={t("schedule.fields.days")} />
        </div>
      )}
      {usesTimes && (
        <div className="flex flex-col gap-1">
          <Label className={LABEL}>{t("schedule.fields.times")}</Label>
          <TimeList value={draft.times} onChange={(times) => set({ times })} />
        </div>
      )}

      <div className="flex flex-col gap-1">
        <Label className={LABEL} htmlFor="wb-schedule-prompt">{requiredPrompt?.label ?? t("schedule.fields.prompt")}</Label>
        <Textarea
          id="wb-schedule-prompt"
          rows={2}
          value={draft.prompt}
          required={Boolean(requiredPrompt)}
          placeholder={
            requiredPrompt?.placeholder
              ?? (fallbackPrompt
                ? t("schedule.fields.promptPlaceholder", { fallback: fallbackPrompt })
                : t("schedule.fields.promptPlaceholderEmpty"))
          }
          onChange={(event) => set({ prompt: event.target.value })}
        />
      </div>

      <button
          type="button"
          className="flex w-fit items-center gap-1 text-[length:var(--text-small)] text-[var(--app-text-secondary)] hover:text-[var(--app-text-primary)]"
          aria-expanded={more}
          onClick={() => setMore(!more)}
        >
          {more ? <ChevronDown className="size-3.5" aria-hidden="true" /> : <ChevronRight className="size-3.5" aria-hidden="true" />}
          {t("schedule.fields.more")}
      </button>
      {more && <ScheduleOptionsFields draft={draft} set={set} hideNewSession={hideNewSession} />}

      <div className="rounded-md bg-[var(--app-hover)] px-2 py-1.5 text-[length:var(--text-caption)]" data-testid="schedule-preview" aria-live="polite">
        <div className="font-semibold text-[var(--app-text-primary)]">{formatScheduleSummary(rule, options, t, i18n.language)}</div>
        {preview.error ? (
          <div className="text-[var(--app-status-danger)]">{t("schedule.invalid", { message: preview.error })}</div>
        ) : !preview.loading && preview.next.length === 0 ? (
          <div className="text-[var(--app-status-warning)]">{t("schedule.previewEmpty")}</div>
        ) : (
          <div className="text-[var(--app-text-secondary)]">
            {t("schedule.preview", { times: preview.next.map((at) => shortTime(at, now)).join(" · ") })}
          </div>
        )}
      </div>
    </div>
  );
}

function ScheduleOptionsFields({ draft, set, hideNewSession }: {
  draft: ScheduleDraft; set: (patch: Partial<ScheduleDraft>) => void; hideNewSession: boolean;
}) {
  const { t } = useTranslation("workbench");
  const once = draft.kind === "once";
  return (
    <div className="flex flex-col gap-2 rounded-md border border-[var(--app-border)] p-2" data-testid="schedule-options">
      {!once && (
        <>
          <label className="flex flex-wrap items-center gap-1.5 text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
            <input type="checkbox" checked={draft.windowOn} onChange={(event) => set({ windowOn: event.target.checked })} />
            {t("schedule.fields.window")}
            <Input type="time" className="h-7 w-[6.5rem]" disabled={!draft.windowOn} value={draft.windowStart} aria-label={t("schedule.fields.window")} onChange={(event) => set({ windowStart: event.target.value })} />
            –
            <Input type="time" className="h-7 w-[6.5rem]" disabled={!draft.windowOn} value={draft.windowEnd} aria-label={t("schedule.fields.window")} onChange={(event) => set({ windowEnd: event.target.value })} />
          </label>
          <div className="flex flex-wrap gap-2">
            <div className="flex flex-col gap-1">
              <Label className={LABEL}>{t("schedule.fields.startDate")}</Label>
              <Input type="date" className="h-7 w-40" value={draft.startDate} onChange={(event) => set({ startDate: event.target.value })} />
            </div>
            <div className="flex flex-col gap-1">
              <Label className={LABEL}>{t("schedule.fields.endDate")}</Label>
              <Input type="date" className="h-7 w-40" value={draft.endDate} onChange={(event) => set({ endDate: event.target.value })} />
            </div>
            <div className="flex flex-col gap-1">
              <Label className={LABEL}>{t("schedule.fields.maxRuns")}</Label>
              <Input
                type="number"
                min={1}
                className="h-7 w-24"
                placeholder={t("schedule.fields.maxRunsPlaceholder")}
                value={draft.maxRuns}
                onChange={(event) => set({ maxRuns: event.target.value })}
              />
            </div>
          </div>
        </>
      )}
      <div className="flex flex-wrap gap-2">
        <div className="flex flex-col gap-1">
          <Label className={LABEL}>{t("schedule.fields.missed")}</Label>
          <Select value={draft.missed} onValueChange={(value) => set({ missed: value as MissedPolicy })}>
            <SelectTrigger className={`${SELECT_SM} w-36`} aria-label={t("schedule.fields.missed")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(["catch_up", "skip"] as const).map((value) => (
                <SelectItem key={value} value={value}>{t(`schedule.missed.${value}`)}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="flex flex-col gap-1">
          <Label className={LABEL}>{t("schedule.fields.overlap")}</Label>
          <Select value={draft.overlap} onValueChange={(value) => set({ overlap: value as OverlapPolicy })}>
            <SelectTrigger className={`${SELECT_SM} w-44`} aria-label={t("schedule.fields.overlap")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(hideNewSession ? (["skip", "queue"] as const) : (["skip", "queue", "new_session"] as const)).map((value) => (
                <SelectItem key={value} value={value}>{t(`schedule.overlap.${value}`)}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>
    </div>
  );
}
