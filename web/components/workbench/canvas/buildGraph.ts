/**
 * 任务 + 位置 → xyflow 节点与连线（docs/118 §7.1/§7.7）：
 * - 区域：每个工作空间一个虚线外框，包住成员卡（含 worker 小条）
 * - 卡片之间的连线（流程 / 父子 / 关联 / 接续）：见 linkEdges.ts
 * - worker：卡片下方小条，青色虚线
 * - 手动区域框：用户自己画的框，绑定的卡跟着框走（docs/118「绑定」）
 */
import type { Edge, Node } from "@xyflow/react";
import type { TaskThread } from "@/types/workbench";
import {
  cardSize,
  groupZones,
  workerOffset,
  workerSessions,
  zoneRect,
  WORKER_H,
  WORKER_W,
  type XY,
} from "@/lib/workbench/canvasLayout";
import { WORKER_EDGE_COLOR } from "../stateStyle";
import { linkEdges, type LinkLabels } from "./linkEdges";
import type { ManualZone } from "@/lib/workbench/canvasBook";
import type { CanvasSearchResult } from "@/lib/workbench/canvasSearch";
import type { FrameData } from "./FrameNode";
import type { TaskCardData } from "./TaskCardNode";
import type { WorkerData } from "./WorkerNode";
import type { ZoneData } from "./ZoneNode";

export const ZONE_PREFIX = "zone:";
export const FRAME_PREFIX = "frame:";
export const WORKER_PREFIX = "worker:";

export type FrameHandlers = Pick<FrameData, "onRename" | "onEditDone" | "onResizeStart" | "onResizeEnd">;

export interface GraphOptions {
  positions: Readonly<Record<string, XY>>;
  selected: ReadonlySet<string>;
  far: boolean;
  now: number;
  /** 搜索命中（卡片 / 区域 / 区域框）；null = 没在搜索 */
  matches: CanvasSearchResult | null;
  flashing: ReadonlySet<string>;
  followsLabel: string;
  /** 流程 / 父子 / 关联连线上的字（缺省不标） */
  linkLabels?: Partial<Omit<LinkLabels, "follows">>;
  /** 选中的连线 id（后端连线 id，如 `parent:<子任务>`） */
  selectedLinkId?: string | null;
  onMarkDone: (thread: TaskThread) => void;
  /** 工作空间区域标题栏的「+」：传区域里任一张卡（带出工作空间 / 机器） */
  onNewTaskInZone?: (sample: TaskThread) => void;
  /** 手动区域框与绑定（缺省 = 没有） */
  frames?: {
    zones: readonly ManualZone[];
    bindings: Readonly<Record<string, string>>;
    editingZoneId: string | null;
    dropZoneId: string | null;
    handlers: FrameHandlers;
  };
}

export interface Graph {
  nodes: Node[];
  edges: Edge[];
  /** 区域 key → 成员任务 id（拖区域时整体平移） */
  zoneMembers: Map<string, string[]>;
}

export function buildGraph(threads: readonly TaskThread[], options: GraphOptions): Graph {
  const { positions } = options;
  const byId = new Map(threads.map((thread) => [thread.id, thread]));
  const titles = new Map(threads.map((thread) => [thread.id, thread.title]));
  const nodes: Node[] = [];
  const edges: Edge[] = [];
  const zoneMembers = new Map<string, string[]>();

  const frames = options.frames;
  const zoneNames = new Map((frames?.zones ?? []).map((zone) => [zone.id, zone.name]));
  for (const zone of frames?.zones ?? []) {
    const bound = threads.filter((thread) => frames?.bindings[thread.id] === zone.id).length;
    const data: FrameData = {
      zoneId: zone.id,
      name: zone.name,
      bound,
      far: options.far,
      editing: frames?.editingZoneId === zone.id,
      searchHit: options.matches?.frames.has(zone.id) ?? false,
      dropTarget: frames?.dropZoneId === zone.id,
      ...frames!.handlers,
    };
    nodes.push({
      id: `${FRAME_PREFIX}${zone.id}`,
      type: "frame",
      position: { x: zone.x, y: zone.y },
      width: zone.width,
      height: zone.height,
      data,
      draggable: true,
      dragHandle: ".workbench-zone-handle",
      selectable: false,
      focusable: false,
      zIndex: -1,
    });
  }

  for (const zone of groupZones(threads)) {
    const members = zone.taskIds.map((id) => byId.get(id)).filter((thread): thread is TaskThread => Boolean(thread));
    const rect = zoneRect(members, positions);
    zoneMembers.set(zone.key, zone.taskIds);
    if (!rect) continue;
    const sample = members[0];
    const onNewTaskInZone = options.onNewTaskInZone;
    const data: ZoneData = {
      label: zone.label,
      kind: zone.kind,
      count: members.length,
      far: options.far,
      searchHit: options.matches?.zones.has(zone.key) ?? false,
      // 「+」是在这个工作空间新建；按布局分区时一个布局里可能有好几个工作空间，不给
      onNewTask: onNewTaskInZone && sample && zone.kind === "workspace" ? () => onNewTaskInZone(sample) : undefined,
    };
    nodes.push({
      id: `${ZONE_PREFIX}${zone.key}`,
      type: "zone",
      position: { x: rect.x, y: rect.y },
      width: rect.width,
      height: rect.height,
      data,
      draggable: true,
      dragHandle: ".workbench-zone-handle",
      selectable: false,
      focusable: false,
      zIndex: -2,
    });
  }

  for (const thread of threads) {
    const at = positions[thread.id];
    if (!at) continue;
    const size = cardSize(thread);
    const data: TaskCardData = {
      thread,
      far: options.far,
      now: options.now,
      dimmed: options.matches !== null && !options.matches.cards.has(thread.id),
      searchHit: options.matches?.directCards.has(thread.id) ?? false,
      flash: options.flashing.has(thread.id),
      titles,
      boundTo: frames?.bindings[thread.id] ? zoneNames.get(frames.bindings[thread.id]) ?? null : null,
      onMarkDone: options.onMarkDone,
    };
    nodes.push({
      id: thread.id,
      type: "task",
      position: at,
      width: size.width,
      height: size.height,
      data,
      selected: options.selected.has(thread.id),
    });

    workerSessions(thread).forEach((session, index) => {
      const offset = workerOffset(index, thread);
      const id = `${WORKER_PREFIX}${thread.id}:${session.sessionId}`;
      const workerData: WorkerData = {
        sessionId: session.sessionId,
        cli: session.cli,
        status: session.status,
        alive: session.alive,
        label: session.lastPrompt?.trim() || null,
      };
      nodes.push({
        id,
        type: "worker",
        position: { x: at.x + offset.x, y: at.y + offset.y },
        width: WORKER_W,
        height: WORKER_H,
        data: workerData,
        draggable: false,
        selectable: false,
        focusable: false,
      });
      edges.push({
        id: `e-worker:${id}`,
        source: thread.id,
        target: id,
        type: "straight",
        style: { stroke: WORKER_EDGE_COLOR, strokeDasharray: "4 3", strokeWidth: 1.2 },
        focusable: false,
        selectable: false,
      });
    });
  }

  const labels: LinkLabels = {
    flow: options.linkLabels?.flow ?? "",
    parent: options.linkLabels?.parent ?? "",
    related: options.linkLabels?.related ?? "",
    follows: options.followsLabel,
  };
  edges.push(...linkEdges(threads, { positions, labels, selectedLinkId: options.selectedLinkId }));

  return { nodes, edges, zoneMembers };
}
