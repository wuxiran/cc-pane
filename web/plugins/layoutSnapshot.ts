// 插件看到的窗格几何（host.layout）：纯函数，便于测试。数据源与 canvas 模式相同——
// 当前布局的面板树、终端状态、编排绑定（父子连线）；位置由调用方量 DOM 后传进来。
import { collectPanels, collectTerminalLeaves } from "@/lib/paneTree";
import { derivePipeEdges, projectCanvasNodes } from "@/lib/canvasProjection";
import type { PaneNode, TaskBinding, Tab, TerminalStatusInfo } from "@/types";
import type { PipeEvent } from "@/types/canvas";
import type { PluginLayoutEdge, PluginLayoutPane, PluginLayoutSnapshot, PluginPipeEvent, PluginRect } from "@/types/plugin";

export const EMPTY_RECT: PluginRect = { x: 0, y: 0, width: 0, height: 0 };

export function emptyLayoutSnapshot(): PluginLayoutSnapshot {
  return { visible: false, container: EMPTY_RECT, panes: [], edges: [] };
}

export interface LayoutSnapshotInput {
  layoutId: string;
  rootPane: PaneNode;
  activePaneId: string | null;
  statuses: ReadonlyMap<string, TerminalStatusInfo>;
  bindings: readonly TaskBinding[];
  visible: boolean;
  container: PluginRect;
  /** 面板 → 相对 container 的位置；量不到（还没渲染）时 null，这个面板不进快照。 */
  measure: (paneId: string) => PluginRect | null;
}

/** 标签当前的终端会话：多终端标签取第一个有会话的叶子，旧形态取 tab.sessionId。 */
export function tabSessionId(tab: Tab): string | null {
  if (tab.contentType !== "terminal") return null;
  if (tab.terminalRootPane) {
    const leaf = collectTerminalLeaves(tab.terminalRootPane).find((item) => item.sessionId);
    if (leaf?.sessionId) return leaf.sessionId;
  }
  return tab.sessionId ?? null;
}

function paneEdges(input: LayoutSnapshotInput, paneIds: ReadonlySet<string>): PluginLayoutEdge[] {
  const nodes = projectCanvasNodes({
    bindings: [...input.bindings],
    layouts: [{ id: input.layoutId, rootPane: input.rootPane }],
    layoutId: input.layoutId,
  });
  const paneOf = new Map(nodes.flatMap((node) => (node.paneId ? [[node.id, node.paneId] as const] : [])));
  const seen = new Set<string>();
  const edges: PluginLayoutEdge[] = [];
  for (const edge of derivePipeEdges(nodes)) {
    const fromPaneId = paneOf.get(edge.sourceId);
    const toPaneId = paneOf.get(edge.targetId);
    if (!fromPaneId || !toPaneId || fromPaneId === toPaneId) continue;
    if (!paneIds.has(fromPaneId) || !paneIds.has(toPaneId)) continue;
    const key = `${fromPaneId}->${toPaneId}`;
    if (seen.has(key)) continue;
    seen.add(key);
    edges.push({ fromPaneId, toPaneId });
  }
  return edges;
}

export function buildLayoutSnapshot(input: LayoutSnapshotInput): PluginLayoutSnapshot {
  const panes: PluginLayoutPane[] = [];
  for (const panel of collectPanels(input.rootPane)) {
    const rect = input.measure(panel.id);
    if (!rect) continue;
    const tab = panel.tabs.find((candidate) => candidate.id === panel.activeTabId) ?? panel.tabs[0] ?? null;
    const sessionId = tab ? tabSessionId(tab) : null;
    panes.push({
      paneId: panel.id,
      tabId: tab?.id ?? null,
      sessionId,
      title: tab?.title ?? null,
      parentTabId: tab?.parentTabId ?? null,
      rect,
      focused: panel.id === input.activePaneId,
      status: (sessionId && input.statuses.get(sessionId)?.status) || "none",
    });
  }
  const ids = new Set(panes.map((pane) => pane.paneId));
  return { visible: input.visible, container: input.container, panes, edges: paneEdges(input, ids) };
}

function sameRect(a: PluginRect, b: PluginRect): boolean {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

/** 两份快照对插件来说是否一样（几何或状态变了才通知）。 */
export function sameLayoutSnapshot(a: PluginLayoutSnapshot, b: PluginLayoutSnapshot): boolean {
  if (a.visible !== b.visible || !sameRect(a.container, b.container)) return false;
  if (a.panes.length !== b.panes.length || a.edges.length !== b.edges.length) return false;
  const panesSame = a.panes.every((p, i) => {
    const o = b.panes[i];
    return p.paneId === o.paneId && p.tabId === o.tabId && p.sessionId === o.sessionId && p.title === o.title
      && p.parentTabId === o.parentTabId && p.focused === o.focused && p.status === o.status && sameRect(p.rect, o.rect);
  });
  return panesSame && a.edges.every((e, i) => e.fromPaneId === b.edges[i].fromPaneId && e.toPaneId === b.edges[i].toPaneId);
}

/** 管道事件 → 插件事件：按会话 / 绑定找到两端所在的窗格（找不到为 null）。 */
export function toPluginPipeEvent(
  event: PipeEvent,
  snapshot: PluginLayoutSnapshot,
  bindings: readonly TaskBinding[],
): PluginPipeEvent {
  const paneOfSession = (sessionId?: string) =>
    (sessionId && snapshot.panes.find((pane) => pane.sessionId === sessionId)?.paneId) || null;
  const paneOfBinding = (bindingId?: string) => {
    const binding = bindingId ? bindings.find((item) => item.id === bindingId) : undefined;
    if (!binding) return null;
    return paneOfSession(binding.sessionId ?? undefined)
      ?? (binding.tabId && snapshot.panes.find((pane) => pane.tabId === binding.tabId)?.paneId)
      ?? null;
  };
  const { sourceId: _source, targetId: _target, ...wire } = event;
  return {
    ...wire,
    fromPaneId: paneOfSession(event.fromSession) ?? paneOfBinding(event.fromBinding),
    toPaneId: paneOfSession(event.toSession) ?? paneOfBinding(event.toBinding),
  };
}
