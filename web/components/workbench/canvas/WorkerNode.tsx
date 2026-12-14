import { memo } from "react";
import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { useTranslation } from "react-i18next";
import { WORKER_EDGE_COLOR } from "../stateStyle";

export interface WorkerData extends Record<string, unknown> {
  cli: string;
  status: string | null;
  alive: boolean;
}

export type WorkerNodeType = Node<WorkerData, "worker">;

const HIDDEN_HANDLE = "!pointer-events-none !h-1 !w-1 !min-h-0 !min-w-0 !border-0 !bg-transparent";

/** leader 派出的 worker：挂在任务卡下方的小条，跟着会话走（docs/118 §7.7 与子任务区分）。 */
function WorkerNodeImpl({ data, width, height }: NodeProps<WorkerNodeType>) {
  const { t } = useTranslation("workbench");
  return (
    <div
      data-testid="workbench-worker"
      className="flex items-center gap-1.5 rounded-md border border-dashed px-2 text-[length:var(--text-caption)] text-[var(--app-text-secondary)]"
      style={{
        width,
        height,
        borderColor: WORKER_EDGE_COLOR,
        background: "var(--app-panel-bg)",
        opacity: data.alive ? 1 : 0.55,
      }}
    >
      <Handle type="target" position={Position.Top} className={HIDDEN_HANDLE} isConnectable={false} />
      <span
        className="size-1.5 shrink-0 rounded-full"
        style={{ background: data.alive ? WORKER_EDGE_COLOR : "var(--app-text-tertiary)" }}
        aria-hidden="true"
      />
      <span className="truncate">{t("workerLabel", { cli: data.cli })}</span>
    </div>
  );
}

export const WorkerNode = memo(WorkerNodeImpl);
