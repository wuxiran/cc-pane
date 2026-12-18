/**
 * 任务卡之间的连线 → xyflow 连线：
 * - 流程（flow）：蓝色实线箭头，右口 → 左口
 * - 父子（parent）：灰色直角线 + 箭头（来自子任务的 parent），可选中删除 / 改种类
 * - 关联（related）：琥珀色点线，无箭头
 * - 接续（follows）：紫色虚线箭头（拆出任务产生），只读
 */
import { MarkerType, type Edge } from "@xyflow/react";
import type { XY } from "@/lib/workbench/canvasLayout";
import type { TaskThread, WorkbenchLinkKind, WorkbenchTaskLink } from "@/types/workbench";
import {
  FLOW_EDGE_COLOR,
  FOLLOWS_EDGE_COLOR,
  PARENT_EDGE_COLOR,
  RELATED_EDGE_COLOR,
} from "../stateStyle";

export const LINK_EDGE_PREFIX = "e-link:";

export type LinkLabels = Record<WorkbenchLinkKind, string>;

/** 连线上带的数据：右键菜单 / 删除键据此找到后端的那条线。 */
export interface LinkEdgeData extends Record<string, unknown> {
  linkId: string;
  kind: WorkbenchLinkKind;
}

export const LINK_COLORS: Record<WorkbenchLinkKind, string> = {
  flow: FLOW_EDGE_COLOR,
  parent: PARENT_EDGE_COLOR,
  related: RELATED_EDGE_COLOR,
  follows: FOLLOWS_EDGE_COLOR,
};

/** 能手动连 / 改成的种类（接续只读）。 */
export const EDITABLE_LINK_KINDS: readonly Exclude<WorkbenchLinkKind, "follows">[] = ["flow", "parent", "related"];

export function linkEdgeData(edge: Pick<Edge, "data"> | null | undefined): LinkEdgeData | null {
  const data = edge?.data as Partial<LinkEdgeData> | undefined;
  return data && typeof data.linkId === "string" && typeof data.kind === "string" ? (data as LinkEdgeData) : null;
}

interface LinkEdgeOptions {
  positions: Readonly<Record<string, XY>>;
  labels: LinkLabels;
  selectedLinkId?: string | null;
}

function styled(kind: WorkbenchLinkKind, label: string, selected: boolean): Partial<Edge> {
  const color = LINK_COLORS[kind];
  const width = selected ? 2.6 : kind === "parent" ? 1.4 : 1.6;
  const dash = kind === "related" ? "2 4" : kind === "follows" ? "6 4" : undefined;
  return {
    label,
    labelStyle: { fill: color, fontSize: 11, fontWeight: 600 },
    labelBgStyle: { fill: "var(--app-panel-bg)" },
    style: { stroke: color, strokeWidth: width, ...(dash ? { strokeDasharray: dash } : {}) },
    markerEnd: kind === "related" ? undefined : { type: MarkerType.ArrowClosed, color, width: 16, height: 16 },
  };
}

/** 全部任务的连线（两端都在画布上、都有位置才画）。 */
export function linkEdges(threads: readonly TaskThread[], options: LinkEdgeOptions): Edge[] {
  const { positions, labels } = options;
  const known = new Set(threads.filter((thread) => positions[thread.id]).map((thread) => thread.id));
  const edges: Edge[] = [];
  const push = (id: string, link: Pick<WorkbenchTaskLink, "id" | "from" | "to" | "kind">, extra: Partial<Edge>) => {
    if (!known.has(link.from) || !known.has(link.to)) return;
    const selected = options.selectedLinkId === link.id;
    const readOnly = link.kind === "follows";
    const data: LinkEdgeData = { linkId: link.id, kind: link.kind };
    edges.push({
      id,
      source: link.from,
      target: link.to,
      data,
      selected,
      selectable: !readOnly,
      focusable: !readOnly,
      ...styled(link.kind, labels[link.kind], selected),
      ...extra,
    });
  };

  const stored = new Map<string, WorkbenchTaskLink>();
  for (const thread of threads) {
    const parent = thread.relations.parent;
    if (parent) {
      push(`e-parent:${parent}->${thread.id}`, { id: `parent:${thread.id}`, from: parent, to: thread.id, kind: "parent" }, { type: "smoothstep" });
    }
    const follows = thread.relations.follows;
    if (follows) {
      push(
        `e-follows:${follows}->${thread.id}`,
        { id: `follows:${thread.id}`, from: follows, to: thread.id, kind: "follows" },
        { type: "default", sourceHandle: "right", targetHandle: "left" },
      );
    }
    for (const link of thread.relations.links ?? []) stored.set(link.id, link);
  }
  for (const link of stored.values()) {
    if (link.kind !== "flow" && link.kind !== "related") continue;
    push(`${LINK_EDGE_PREFIX}${link.id}`, link, { type: "default", sourceHandle: "right", targetHandle: "left" });
  }
  return edges;
}
