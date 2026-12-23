/** 画布的「整理」与「自动整理」：手动整理进历史并 fitView；自动整理跟着任务变化重排、不进历史、不动视口。 */
import { useCallback, useEffect, useMemo, type RefObject } from "react";
import type { ReactFlowInstance } from "@xyflow/react";
import { footprint } from "@/lib/workbench/canvasLayout";
import type { CanvasSheet } from "@/lib/workbench/canvasBook";
import { zoneOf } from "@/lib/workbench/zoning";
import type { TaskThread } from "@/types/workbench";
import type { CanvasActions } from "./useCanvasActions";
import type { CanvasModel } from "./useCanvasModel";

interface AutoTidyDeps {
  model: CanvasModel;
  actions: CanvasActions;
  flow: Pick<ReactFlowInstance, "fitView">;
  threads: readonly TaskThread[];
  containerRef: RefObject<HTMLDivElement | null>;
  /** 拖动进行中（非空）时不自动重排 */
  dragBase: RefObject<CanvasSheet | null>;
  /** 分区依据的变化信号（按布局分区时窗格变了就变），见 layoutZoning.useZoningVersion */
  zoningVersion?: string;
}

export function useAutoTidy({ model, actions, flow, threads, containerRef, dragBase, zoningVersion = "" }: AutoTidyDeps) {
  const aspect = useCallback((): number | undefined => {
    const rect = containerRef.current?.getBoundingClientRect();
    const width = rect && rect.width > 0 ? rect.width : window.innerWidth;
    const height = rect && rect.height > 0 ? rect.height : window.innerHeight;
    return width > 0 && height > 0 ? width / height : undefined;
  }, []);

  // 整理按画布容器的宽高比排，再 fitView 让结果铺满一屏（工具栏「整理」与右键「整理画布」都走这里）。
  const tidy = useCallback(() => {
    actions.tidy(threads, aspect());
    window.setTimeout(() => void flow.fitView({ padding: 0.1, duration: 200 }), 50);
  }, [actions, aspect, flow, threads]);

  // 换分区依据：区域整个变了，原地留着会叠在一起，直接整理一次
  const setZoneBy = useCallback(
    (value: CanvasModel["zoneBy"]) => {
      if (value === model.zoneBy) return;
      model.setZoneBy(value);
      window.setTimeout(tidy, 0);
    },
    [model, tidy],
  );

  const setAutoTidy = useCallback(
    (value: boolean) => {
      model.setAutoTidy(value);
      if (value) tidy();
    },
    [model, tidy],
  );

  // 自动整理：卡片集合、尺寸（worker 条数 / 父子）、所属区域或绑定变了才重排；不进撤销历史，也不动视口。
  const layoutKey = useMemo(
    () =>
      threads
        .map((thread) => {
          const size = footprint(thread);
          const bound = model.sheet.bindings[thread.id] ?? "";
          return `${thread.id}|${zoneOf(thread).key}|${thread.relations.parent ?? ""}|${size.width}x${size.height}|${bound}`;
        })
        .sort()
        .join(";")
      + `#${model.sheet.zones.map((zone) => `${zone.id}:${zone.x + zone.width}`).join(",")}`,
    // zoningVersion：卡片没变但它归的区域变了（按布局分区时标签挪了布局）也要重排
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [threads, model.sheet.bindings, model.sheet.zones, zoningVersion],
  );
  const autoTidyNow = actions.autoTidyNow;
  const autoTidyOn = model.autoTidy;
  useEffect(() => {
    if (!autoTidyOn || threads.length === 0 || dragBase.current) return;
    autoTidyNow(threads, aspect());
    // layoutKey 概括了 threads 里影响布局的部分；只按它触发。
  }, [autoTidyOn, layoutKey, autoTidyNow, aspect]);

  return { tidy, setAutoTidy, setZoneBy };
}
