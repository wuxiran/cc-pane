// 管道层（SVG）：每条连线一组细线 + 流动虚线 + 两端端口，颜色跟着这条线上最新事件的阶段。
// 结构与内置 PipeSvgLayer 相同；动画全是 CSS（styles.css），强度 / 暂停由外层 class 控制。
import { curvePath, edgeCurve, eventCurve, latestEdgeEvent, type PaneEdge, type Positions } from "./geometry";
import type { FlowEvent, PipePhase } from "./pipeEvents";

type PipeState = PipePhase | "idle";

const TONES = [
  ["accent", "var(--ccp-cfx-pipe)"],
  ["warning", "var(--app-status-warning)"],
  ["success", "var(--app-status-success)"],
  ["danger", "var(--app-status-danger)"],
] as const;

function tone(phase: PipeState): (typeof TONES)[number][0] {
  switch (phase) {
    case "queued": return "warning";
    case "delivered": return "success";
    case "failed": return "danger";
    default: return "accent";
  }
}

export function phaseColor(phase: PipeState): string {
  return TONES.find(([name]) => name === tone(phase))![1];
}

function Port({ x, y, color }: { x: number; y: number; color: string }) {
  return (
    <g className="ccp-cfx-port">
      <circle cx={x} cy={y} r={5.5} fill="none" stroke={color} strokeOpacity="0.22" strokeWidth="0.9" className="ccp-cfx-port-aura" />
      <circle cx={x} cy={y} r={3.6} fill="var(--ccp-cfx-channel)" stroke={color} strokeWidth="1.15" className="ccp-cfx-port-ring" />
      <circle cx={x} cy={y} r={2.5} fill="none" stroke={color} strokeOpacity="0.8" strokeWidth="0.75" strokeDasharray="1.8 2.7" className="ccp-cfx-port-orbit" />
      <circle cx={x} cy={y} r={1.4} fill={color} fillOpacity="0.96" className="ccp-cfx-port-core" />
      <circle cx={x} cy={y} r={0.55} fill="var(--ccp-cfx-highlight)" className="ccp-cfx-port-spark" />
    </g>
  );
}

export function PipeLayer({ edges, events, positions }: { edges: readonly PaneEdge[]; events: readonly FlowEvent[]; positions: Positions }) {
  return (
    <svg className="ccp-canvas-fx-pipes" aria-hidden="true" focusable="false" data-pipe-count={edges.length}>
      <defs>
        {TONES.map(([name, color]) => (
          <marker key={name} id={`ccp-cfx-arrow-${name}`} markerWidth="5.5" markerHeight="5.5" refX="5" refY="2.75" orient="auto" markerUnits="userSpaceOnUse">
            <path d="M 0 0 L 5.5 2.75 L 0 5.5 Z" fill={color} />
          </marker>
        ))}
        {TONES.map(([name, color]) => (
          <linearGradient key={name} id={`ccp-cfx-core-${name}`} x1="0%" y1="0%" x2="100%" y2="0%">
            <stop offset="0%" stopColor={color} stopOpacity="0.35" />
            <stop offset="18%" stopColor={color} stopOpacity="0.9" />
            <stop offset="52%" stopColor={color} stopOpacity="1" />
            <stop offset="100%" stopColor={color} stopOpacity="0.5" />
          </linearGradient>
        ))}
        <filter id="ccp-cfx-glow" x="-35%" y="-45%" width="170%" height="190%">
          <feGaussianBlur in="SourceGraphic" stdDeviation="1.3" result="blur" />
          <feMerge>
            <feMergeNode in="blur" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
      </defs>
      {edges.map((edge) => {
        const source = positions[edge.fromPaneId];
        const target = positions[edge.toPaneId];
        if (!source || !target) return null;
        const event = latestEdgeEvent(edge, events);
        const phase: PipeState = event?.phase ?? "idle";
        // 事件可能是反方向（worker → master 的 report）：箭头跟着事件走
        const curve = (event && eventCurve(event, positions)) || edgeCurve(source, target);
        const d = curvePath(curve);
        const color = phaseColor(phase);
        const name = tone(phase);
        return (
          <g key={edge.id} className={`ccp-cfx-pipe ccp-cfx-pipe-${phase}`} data-pipe-phase={phase} style={{ color }}>
            <path d={d} fill="none" stroke={color} strokeOpacity="0.14" strokeWidth={5} strokeLinecap="round" filter="url(#ccp-cfx-glow)" className="ccp-cfx-aura" />
            <path d={d} fill="none" stroke={color} strokeOpacity="0.2" strokeWidth={1.8} strokeLinecap="round" className="ccp-cfx-casing" />
            <path d={d} fill="none" stroke="var(--ccp-cfx-channel)" strokeOpacity="0.5" strokeWidth="0.7" strokeLinecap="round" className="ccp-cfx-channel" />
            <path d={d} fill="none" stroke={`url(#ccp-cfx-core-${name})`} strokeOpacity="0.84" strokeWidth={1.1} strokeLinecap="round" markerEnd={`url(#ccp-cfx-arrow-${name})`} className="ccp-cfx-path" />
            <path d={d} fill="none" stroke={color} strokeOpacity="0.92" strokeWidth="1.15" strokeDasharray="10 8" strokeLinecap="round" className="ccp-cfx-signal" />
            <path d={d} fill="none" stroke={color} strokeOpacity="0.52" strokeWidth="0.7" strokeDasharray="1 28" strokeLinecap="round" filter="url(#ccp-cfx-glow)" className="ccp-cfx-energy" />
            <path d={d} fill="none" stroke="var(--ccp-cfx-highlight)" strokeOpacity="0.38" strokeWidth="0.35" strokeDasharray="1 44" strokeLinecap="round" className="ccp-cfx-spark" />
            <Port x={curve.startX} y={curve.startY} color={color} />
            <Port x={curve.endX} y={curve.endY} color={color} />
          </g>
        );
      })}
    </svg>
  );
}
