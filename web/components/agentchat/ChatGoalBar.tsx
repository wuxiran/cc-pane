// 输入框上方的目标条：目标、状态、进度，以及暂停 / 继续 / 清除。
import { useState } from "react";
import { Pause, Play, Target, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import "@/i18n/chatGoalResources";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { changeGoal, goalProgress, goalStatusKey, openGoal } from "./chatGoal";

export default function ChatGoalBar({ chatId }: { chatId: string }) {
  const { t } = useTranslation("chatGoal");
  const snapshot = useAgentChatStore((state) => state.chats[chatId]?.snapshot);
  const [busy, setBusy] = useState(false);
  const goal = openGoal(snapshot?.goal);
  if (!snapshot || !goal) return null;
  const actions = snapshot.goalActions ?? [];
  const progress = goalProgress(goal);
  const run = (action: "clear" | "pause" | "resume") => {
    setBusy(true);
    void changeGoal(chatId, { action }).finally(() => setBusy(false));
  };
  return (
    <div
      data-testid="chat-goal-bar"
      className="flex h-7 min-w-0 items-center gap-1.5 rounded-lg border border-[var(--app-border)] pl-2 pr-0.5 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]"
    >
      <Target className="size-3.5 shrink-0 text-[var(--app-text-tertiary)]" aria-label={t("label")} />
      <span className="min-w-0 flex-1 truncate" title={goal.lastReason ? `${goal.objective}\n\n${goal.lastReason}` : goal.objective}>{goal.objective}</span>
      <span className="shrink-0 tabular-nums text-[var(--app-text-tertiary)]">
        {[t(goalStatusKey(goal, actions, snapshot.phase)), progress].filter(Boolean).join(" · ")}
      </span>
      {goal.status === "active" && actions.includes("pause") ? (
        <IconTooltipButton label={t("pause")} disabled={busy} onClick={() => run("pause")}>
          <Pause className="h-3.5 w-3.5" />
        </IconTooltipButton>
      ) : null}
      {goal.status !== "active" && actions.includes("resume") ? (
        <IconTooltipButton label={t("resume")} disabled={busy} onClick={() => run("resume")}>
          <Play className="h-3.5 w-3.5" />
        </IconTooltipButton>
      ) : null}
      <IconTooltipButton label={t("clear")} disabled={busy} onClick={() => run("clear")}>
        <X className="h-3.5 w-3.5" />
      </IconTooltipButton>
    </div>
  );
}
