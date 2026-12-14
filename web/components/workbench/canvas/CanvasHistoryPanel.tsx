import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { CanvasHistory } from "./useCanvasHistory";

function timeLabel(at: number): string {
  const date = new Date(at);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

/** 画布历史面板（docs/118「画布历史与撤回」）：逐步列出，点一步退回到它之前；被撤销的划线，可重做到那步。 */
export function CanvasHistoryPanel({ history }: { history: CanvasHistory }) {
  const { t } = useTranslation("workbench");
  if (history.entries.length === 0) {
    return (
      <p className="px-1 py-2 text-[length:var(--text-small)] text-[var(--app-text-tertiary)]" data-testid="workbench-history-empty">
        {t("historyPanel.empty")}
      </p>
    );
  }
  return (
    <ol className="app-scrollbar flex max-h-72 flex-col gap-0.5 overflow-auto" data-testid="workbench-history-panel">
      {history.entries.map((entry) => (
        <li key={entry.id} className="group flex items-center gap-2 rounded px-1.5 py-1 hover:bg-[var(--app-hover)]">
          <span className="shrink-0 text-[length:var(--text-caption)] tabular-nums text-[var(--app-text-tertiary)]">{timeLabel(entry.at)}</span>
          <span
            className={cn(
              "min-w-0 flex-1 truncate text-[length:var(--text-small)]",
              entry.undone ? "text-[var(--app-text-tertiary)] line-through" : "text-[var(--app-text-primary)]",
            )}
          >
            {entry.label}
          </span>
          <button
            type="button"
            className="shrink-0 rounded px-1 text-[length:var(--text-caption)] text-[var(--app-accent)] opacity-0 hover:bg-[var(--app-hover)] focus-visible:opacity-100 group-hover:opacity-100"
            onClick={() => void (entry.undone ? history.redoTo(entry.id) : history.undoTo(entry.id))}
          >
            {entry.undone ? t("historyPanel.redoTo") : t("historyPanel.undoTo")}
          </button>
        </li>
      ))}
    </ol>
  );
}
