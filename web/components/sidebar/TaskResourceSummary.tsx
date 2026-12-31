import { useTranslation } from "react-i18next";
import { Activity, AlertTriangle, ListOrdered } from "lucide-react";
import { useResourcePopoverStore } from "@/stores/useResourcePopoverStore";
import type { TerminalStatusInfo } from "@/types";
import type { TerminalRowWithWorkspace } from "./workspaceTerminals";
import { collectTaskResourceSignals, type TaskResourceKind } from "./taskResourceSignals";

const SIGNAL_KINDS: TaskResourceKind[] = ["queued", "memory", "policy"];
const ICONS = { queued: ListOrdered, memory: AlertTriangle, policy: Activity };

export default function TaskResourceSummary({ rows, statuses }: {
  rows: readonly TerminalRowWithWorkspace[];
  statuses: ReadonlyMap<string, TerminalStatusInfo>;
}) {
  const { t } = useTranslation("sidebar");
  const signals = collectTaskResourceSignals(rows, statuses);
  if (SIGNAL_KINDS.every((kind) => signals[kind].length === 0)) return null;
  return (
    <div role="group" aria-label={t("taskBoard.resources")} className="flex flex-wrap gap-1 px-1">
      {SIGNAL_KINDS.map((kind) => {
        const entries = signals[kind];
        if (entries.length === 0) return null;
        const Icon = ICONS[kind];
        const details = entries.map((entry) => [
          entry.title,
          entry.queue ? t("taskBoard.resourceQueuePosition", { ...entry.queue }) : entry.reason,
        ].filter(Boolean).join(" · ")).join("\n");
        return (
          <button
            key={kind}
            type="button"
            title={details}
            className="flex items-center gap-1 rounded-md px-2 py-1 text-[length:var(--text-caption)] text-[var(--app-status-warning)] transition-colors hover:bg-[var(--app-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
            onClick={() => useResourcePopoverStore.getState().openForSession(entries[0].sessionId)}
          >
            <Icon className="size-3.5" aria-hidden="true" />
            {t(`taskBoard.resource.${kind}`, { count: entries.length })}
          </button>
        );
      })}
    </div>
  );
}
