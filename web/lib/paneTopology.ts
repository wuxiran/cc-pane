// 编排拓扑：把任务绑定与分屏里的终端叶子投影成节点，再推出父 → 子连线。
// 原是画布模式的投影（canvasProjection），画布移出核心后只留给界面插件的 host.layout
// （web/plugins/layoutSnapshot.ts）推导窗格之间的连线。
import { collectPanels, collectTerminalLeaves } from "@/lib/paneTree";
import type { PaneNode, Tab, TaskBinding, TerminalPaneLeaf } from "@/types";

export type NodeVisualState = "pending" | "running" | "waiting" | "completed" | "failed" | "idle" | "offline";

export interface TopologyNode {
  id: string;
  label: string;
  kind: "task" | "terminal";
  projectPath?: string;
  workspaceName?: string;
  cliTool?: string;
  role?: "task" | "leader" | "worker";
  bindingId?: string;
  sessionId?: string;
  paneId?: string;
  tabId?: string;
  /** Parent tab fallback for sessions launched before TaskBinding is linked. */
  parentTabId?: string;
  /** Parent session fallback when a binding has not been attached to a tab yet. */
  parentSessionId?: string;
  leafId?: string;
  layoutId?: string;
  parentId?: string;
  status: NodeVisualState;
  progress?: number;
}

export interface TopologyEdge {
  id: string;
  sourceId: string;
  targetId: string;
  readOnly: true;
}

export interface TopologyInput {
  bindings: TaskBinding[];
  layouts: Array<{ id: string; rootPane: PaneNode; kind?: string }>;
  /** Only project nodes assigned to this normal layout when provided. */
  layoutId?: string;
}

function bindingStatus(binding: TaskBinding): NodeVisualState {
  return binding.status;
}

function terminalState(leaf: TerminalPaneLeaf, sessionId?: string): NodeVisualState {
  if (leaf.disconnected || leaf.restoreBlockedReason) return "offline";
  if (sessionId) return "running";
  return "idle";
}

/** Only active sessions take part; history and failed records stay in orchestration. */
export function isTopologyVisibleBinding(binding: TaskBinding): boolean {
  return binding.status === "running";
}

function isTopologyVisibleTerminal(
  item: { leaf: TerminalPaneLeaf; sessionId?: string },
): boolean {
  return Boolean(item.sessionId) && !item.leaf.disconnected && !item.leaf.restoreBlockedReason && !item.leaf.restoring;
}

function terminalLeavesForLayout(rootPane: PaneNode): Array<{
  paneId: string;
  tab: Tab;
  leaf: TerminalPaneLeaf;
  sessionId?: string;
}> {
  return collectPanels(rootPane).flatMap((panel) => panel.tabs.flatMap((tab) => {
    if (tab.contentType !== "terminal" || !tab.terminalRootPane) return [];
    return collectTerminalLeaves(tab.terminalRootPane).map((leaf) => ({
      paneId: panel.id,
      tab,
      leaf,
      // Multi-terminal tabs historically stored the live session on the tab
      // before the leaf metadata was hydrated. Keep both identities usable.
      sessionId: leaf.sessionId ?? tab.sessionId ?? undefined,
    }));
  }));
}

function matchBindingLeaf(
  binding: TaskBinding,
  leaves: Array<{
    paneId: string;
    tab: Tab;
    leaf: TerminalPaneLeaf;
    sessionId?: string;
    layoutId: string;
  }>,
) {
  const bySession = binding.sessionId
    ? leaves.find((item) => item.sessionId === binding.sessionId)
    : undefined;
  if (bySession) return bySession;

  const byTab = binding.tabId
    ? leaves.find((item) => item.tab.id === binding.tabId)
    : undefined;
  if (byTab) return byTab;

  if (!binding.paneId) return undefined;
  const paneMatches = leaves.filter((item) => item.paneId === binding.paneId);
  return paneMatches.length === 1 ? paneMatches[0] : undefined;
}

interface BindingIdentity {
  paneId?: string;
  tabId?: string;
  parentTabId?: string;
  sessionId?: string;
  parentSessionId?: string;
  parentBindingId?: string;
  layoutId?: string;
  leafId?: string;
  projectPath?: string;
}

interface MetadataParentIds {
  bindingId?: string;
  sessionId?: string;
  tabId?: string;
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown>
    : undefined;
}

function nonEmptyString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value : undefined;
}

function metadataParentIds(binding: TaskBinding): MetadataParentIds {
  const metadata = asRecord(binding.metadata);
  if (!metadata) return {};

  // dispatchEnvelope is the durable wire contract. Keep the direct and snake
  // case fallbacks for bindings written by older adapters.
  const envelope = asRecord(metadata.dispatchEnvelope)
    ?? asRecord(metadata.dispatch_envelope)
    ?? metadata;
  return {
    bindingId: nonEmptyString(envelope.parentBindingId)
      ?? nonEmptyString(envelope.parent_binding_id)
      ?? nonEmptyString(metadata.parentBindingId)
      ?? nonEmptyString(metadata.parent_binding_id),
    sessionId: nonEmptyString(envelope.parentSessionId)
      ?? nonEmptyString(envelope.parent_session_id)
      ?? nonEmptyString(metadata.parentSessionId)
      ?? nonEmptyString(metadata.parent_session_id),
    tabId: nonEmptyString(envelope.parentTabId)
      ?? nonEmptyString(envelope.parent_tab_id)
      ?? nonEmptyString(metadata.parentTabId)
      ?? nonEmptyString(metadata.parent_tab_id),
  };
}

/** Projects bindings first, then only unbound leaves, so task identity survives layout moves. */
export function projectTopologyNodes({ bindings, layouts, layoutId }: TopologyInput): TopologyNode[] {
  const allLeaves = layouts
    .filter((layout) => layout.kind !== "starred")
    .flatMap((layout) => terminalLeavesForLayout(layout.rootPane).map((item) => ({ ...item, layoutId: layout.id })));
  const leaves = layoutId
    ? allLeaves.filter((item) => item.layoutId === layoutId)
    : allLeaves;
  const byBinding = new Map<string, BindingIdentity>();
  for (const binding of bindings) {
    const match = matchBindingLeaf(binding, allLeaves);
    const metadataParents = metadataParentIds(binding);
    byBinding.set(binding.id, match ? {
      paneId: match.paneId,
      tabId: match.tab.id,
      parentTabId: match.tab.parentTabId ?? metadataParents.tabId,
      sessionId: match.sessionId ?? binding.sessionId,
      parentSessionId: metadataParents.sessionId,
      parentBindingId: nonEmptyString(binding.parentId) ?? metadataParents.bindingId,
      layoutId: match.layoutId,
      leafId: match.leaf.id,
      projectPath: match.tab.projectPath,
    } : {
      paneId: binding.paneId,
      tabId: binding.tabId,
      sessionId: binding.sessionId,
      parentSessionId: metadataParents.sessionId,
      parentBindingId: nonEmptyString(binding.parentId) ?? metadataParents.bindingId,
    });
  }

  // A dispatch can arrive before the child binding has its tab/session fields
  // reconciled. Copy the parent's live identity into the fallback fields so a
  // running child still gets a visible static edge as soon as both cards exist.
  for (const binding of bindings) {
    const identity = byBinding.get(binding.id);
    if (!identity) continue;
    const parentBindingId = identity.parentBindingId;
    const parentIdentity = parentBindingId ? byBinding.get(parentBindingId) : undefined;
    const parentBinding = parentBindingId
      ? bindings.find((candidate) => candidate.id === parentBindingId)
      : undefined;
    identity.parentTabId ??= parentIdentity?.tabId;
    identity.parentSessionId ??= parentIdentity?.sessionId
      ?? parentBinding?.sessionId;
  }

  const taskNodes = bindings.flatMap((binding) => {
    if (!isTopologyVisibleBinding(binding)) return [];
    const identity = byBinding.get(binding.id) ?? {};
    if (layoutId && identity.layoutId !== layoutId) return [];
    return [{
      id: `binding:${binding.id}`,
      label: binding.title,
      kind: "task" as const,
      bindingId: binding.id,
      parentId: identity.parentBindingId ? `binding:${identity.parentBindingId}` : undefined,
      paneId: identity.paneId,
      tabId: identity.tabId,
      parentTabId: identity.parentTabId,
      parentSessionId: identity.parentSessionId,
      sessionId: identity.sessionId,
      leafId: identity.leafId,
      layoutId: identity.layoutId,
      projectPath: identity.projectPath ?? binding.projectPath,
      workspaceName: binding.workspaceName,
      cliTool: binding.cliTool,
      role: binding.role,
      status: bindingStatus(binding),
      progress: binding.progress,
    }];
  });

  const represented = new Set<string>();
  const hiddenLeafIds = new Set<string>();
  const hiddenTabIds = new Set<string>();
  const hiddenSessionIds = new Set<string>();
  const visibleLeafIds = new Set<string>();
  const visibleTabIds = new Set<string>();
  const visibleSessionIds = new Set<string>();
  for (const binding of bindings) {
    const identity = byBinding.get(binding.id);
    if (identity?.leafId) represented.add(identity.leafId);
    if (!identity) continue;
    const targetSets = isTopologyVisibleBinding(binding)
      ? { leaf: visibleLeafIds, tab: visibleTabIds, session: visibleSessionIds }
      : { leaf: hiddenLeafIds, tab: hiddenTabIds, session: hiddenSessionIds };
    if (identity.leafId) targetSets.leaf.add(identity.leafId);
    if (identity.tabId) targetSets.tab.add(identity.tabId);
    if (identity.sessionId) targetSets.session.add(identity.sessionId);
  }
  const terminalNodes = leaves
    .filter((item) => {
      if (represented.has(item.leaf.id) || !isTopologyVisibleTerminal(item)) return false;
      // A failed/completed/pending binding can still leave a live PTY leaf in
      // the pane tree. Do not let that historical leaf re-enter the topology as an
      // unbound terminal. A running binding wins if identities overlap.
      const blocked = hiddenLeafIds.has(item.leaf.id)
        || hiddenTabIds.has(item.tab.id)
        || Boolean(item.sessionId && hiddenSessionIds.has(item.sessionId));
      const visible = visibleLeafIds.has(item.leaf.id)
        || visibleTabIds.has(item.tab.id)
        || Boolean(item.sessionId && visibleSessionIds.has(item.sessionId));
      return !blocked || visible;
    })
    .map(({ paneId, tab, leaf, layoutId, sessionId }) => ({
      id: `leaf:${leaf.id}`,
      label: tab.title || "Terminal",
      kind: "terminal" as const,
      paneId,
      tabId: tab.id,
      parentTabId: tab.parentTabId,
      parentSessionId: undefined,
      sessionId,
      leafId: leaf.id,
      layoutId,
      projectPath: tab.projectPath,
      cliTool: tab.cliTool,
      status: terminalState(leaf, sessionId),
    }));
  return [...taskNodes, ...terminalNodes];
}

export function deriveParentEdges(nodes: TopologyNode[]): TopologyEdge[] {
  const ids = new Set(nodes.map((node) => node.id));
  const byTabId = new Map(nodes.flatMap((node) => node.tabId ? [[node.tabId, node.id] as const] : []));
  const bySessionId = new Map(nodes.flatMap((node) => node.sessionId ? [[node.sessionId, node.id] as const] : []));
  const leaders = nodes.filter((node) => node.role === "leader");
  return nodes.flatMap((node) => {
    const parentId = (node.parentId && ids.has(node.parentId)
      ? node.parentId
      : (node.parentTabId ? byTabId.get(node.parentTabId) : undefined)
        ?? (node.parentSessionId ? bySessionId.get(node.parentSessionId) : undefined)
        ?? (node.role === "worker" && leaders.length === 1 && leaders[0].id !== node.id
          ? leaders[0].id
          : undefined));
    return parentId && parentId !== node.id
      ? [{ id: `pipe:${parentId}->${node.id}`, sourceId: parentId, targetId: node.id, readOnly: true as const }]
      : [];
  });
}
