// 标签层（DOM）：
// - 管道中点的载荷标签：这条线上最新一条真实事件的 kind + summary，颜色跟阶段走，事件过期就消失；
// - 连线两端窗格的状态描边：等你回答时呼吸，跑完一轮（running → idle）时闪一下。
// 内置 canvas 把标签贴在卡片左上角并可点击跳转；这里盖在真实窗格上，左上角是标签栏，
// 所以挪到管道中点，且整层不接收点击（不挡终端）。
import { useEffect, useRef, useState } from "react";
import type { PluginLayoutPane } from "../../types/host";
import { eventCurve, eventOnEdge, pointOnCubicCurve, type PaneEdge, type Positions } from "./geometry";
import type { FlowEvent } from "./pipeEvents";
import { phaseColor } from "./PipeLayer";

export type PaneVisualState = "idle" | "running" | "waiting" | "failed" | "offline";

export const COMPLETED_FLASH_MS = 720;
const MAX_LABEL_WIDTH = 240;

/** 宿主给的原始终端状态 → 描边状态。 */
export function paneVisualState(status: string): PaneVisualState {
  switch (status) {
    case "waitingInput": return "waiting";
    case "error": return "failed";
    case "exited": return "offline";
    case "thinking":
    case "toolRunning":
    case "compacting":
    case "active":
    case "initializing":
      return "running";
    default: return "idle";
  }
}

function stateColor(state: PaneVisualState): string {
  switch (state) {
    case "waiting": return "var(--app-status-warning)";
    case "failed": return "var(--app-status-danger)";
    case "offline": return "var(--app-text-tertiary)";
    case "running": return "var(--ccp-cfx-pipe)";
    default: return "var(--app-border)";
  }
}

const KIND_LABEL: Record<FlowEvent["kind"], [string, string]> = {
  dispatch: ["派发", "Dispatch"],
  message: ["消息", "Message"],
  report: ["回报", "Report"],
};

/** 每条连线最新的、带摘要的真实事件（握手预览不显示标签）。 */
export function edgeLabels(edges: readonly PaneEdge[], events: readonly FlowEvent[]): Array<{ edge: PaneEdge; event: FlowEvent }> {
  const labels: Array<{ edge: PaneEdge; event: FlowEvent }> = [];
  for (const edge of edges) {
    let latest: FlowEvent | undefined;
    for (const event of events) {
      if (event.preview || !event.summary?.trim() || !eventOnEdge(edge, event)) continue;
      if (!latest || event.sequence > latest.sequence) latest = event;
    }
    if (latest) labels.push({ edge, event: latest });
  }
  return labels;
}

/** running → idle 的窗格闪一下；返回正在闪的窗格 id → 计数（计数变了 key 变，动画重播）。 */
function useCompletedFlash(panes: readonly PluginLayoutPane[], enabled: boolean, durationMs: number): Record<string, number> {
  const previous = useRef(new Map<string, PaneVisualState>());
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const [flashes, setFlashes] = useState<Record<string, number>>({});

  useEffect(() => {
    const finished = panes
      .filter((pane) => paneVisualState(pane.status) === "idle" && previous.current.get(pane.paneId) === "running")
      .map((pane) => pane.paneId);
    previous.current = new Map(panes.map((pane) => [pane.paneId, paneVisualState(pane.status)]));
    if (!enabled || finished.length === 0) return;
    setFlashes((current) => {
      const next = { ...current };
      for (const paneId of finished) {
        next[paneId] = (next[paneId] ?? 0) + 1;
        const old = timers.current.get(paneId);
        if (old) clearTimeout(old);
        timers.current.set(paneId, setTimeout(() => {
          timers.current.delete(paneId);
          setFlashes((active) => {
            const rest = { ...active };
            delete rest[paneId];
            return rest;
          });
        }, durationMs));
      }
      return next;
    });
  }, [durationMs, enabled, panes]);

  useEffect(() => () => {
    timers.current.forEach((timer) => clearTimeout(timer));
    timers.current.clear();
  }, []);

  return flashes;
}

export interface LabelLayerProps {
  panes: readonly PluginLayoutPane[];
  edges: readonly PaneEdge[];
  events: readonly FlowEvent[];
  positions: Positions;
  showLabels: boolean;
  paneOutline: boolean;
  animate: boolean;
  reduced: boolean;
  t: (zh: string, en: string) => string;
}

export function LabelLayer({ panes, edges, events, positions, showLabels, paneOutline, animate, reduced, t }: LabelLayerProps) {
  const connected = new Set(edges.flatMap((edge) => [edge.fromPaneId, edge.toPaneId]));
  const outlined = paneOutline ? panes.filter((pane) => connected.has(pane.paneId) && positions[pane.paneId]) : [];
  const flashes = useCompletedFlash(outlined, animate, reduced ? 1_100 : COMPLETED_FLASH_MS);
  const labels = showLabels ? edgeLabels(edges, events) : [];

  return (
    <div className="ccp-canvas-fx-labels">
      {outlined.map((pane) => {
        const rect = positions[pane.paneId];
        const state = paneVisualState(pane.status);
        const flash = flashes[pane.paneId];
        return (
          <div
            key={`${pane.paneId}:${flash ?? 0}`}
            className="ccp-cfx-outline"
            data-pane-id={pane.paneId}
            data-state={state}
            data-flash={flash ? "true" : undefined}
            style={{
              left: rect.x + 1,
              top: rect.y + 1,
              width: Math.max(0, rect.width - 2),
              height: Math.max(0, rect.height - 2),
              borderColor: stateColor(state),
            }}
          />
        );
      })}
      {labels.map(({ edge, event }) => {
        const curve = eventCurve(event, positions);
        if (!curve) return null;
        const mid = pointOnCubicCurve(curve, 0.5);
        const [zh, en] = KIND_LABEL[event.kind] ?? ["", event.kind];
        const summary = event.summary.trim();
        return (
          <div
            key={edge.id}
            className="ccp-cfx-label"
            data-phase={event.phase}
            title={summary}
            style={{ left: mid.x, top: mid.y, maxWidth: MAX_LABEL_WIDTH, borderColor: phaseColor(event.phase) }}
          >
            <span className="ccp-cfx-label-dot" style={{ background: phaseColor(event.phase) }} aria-hidden="true" />
            <span className="ccp-cfx-label-kind">{t(zh, en)}</span>
            <span className="ccp-cfx-label-text">{summary}</span>
          </div>
        );
      })}
    </div>
  );
}
