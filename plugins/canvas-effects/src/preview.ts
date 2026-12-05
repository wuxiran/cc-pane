// 连线握手预览：连线集合变化（第一次出现、多了一条…）时，在前几条连线上依次播一遍
// 排队 → 流动 → 送达。纯视觉，不影响真实事件。移植自内置 canvas 的 usePipePreviewEvents。
import { useEffect, useMemo, useRef, useState } from "react";
import type { PaneEdge } from "./geometry";
import type { FlowEvent, PipePhase } from "./pipeEvents";

export const PREVIEW_QUEUED_MS = 360;
export const PREVIEW_FLOWING_MS = 3_200;
export const PREVIEW_DELIVERED_MS = 900;
export const PREVIEW_EDGE_STAGGER_MS = 260;
export const MAX_PREVIEW_EDGES = 4;
const PREVIEW_SEQUENCE_BASE = Number.MAX_SAFE_INTEGER - 1_000;

function edgeSignature(edges: readonly PaneEdge[]): string {
  return edges.slice(0, MAX_PREVIEW_EDGES).map((edge) => edge.id).join("|");
}

function previewEvent(edge: PaneEdge, phase: PipePhase, runId: number, index: number): FlowEvent {
  const id = `canvas-effects-preview:${runId}:${edge.id}`;
  return {
    schemaVersion: 1,
    eventId: id,
    correlationId: id,
    sequence: PREVIEW_SEQUENCE_BASE - index,
    workspaceId: "canvas-effects-preview",
    kind: "message",
    phase,
    summary: "",
    createdAt: new Date().toISOString(),
    fromPaneId: edge.fromPaneId,
    toPaneId: edge.toPaneId,
    receivedAt: Date.now(),
    preview: true,
  };
}

export function usePreviewEvents(edges: readonly PaneEdge[], enabled: boolean): FlowEvent[] {
  const [events, setEvents] = useState<FlowEvent[]>([]);
  const runId = useRef(0);
  const signature = edgeSignature(edges);
  // 只跟着签名变：edges 每次快照都是新数组，但连线没变时不重播
  const previewEdges = useMemo(() => edges.slice(0, MAX_PREVIEW_EDGES), [signature]);

  useEffect(() => {
    if (!enabled || !signature) {
      setEvents((current) => (current.length === 0 ? current : []));
      return;
    }
    const currentRun = ++runId.current;
    const timeouts: Array<ReturnType<typeof setTimeout>> = [];
    const publish = (edge: PaneEdge, phase: PipePhase, index: number) => {
      if (currentRun !== runId.current) return;
      const event = previewEvent(edge, phase, currentRun, index);
      setEvents((current) => [...current.filter((candidate) => candidate.eventId !== event.eventId), event]);
    };
    const clear = (edge: PaneEdge) => {
      if (currentRun !== runId.current) return;
      const eventId = `canvas-effects-preview:${currentRun}:${edge.id}`;
      setEvents((current) => current.filter((event) => event.eventId !== eventId));
    };
    previewEdges.forEach((edge, index) => {
      const start = index * PREVIEW_EDGE_STAGGER_MS;
      timeouts.push(setTimeout(() => publish(edge, "queued", index), start));
      timeouts.push(setTimeout(() => publish(edge, "flowing", index), start + PREVIEW_QUEUED_MS));
      timeouts.push(setTimeout(() => publish(edge, "delivered", index), start + PREVIEW_QUEUED_MS + PREVIEW_FLOWING_MS));
      timeouts.push(setTimeout(() => clear(edge), start + PREVIEW_QUEUED_MS + PREVIEW_FLOWING_MS + PREVIEW_DELIVERED_MS));
    });
    return () => {
      timeouts.forEach((timeout) => clearTimeout(timeout));
      if (runId.current === currentRun) {
        runId.current += 1;
        setEvents([]);
      }
    };
  }, [enabled, previewEdges, signature]);

  return events;
}
