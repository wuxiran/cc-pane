// canvas 2D 绘制：脉冲、送达闪光、失败碎裂、常驻流动粒子。笔触与内置 ParticleCanvasLayer 一致。
import { edgeCurve, pointOnCubicCurve, type CubicCurve, type PaneEdge, type Positions } from "./geometry";
import {
  AMBIENT_FLOW_DURATION_MS,
  DELIVERED_FLASH_MS,
  FAILED_FLASH_MS,
  QUEUED_PULSE_MS,
  type FramePlan,
} from "./particles";
import type { AnimationIntensity } from "./settings";

const AMBIENT_PACKET_OFFSETS = [0, 0.2, 0.4, 0.6, 0.8];
/** 常驻流动关掉时，flowing 事件自己画一串小包（开着时流动由常驻粒子表现，不再叠一层）。 */
const FLOWING_PACKET_OFFSETS = [0, 0.33, 0.66];

export interface Palette {
  pipe: string;
  secondary: string;
  highlight: string;
  success: string;
  warning: string;
  failure: string;
}

type Point = { x: number; y: number };

function clampUnit(value: number): number {
  return Math.min(1, Math.max(0, value));
}

/** 从主题变量取颜色；宿主去掉 canvas 专用变量后退回强调色。 */
export function readPalette(element: Element): Palette {
  const styles = getComputedStyle(element);
  const read = (...names: string[]) => {
    for (const name of names) {
      const value = styles.getPropertyValue(name).trim();
      if (value) return value;
    }
    return "";
  };
  const pipe = read("--app-canvas-pipe-primary", "--app-accent") || "#22d3ee";
  return {
    pipe,
    secondary: read("--app-canvas-pipe-secondary") || pipe,
    highlight: read("--app-canvas-pipe-highlight", "--app-text-primary") || pipe,
    success: read("--app-status-success") || pipe,
    warning: read("--app-status-warning") || pipe,
    failure: read("--app-status-danger") || pipe,
  };
}

function drawParticle(context: CanvasRenderingContext2D, x: number, y: number, color: string, radius: number, alpha = 1): void {
  context.save();
  context.globalAlpha = alpha;
  context.fillStyle = color;
  context.shadowColor = color;
  context.shadowBlur = Math.max(2.2, radius * 2);
  context.beginPath();
  context.arc(x, y, radius, 0, Math.PI * 2);
  context.fill();
  context.restore();
}

function drawTrail(context: CanvasRenderingContext2D, from: Point, to: Point, color: string, alpha: number, width: number): void {
  context.save();
  context.globalAlpha = alpha;
  context.strokeStyle = color;
  context.lineWidth = width;
  context.lineCap = "round";
  context.beginPath();
  context.moveTo(from.x, from.y);
  context.lineTo(to.x, to.y);
  context.stroke();
  context.restore();
}

function drawRing(context: CanvasRenderingContext2D, x: number, y: number, radius: number, color: string, alpha: number, width: number): void {
  context.save();
  context.globalAlpha = alpha;
  context.strokeStyle = color;
  context.lineWidth = width;
  context.beginPath();
  context.arc(x, y, radius, 0, Math.PI * 2);
  context.stroke();
  context.restore();
}

/** 排队：源端口三圈扩散。 */
function drawPulse(context: CanvasRenderingContext2D, point: Point, progress: number, palette: Palette): void {
  [0, 0.24, 0.48].forEach((delay, index) => {
    const phase = clampUnit((progress - delay) / (1 - delay));
    if (phase <= 0) return;
    drawRing(context, point.x, point.y, 4 + phase * (8 + index * 2), palette.warning, (1 - phase) * (0.7 - index * 0.1), 1.65 - index * 0.22);
  });
  drawParticle(context, point.x, point.y, palette.warning, 4.8, 0.1);
  drawParticle(context, point.x, point.y, palette.warning, 2.7, 0.92);
  drawParticle(context, point.x, point.y, palette.highlight, 1, 1);
}

/** 送达：目标端口圆环 + 七颗向外散开的火花。 */
function drawDeliveryFlash(context: CanvasRenderingContext2D, point: Point, progress: number, color: string): void {
  const eased = 1 - (1 - progress) ** 2;
  [0, 0.16, 0.34].forEach((delay, index) => {
    const phase = clampUnit((progress - delay) / (1 - delay));
    if (phase <= 0) return;
    const ringEase = 1 - (1 - phase) ** 2;
    drawRing(context, point.x, point.y, 4.5 + ringEase * (11 + index * 2), color, (1 - phase) * (0.82 - index * 0.14), 1.8 - index * 0.28);
  });
  for (let index = 0; index < 7; index += 1) {
    const angle = (Math.PI * 2 * index) / 7 + eased * 0.8;
    const radius = 7 + eased * 16;
    drawParticle(context, point.x + Math.cos(angle) * radius, point.y + Math.sin(angle) * radius, color, 1.6 - eased * 0.45, (1 - progress) * 0.45);
  }
}

/** 失败：粒子停在半路碎开。 */
function drawFailure(context: CanvasRenderingContext2D, curve: CubicCurve, elapsed: number, color: string): void {
  const failureProgress = clampUnit(elapsed / FAILED_FLASH_MS);
  const point = pointOnCubicCurve(curve, 0.38 + failureProgress * 0.2);
  drawParticle(context, point.x, point.y, color, 4.5, 0.1 * (1 - failureProgress));
  drawParticle(context, point.x, point.y, color, 2.6, 0.92);
  for (let index = 0; index < 6; index += 1) {
    const angle = (Math.PI * 2 * index) / 6 + failureProgress * 1.8;
    const radius = 4 + failureProgress * 8;
    drawParticle(context, point.x + Math.cos(angle) * radius, point.y + Math.sin(angle) * radius, color, 1.25 - failureProgress * 0.35, (1 - failureProgress) * 0.62);
  }
  drawRing(context, point.x, point.y, 5 + failureProgress * 7, color, 0.58, 0.85);
}

function drawPackets(
  context: CanvasRenderingContext2D,
  curve: CubicCurve,
  progress: number,
  offsets: readonly number[],
  scale: number,
  palette: Palette,
): void {
  context.save();
  context.globalCompositeOperation = "lighter";
  offsets.forEach((offset, index) => {
    const packetProgress = (progress + offset) % 1;
    const packetScale = (1 - index * 0.08) * scale;
    const point = pointOnCubicCurve(curve, packetProgress);
    const tail = pointOnCubicCurve(curve, Math.max(0, packetProgress - 0.04));
    const lead = index % 2 === 0 ? palette.pipe : palette.secondary;
    const trail = index % 2 === 0 ? palette.secondary : palette.pipe;
    drawTrail(context, tail, point, lead, 0.48 * scale, 1.05 * packetScale);
    drawParticle(context, tail.x, tail.y, trail, 0.78 * packetScale, 0.42 * scale);
    drawParticle(context, point.x, point.y, lead, 1.45 * packetScale, 0.78 * scale);
    drawParticle(context, point.x, point.y, palette.highlight, 0.52 * packetScale, 0.86 * scale);
  });
  context.restore();
}

export function drawFrame(
  context: CanvasRenderingContext2D,
  plan: FramePlan,
  positions: Positions,
  intensity: AnimationIntensity,
  ambientFlow: boolean,
  palette: Palette,
  now: number,
): void {
  const scale = intensity === "reduced" ? 0.72 : 1;
  const loop = (now % AMBIENT_FLOW_DURATION_MS) / AMBIENT_FLOW_DURATION_MS;
  plan.ambientEdges.forEach((edge: PaneEdge) => {
    drawPackets(context, edgeCurve(positions[edge.fromPaneId], positions[edge.toPaneId]), loop, AMBIENT_PACKET_OFFSETS, scale, palette);
  });
  for (const { event, curve, elapsed } of plan.effects) {
    switch (event.phase) {
      case "queued":
        drawPulse(context, { x: curve.startX, y: curve.startY }, clampUnit(elapsed / QUEUED_PULSE_MS), palette);
        break;
      case "flowing":
        if (!ambientFlow) drawPackets(context, curve, (elapsed % AMBIENT_FLOW_DURATION_MS) / AMBIENT_FLOW_DURATION_MS, FLOWING_PACKET_OFFSETS, scale, palette);
        break;
      case "delivered":
        drawDeliveryFlash(context, { x: curve.endX, y: curve.endY }, clampUnit(elapsed / DELIVERED_FLASH_MS), palette.success);
        break;
      case "failed":
        drawFailure(context, curve, elapsed, palette.failure);
        break;
    }
  }
}
