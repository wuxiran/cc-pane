import { useCallback, useEffect, useRef } from "react";
import type { ReactFlowInstance } from "@xyflow/react";
import { cardSize } from "@/lib/workbench/canvasLayout";
import type { TaskThread } from "@/types/workbench";
import type { CanvasModel } from "./useCanvasModel";

const FLY_ZOOM = 0.9;

interface FlyToTaskDeps {
  flow: Pick<ReactFlowInstance, "setCenter" | "getZoom">;
  model: CanvasModel;
  byId: ReadonlyMap<string, TaskThread>;
  /** nonce 变化才飞（同一张卡可以反复飞）。 */
  flyTo: { taskId: string; nonce: number } | null;
}

/** 镜头飞到某张卡并闪一下。 */
export function useFlyToTask({ flow, model, byId, flyTo }: FlyToTaskDeps): void {
  const positions = model.sheet.positions;
  const flyToTask = useCallback(
    (taskId: string) => {
      const at = positions[taskId];
      const thread = byId.get(taskId);
      if (!at || !thread) return;
      const size = cardSize(thread);
      void flow.setCenter(at.x + size.width / 2, at.y + size.height / 2, {
        zoom: Math.max(flow.getZoom(), FLY_ZOOM),
        duration: 300,
      });
      model.flash(taskId);
    },
    [byId, flow, model, positions],
  );

  const flyRef = useRef(flyToTask);
  flyRef.current = flyToTask;
  const nonce = flyTo?.nonce;
  const taskId = flyTo?.taskId;
  useEffect(() => {
    if (taskId) flyRef.current(taskId);
  }, [nonce, taskId]);
}
