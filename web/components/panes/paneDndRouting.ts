// 面板区 DnD 的落点解析（纯函数，便于单测）。
//
// tab 与 layout tab 共用同一个 DndContext（见 DndPaneProvider / MainViewSwitcher）：
// dnd-kit 的碰撞检测只在同一个 context 的 droppable registry 内做，layout tab 条
// 若自带 context 就永远不可能被 tab 命中。合并后靠 active.data.type 分流。
import type { LayoutEntry, PaneNode, Tab } from "@/types";
import type { LayoutStripDragNode } from "@/components/layoutbar/layoutStripReorder";

export type DndDropAction =
  | { kind: "reorder-tabs"; paneId: string; fromIndex: number; toIndex: number }
  | { kind: "move-tab"; fromPaneId: string; toPaneId: string; tabId: string; toIndex?: number }
  | { kind: "split-move-tab"; fromPaneId: string; toPaneId: string; tabId: string; edge: "right" | "bottom" }
  | { kind: "move-tab-to-layout"; fromPaneId: string; tabId: string; toLayoutId: string }
  | { kind: "reference-terminal"; tabId: string; toPaneId: string; toTabId: string }
  | { kind: "layout-strip-drop"; active: LayoutStripDragNode; over: LayoutStripDragNode }
  | null;

export interface PaneDndContextData {
  /** 扁平化的全部 panel（usePanesStore.allPanels()） */
  panels: Array<{ id: string; tabs: Tab[] }>;
  /** 全部布局（usePanesStore.layouts，含星标） */
  layouts: Array<Pick<LayoutEntry, "id" | "kind"> & { rootPane?: PaneNode }>;
  currentLayoutId: string;
}

interface DragNode {
  id: string;
  data?: Record<string, unknown>;
}

function toStripNode(node: DragNode): LayoutStripDragNode | null {
  if (node.data?.type === "layout") return { kind: "layout", id: (node.data.layoutId as string | undefined) ?? node.id };
  if (node.data?.type === "layout-group") {
    const groupId = node.data.groupId as string | undefined;
    return groupId ? { kind: "group", groupId } : null;
  }
  return null;
}

export function resolveDndDrop(
  active: DragNode,
  over: DragNode | null,
  ctx: PaneDndContextData,
): DndDropAction {
  if (!over || active.id === over.id) return null;

  const activeType = active.data?.type;
  const overType = over.data?.type;

  if (activeType === "layout" || activeType === "layout-group") {
    // 布局条内拖放：落点（前/后/合并）与分组规则由 DndPaneProvider 按指针算命中区后交给
    // layoutGroupCommands.dropOnLayoutStrip，规则见 layoutStripReorder。
    const activeNode = toStripNode(active);
    const overNode = toStripNode(over);
    if (!activeNode || !overNode) return null;
    return { kind: "layout-strip-drop", active: activeNode, over: overNode };
  }

  if (activeType !== "tab") return null;

  const fromPaneId = active.data?.paneId as string | undefined;
  if (!fromPaneId) return null;
  const tabId = active.id;

  if (overType === "layout") {
    const toLayoutId = (over.data?.layoutId as string | undefined) ?? over.id;
    const target = ctx.layouts.find((layout) => layout.id === toLayoutId);
    // 星标布局装不了终端 tab；拖到当前布局等于把 tab 挪到本布局首个 pane，
    // 是意料外的副作用，一律不接。
    if (!target || target.kind === "starred" || target.id === ctx.currentLayoutId) return null;
    return { kind: "move-tab-to-layout", fromPaneId, tabId, toLayoutId };
  }

  // 拖拽落边分屏：落到 pane 右/下边缘条 → 在目标 pane 旁开新窗格放这个 tab
  if (overType === "pane-edge") {
    const toPaneId = over.data?.paneId as string | undefined;
    const edge = over.data?.edge as "right" | "bottom" | undefined;
    if (!toPaneId || !edge) return null;
    if (!ctx.panels.some((p) => p.id === toPaneId)) return null;
    return { kind: "split-move-tab", fromPaneId, toPaneId, tabId, edge };
  }

  // 拖到 Agent 对话 / CLI 终端的内容区 → 往它的输入框放一条终端引用，标签本身不动
  if (overType === "pane-reference") {
    const toPaneId = over.data?.paneId as string | undefined;
    const toTabId = over.data?.tabId as string | undefined;
    return toPaneId && toTabId && toTabId !== tabId
      ? { kind: "reference-terminal", tabId, toPaneId, toTabId }
      : null;
  }

  if (overType !== "tab") return null;

  const toPaneId = over.data?.paneId as string | undefined;
  if (!toPaneId) return null;

  if (fromPaneId === toPaneId) {
    const panel = ctx.panels.find((p) => p.id === fromPaneId);
    if (!panel) return null;
    const fromIndex = panel.tabs.findIndex((t) => t.id === tabId);
    const toIndex = panel.tabs.findIndex((t) => t.id === over.id);
    if (fromIndex === -1 || toIndex === -1 || fromIndex === toIndex) return null;
    return { kind: "reorder-tabs", paneId: fromPaneId, fromIndex, toIndex };
  }

  const toPanel = ctx.panels.find((p) => p.id === toPaneId);
  if (!toPanel) return null;
  const toIndex = toPanel.tabs.findIndex((t) => t.id === over.id);
  return {
    kind: "move-tab",
    fromPaneId,
    toPaneId,
    tabId,
    toIndex: toIndex >= 0 ? toIndex : undefined,
  };
}
