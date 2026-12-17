import { memo, useCallback, type KeyboardEvent, type MouseEvent } from "react";
import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { useTranslation } from "react-i18next";
import { WORKER_EDGE_COLOR } from "../stateStyle";
import { focusTaskSession } from "../workbenchActions";

export interface WorkerData extends Record<string, unknown> {
  sessionId: string;
  cli: string;
  status: string | null;
  alive: boolean;
  /** worker 自己最后一次收到的输入（派给它的活），没有就退回「worker」 */
  label: string | null;
}

export type WorkerNodeType = Node<WorkerData, "worker">;

const HIDDEN_HANDLE = "!pointer-events-none !h-1 !w-1 !min-h-0 !min-w-0 !border-0 !bg-transparent";

type WorkerPhase = "running" | "waiting" | "idle";

/** 终端状态（SessionStatus 的 camelCase 值）归成三档，给小条上的圆点和状态词用。 */
export function workerPhase(status: string | null): WorkerPhase {
  if (status === "waitingInput") return "waiting";
  if (status === "thinking" || status === "executing" || status === "running" || status === "active") return "running";
  return "idle";
}

const PHASE_COLOR: Record<WorkerPhase, string> = {
  running: WORKER_EDGE_COLOR,
  waiting: "var(--app-status-warning)",
  idle: "var(--app-text-tertiary)",
};

/** leader 派出的 worker：挂在任务卡下方的小条，点一下跳到那个会话（docs/118 §7.7 与子任务区分）。 */
function WorkerNodeImpl({ data, width, height }: NodeProps<WorkerNodeType>) {
  const { t } = useTranslation("workbench");
  const phase = workerPhase(data.status);
  const title = data.label ?? t("workerFallback");
  const open = useCallback(
    (event: MouseEvent | KeyboardEvent) => {
      event.stopPropagation();
      void focusTaskSession(data.sessionId);
    },
    [data.sessionId],
  );
  return (
    <div
      data-testid="workbench-worker"
      role="button"
      tabIndex={0}
      title={t("workerOpen", { title, cli: data.cli })}
      onClick={open}
      onKeyDown={(event) => {
        if (event.key === "Enter" || event.key === " ") open(event);
      }}
      className="nodrag flex items-center gap-1.5 rounded-md border border-dashed px-2 text-[length:var(--text-caption)] text-[var(--app-text-secondary)] hover:text-[var(--app-text-primary)]"
      style={{ width, height, borderColor: WORKER_EDGE_COLOR, background: "var(--app-panel-bg)" }}
    >
      <Handle type="target" position={Position.Top} className={HIDDEN_HANDLE} isConnectable={false} />
      <span className="size-1.5 shrink-0 rounded-full" style={{ background: PHASE_COLOR[phase] }} aria-hidden="true" />
      <span className="shrink-0" data-testid="workbench-worker-phase">{t(`workerPhase.${phase}`)}</span>
      <span className="min-w-0 flex-1 truncate" data-testid="workbench-worker-title">{title}</span>
      <span className="shrink-0 text-[var(--app-text-tertiary)]">{data.cli}</span>
    </div>
  );
}

export const WorkerNode = memo(WorkerNodeImpl);
