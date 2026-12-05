// 粒子层：一张铺满浮层的 <canvas>。只有在有东西要动（常驻流动的连线、还没播完的事件效果）时才排帧，
// 动完就停；暂停（窗口失焦、分屏不可见）或强度 off 时清空画面、不排任何帧。
import { useEffect, useRef } from "react";
import { drawFrame, readPalette } from "./draw";
import type { PaneEdge, Positions } from "./geometry";
import { ParticleTimeline, planFrame, runAnimation } from "./particles";
import type { FlowEvent } from "./pipeEvents";
import type { AnimationIntensity } from "./settings";

export interface ParticleLayerProps {
  edges: readonly PaneEdge[];
  events: readonly FlowEvent[];
  positions: Positions;
  intensity: AnimationIntensity;
  ambientFlow: boolean;
  paused: boolean;
  /** 主题变了重新取颜色。 */
  themeKey: string;
}

/** canvas 像素尺寸跟随显示尺寸和 devicePixelRatio，变了才重设（重设会清空画布）。 */
function fitCanvas(canvas: HTMLCanvasElement, context: CanvasRenderingContext2D): { width: number; height: number } {
  const rect = canvas.getBoundingClientRect();
  const ratio = window.devicePixelRatio || 1;
  const width = Math.round(rect.width * ratio);
  const height = Math.round(rect.height * ratio);
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
  }
  context.setTransform(ratio, 0, 0, ratio, 0, 0);
  return { width: rect.width, height: rect.height };
}

export function ParticleLayer({ edges, events, positions, intensity, ambientFlow, paused, themeKey }: ParticleLayerProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const timeline = useRef(new ParticleTimeline());

  useEffect(() => {
    const canvas = canvasRef.current;
    const context = canvas?.getContext("2d");
    if (!canvas || !context) return;
    const clear = () => {
      const size = fitCanvas(canvas, context);
      context.clearRect(0, 0, size.width, size.height);
    };
    if (paused || intensity === "off" || (edges.length === 0 && events.length === 0)) {
      clear();
      return;
    }
    const palette = readPalette(canvas);
    const draw = () => {
      const now = Date.now();
      clear();
      const plan = planFrame({ timeline: timeline.current, edges, events, positions, intensity, ambientFlow, now });
      drawFrame(context, plan, positions, intensity, ambientFlow, palette, now);
      return plan.animating;
    };
    const stop = runAnimation(draw, intensity);
    return () => {
      stop();
    };
  }, [ambientFlow, edges, events, intensity, paused, positions, themeKey]);

  return <canvas ref={canvasRef} className="ccp-canvas-fx-particles" aria-hidden="true" />;
}
