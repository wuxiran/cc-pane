/**
 * 画布「自动适应」：开着时卡片 / 区域变了、画布容器尺寸变了（窗口缩放、侧栏开合）都自动 fitView 铺满。
 *
 * 用户自己缩放 / 拖动画布 = 想自己看某处：由调用方关掉它（同「手动拖卡关掉自动整理」）。
 * 拖卡、拉区域进行中不适应（`isBusy`），松手后内容键变了再一次性适应，避免拖着拖着镜头乱跑。
 */
import { useCallback, useEffect, useMemo, useRef, type RefObject } from "react";
import type { Node, ReactFlowInstance } from "@xyflow/react";
import type { CanvasModel } from "./useCanvasModel";

/** 自动适应的留白比手动「适应窗口」略小：目标就是尽量满屏。 */
export const AUTO_FIT_PADDING = 0.08;
export const AUTO_FIT_CONTENT_DEBOUNCE_MS = 80;
export const AUTO_FIT_RESIZE_DEBOUNCE_MS = 120;

interface AutoFitDeps {
  enabled: boolean;
  flow: Pick<ReactFlowInstance, "fitView">;
  containerRef: RefObject<HTMLElement | null>;
  /** 概括画布内容（卡片集合、位置、尺寸、区域）；变了就重新适应 */
  contentKey: string;
  /** 拖动 / 拉伸进行中：先不适应 */
  isBusy: () => boolean;
}

export function useAutoFit({ enabled, flow, containerRef, contentKey, isBusy }: AutoFitDeps): void {
  const busyRef = useRef(isBusy);
  busyRef.current = isBusy;

  const fit = useCallback(() => {
    if (busyRef.current()) return;
    void flow.fitView({ padding: AUTO_FIT_PADDING, duration: 200 });
  }, [flow]);

  // 打开时、内容变化时：去抖一次（一次任务变化常连着改好几处）。
  useEffect(() => {
    if (!enabled) return;
    const timer = window.setTimeout(fit, AUTO_FIT_CONTENT_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [enabled, contentKey, fit]);

  // 容器尺寸变化：窗口缩放、侧栏 / 右侧面板开合。
  useEffect(() => {
    if (!enabled) return;
    const element = containerRef.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    let timer: number | undefined;
    const observer = new ResizeObserver(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(fit, AUTO_FIT_RESIZE_DEBOUNCE_MS);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      window.clearTimeout(timer);
    };
  }, [enabled, containerRef, fit]);
}

interface CanvasAutoFitDeps extends Omit<AutoFitDeps, "enabled" | "contentKey"> {
  model: CanvasModel;
  nodes: readonly Node[];
}

/** 把自动适应接到画布上；返回「停止自动适应」，用户自己缩放 / 拖动画布时调用。 */
export function useCanvasAutoFit({ model, nodes, flow, containerRef, isBusy }: CanvasAutoFitDeps): () => void {
  // 只看影响「铺满」的部分（卡片 / 区域的 id、位置、尺寸），选中、远景、闪烁等不触发。
  const contentKey = useMemo(
    () =>
      nodes
        .map((node) => {
          const width = node.width ?? node.style?.width ?? "";
          const height = node.height ?? node.style?.height ?? "";
          return `${node.id}:${Math.round(node.position.x)},${Math.round(node.position.y)}:${width}x${height}`;
        })
        .join(";"),
    [nodes],
  );
  useAutoFit({ enabled: model.autoFit, flow, containerRef, contentKey, isBusy });
  // 程序触发的 fitView / 飞到卡片 event 为 null，调用方不会走到这里。
  return useCallback(() => {
    if (model.autoFit) model.setAutoFit(false);
  }, [model]);
}
