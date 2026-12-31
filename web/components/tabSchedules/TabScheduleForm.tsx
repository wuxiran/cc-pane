// 新建 / 编辑一条标签定时。
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { toast } from "@/components/ui/toast";
import { ScheduleEditor } from "@/components/workbench/schedule/ScheduleEditor";
import { activeTerminalLeaf, collectTerminalLeaves } from "@/lib/paneSessions";
import { draftFromSchedule, emptyScheduleDraft, optionsFromDraft, ruleFromDraft, type ScheduleDraft } from "@/lib/workbench/scheduleRules";
import { tabScheduleService } from "@/services/tabScheduleService";
import { useTabSchedulesStore } from "@/stores/useTabSchedulesStore";
import type { Tab } from "@/types";
import type { TabSchedule } from "@/types/tabSchedule";
import { handleError } from "@/utils/errorHandler";
import { agentCliOf, targetLeaf, targetRequest } from "./tabScheduleTarget";

interface TabScheduleFormProps {
  tab: Tab;
  /** 不给 = 新建 */
  schedule?: TabSchedule;
  onDone: () => void;
}

const LABEL = "text-[length:var(--text-small)]";

export default function TabScheduleForm({ tab, schedule, onDone }: TabScheduleFormProps) {
  const { t } = useTranslation(["tabSchedules", "workbench"]);
  const leaves = tab.contentType === "terminal" ? collectTerminalLeaves(tab.terminalRootPane) : [];
  // 分屏标签钉在一格上：不钉的话会跟着焦点跑，到点时发到哪一格全看用户当时点了哪里
  const [paneId, setPaneId] = useState<string | null>(() =>
    schedule ? schedule.paneId : leaves.length > 1 ? activeTerminalLeaf(tab)?.id ?? null : null);
  const [draft, setDraft] = useState<ScheduleDraft>(() => schedule ? draftFromSchedule(schedule) : emptyScheduleDraft());
  const [name, setName] = useState(schedule?.name ?? "");
  const [valid, setValid] = useState(false);
  const [saving, setSaving] = useState(false);
  const shell = tab.contentType === "terminal" && !agentCliOf(tab, targetLeaf(tab, paneId, schedule?.cliTool));

  const save = async () => {
    if (!valid || saving) return;
    setSaving(true);
    const content = { name: name.trim() || null, prompt: draft.prompt.trim(), rule: ruleFromDraft(draft), options: optionsFromDraft(draft) };
    try {
      if (schedule) await tabScheduleService.update(schedule.id, content);
      else await tabScheduleService.create({ ...targetRequest(tab, paneId), ...content, enabled: true });
    } catch (error) {
      handleError(error, "save tab schedule");
      setSaving(false);
      return;
    }
    await useTabSchedulesStore.getState().refresh();
    toast.success(t("toasts.saved"));
    onDone();
  };

  return (
    <form
      className="flex min-w-0 flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      {!schedule && leaves.length > 1 && (
        <div className="flex flex-col gap-1">
          <Label className={LABEL}>{t("pane")}</Label>
          <Select value={paneId ?? undefined} onValueChange={setPaneId}>
            <SelectTrigger className="h-7 text-[length:var(--text-small)]" aria-label={t("pane")} data-testid="tab-schedule-pane">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {leaves.map((leaf, index) => (
                <SelectItem key={leaf.id} value={leaf.id}>
                  {t("paneOption", { index: index + 1, kind: agentCliOf(tab, leaf) ?? t("shell") })}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      )}
      <div className="flex flex-col gap-1">
        <Label className={LABEL} htmlFor="tab-schedule-name">{t("name")}</Label>
        <Input id="tab-schedule-name" className="h-7" value={name} placeholder={t("namePlaceholder")} onChange={(event) => setName(event.target.value)} />
      </div>
      <ScheduleEditor
        draft={draft}
        onChange={setDraft}
        onValidity={setValid}
        hideNewSession
        requiredPrompt={shell
          ? { label: t("command"), placeholder: t("commandPlaceholder") }
          : { label: t("prompt"), placeholder: t("promptPlaceholder") }}
      />
      <DialogFooter>
        <Button type="button" variant="outline" onClick={onDone}>{t("back")}</Button>
        <Button type="submit" disabled={!valid || saving}>{schedule ? t("workbench:schedule.save") : t("create")}</Button>
      </DialogFooter>
    </form>
  );
}
