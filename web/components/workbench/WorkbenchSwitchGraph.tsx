import { Fragment, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { ArrowRight } from "lucide-react";
import { usePanesStore } from "@/stores";
import { buildSwitchGraph } from "@/lib/workbench/timeline";
import type { TaskThread } from "@/types/workbench";
import { DETERMINISTIC_SPLIT_COLOR, MODEL_SPLIT_COLOR, stateColor } from "./stateStyle";

interface WorkbenchSwitchGraphProps {
  threads: readonly TaskThread[];
  selectedTaskId: string | null;
  onSelectTask: (taskId: string) => void;
  onOpenTask: (taskId: string) => void;
  onMergeBack: (fromTaskId: string, toTaskId: string) => void;
}

function timeOf(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleString(undefined, { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

/**
 * 切换图（docs/118 §7.8）：每行一个窗口，从左到右是它先后做过的任务；箭头上写什么时候切、
 * 为什么切、怎么判断的（确定性青色 / 模型紫色），每个箭头都能「合并回去」。
 */
export function WorkbenchSwitchGraph({ threads, selectedTaskId, onSelectTask, onOpenTask, onMergeBack }: WorkbenchSwitchGraphProps) {
  const { t } = useTranslation("workbench");
  const rows = useMemo(() => buildSwitchGraph(threads), [threads]);
  const layouts = usePanesStore((s) => s.layouts);
  const labels = useMemo(() => {
    const find = usePanesStore.getState().findTabBySessionAcrossLayouts;
    return new Map(
      rows.map((row) => {
        const location = find(row.sessionId);
        const base = location ? `${location.layoutName} · ${location.tab.title}` : t("switchView.row", { cli: row.cli });
        return [row.sessionId, base];
      }),
    );
    // layouts 变化时重新反查标签名
  }, [rows, layouts, t]);

  if (rows.length === 0) {
    return (
      <div className="flex h-full items-center justify-center text-[length:var(--text-small)] text-[var(--app-text-tertiary)]" data-testid="workbench-switch-graph">
        {t("switchView.empty")}
      </div>
    );
  }

  return (
    <div className="app-scrollbar h-full overflow-auto px-4 pb-6 pt-24" data-testid="workbench-switch-graph">
      <ul className="flex flex-col gap-3">
        {rows.map((row) => (
          <li key={row.sessionId} className="rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] p-3" data-testid="workbench-switch-row">
            <div className="mb-2 flex items-center gap-2 text-[length:var(--text-caption)] text-[var(--app-text-tertiary)]">
              <span className="truncate font-semibold text-[var(--app-text-secondary)]">{labels.get(row.sessionId)}</span>
              {row.arrows.length === 0 && <span>· {t("switchView.noSwitch")}</span>}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              {row.nodes.map((node, index) => {
                const arrow = index > 0 ? row.arrows.find((item) => item.toTaskId === node.taskId) : undefined;
                const color = stateColor(node.state);
                const arrowColor = arrow?.how === "model" ? MODEL_SPLIT_COLOR : DETERMINISTIC_SPLIT_COLOR;
                return (
                  <Fragment key={`${node.taskId}:${index}`}>
                    {arrow && (
                      <div className="flex flex-col items-center gap-0.5 px-1 text-[length:var(--text-caption)]" style={{ color: arrowColor }}>
                        <span className="tabular-nums">{timeOf(arrow.at)}</span>
                        <ArrowRight className="size-4" aria-hidden="true" />
                        <span className="max-w-40 truncate">
                          {t(`switchView.${arrow.how === "model" ? "model" : arrow.how === "system" ? "system" : "user"}`)}
                          {arrow.why ? ` · ${arrow.why}` : ""}
                          {arrow.confidence !== null ? ` · ${t("switchView.confidence", { value: arrow.confidence.toFixed(2) })}` : ""}
                        </span>
                        <button
                          type="button"
                          className="rounded px-1 text-[var(--app-text-secondary)] underline-offset-2 hover:bg-[var(--app-hover)] hover:underline"
                          onClick={() => onMergeBack(arrow.toTaskId, arrow.fromTaskId)}
                        >
                          {t("switchView.mergeBack")}
                        </button>
                      </div>
                    )}
                    <button
                      type="button"
                      className="flex max-w-56 flex-col items-start gap-0.5 rounded-md border px-2.5 py-1.5 text-left hover:bg-[var(--app-hover)]"
                      style={{
                        borderColor: node.current ? color : "var(--app-border)",
                        borderWidth: node.current ? 2 : 1,
                        outline: selectedTaskId === node.taskId ? "2px solid var(--app-accent)" : undefined,
                      }}
                      onClick={() => onSelectTask(node.taskId)}
                      onDoubleClick={() => onOpenTask(node.taskId)}
                    >
                      <span className="w-full truncate text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)]">{node.title}</span>
                      <span className="text-[length:var(--text-caption)]" style={{ color }}>
                        {t(`states.${node.state}`)}
                        {node.current ? ` · ${t("switchView.current")}` : ""}
                      </span>
                    </button>
                  </Fragment>
                );
              })}
            </div>
          </li>
        ))}
      </ul>
    </div>
  );
}
