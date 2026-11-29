/**
 * MCP `list_panes` / `list_sessions` / `message_tab` 共用的面板快照（orchestrator-query-panes 回包）。
 *
 * # 为什么不能直接读 `tab.sessionId`
 *
 * 1. 终端运行时状态的唯一真相在 leaf 上（批5 绞杀第一段），`tab.sessionId` 只是
 *    `syncTabTerminalState` 物化出来的拷贝；
 * 2. 应用重启/水合时 `cleanRehydratedPanes` 把每个 leaf 的 `sessionId` 挪进
 *    `savedSessionId` 并清空 `sessionId`。当前布局由挂载的 TerminalView 接回；
 *    **非当前布局**的 leaf 若 savedSessionId 在 daemon 里仍活着，后台恢复
 *    （backgroundLayoutRestore）会主动跳过它——会话活着，但 `sessionId` 一直是
 *    null，直到用户切过去。旧实现于是把这些活会话一律报成 null。
 *
 * 本模块按 leaf 解析：有 `sessionId` 用它；否则 savedSessionId 在状态表里活着
 * 就报它并标 `sessionState: "detached"`；都没有才是 null，并给出 phase 说明原因。
 *
 * 另外原样回传 `savedSessionId` 与逐 leaf 的 `terminalLeaves`（含 cliTool）：前端状态表
 * 可能滞后，活性由后端按会话状态终判；分屏里 agent 与纯 shell 并存时，后端据
 * cliTool 只投 agent leaf（纯 shell 报 `"none"`，与 panesDebug 同口径）。
 */
import { activeTerminalLeaf, collectTerminalLeaves } from "@/lib/paneSessions";
import { collectPanels } from "@/lib/paneTree";
import { computeGlobalTabNumbers } from "@/lib/tabNumbering";
import { phaseOf } from "@/lib/terminalRuntimePhase";
import type { LayoutEntry, Tab, TerminalPaneLeaf } from "@/types";

/** 只需要 status 字段，便于测试注入。 */
export type SessionLiveness = ReadonlyMap<string, { status: string }>;

/** phaseOf 的阶段 + 「会话在后台活着但尚未 attach」。 */
export type PaneSessionState = ReturnType<typeof phaseOf> | "detached";

interface ResolvedLeafSession {
  sessionId: string | null;
  sessionState: PaneSessionState;
}

function isLive(liveness: SessionLiveness, sessionId: string | undefined): boolean {
  if (!sessionId) return false;
  const status = liveness.get(sessionId)?.status;
  return Boolean(status && status !== "exited");
}

function resolveLeafSession(leaf: TerminalPaneLeaf, liveness: SessionLiveness): ResolvedLeafSession {
  if (leaf.sessionId) return { sessionId: leaf.sessionId, sessionState: phaseOf(leaf) };
  if (isLive(liveness, leaf.savedSessionId)) {
    return { sessionId: leaf.savedSessionId ?? null, sessionState: "detached" };
  }
  return { sessionId: null, sessionState: phaseOf(leaf) };
}

function leafCliTool(item: { cliTool?: string; launchClaude?: boolean }): string {
  return item.cliTool ?? (item.launchClaude ? "claude" : "none");
}

function leafEntry(leaf: TerminalPaneLeaf) {
  return { sessionId: leaf.sessionId, savedSessionId: leaf.savedSessionId ?? null, cliTool: leafCliTool(leaf) };
}

function terminalTabFields(tab: Tab, liveness: SessionLiveness) {
  const leaf = activeTerminalLeaf(tab);
  if (!leaf) {
    // legacy 形态（无 terminalRootPane）：tab 字段即真相
    const detached = !tab.sessionId && isLive(liveness, tab.savedSessionId);
    const sessionId = tab.sessionId ?? (detached ? tab.savedSessionId ?? null : null);
    const sessionState: PaneSessionState = detached ? "detached" : phaseOf(tab);
    return {
      sessionId,
      sessionState,
      cliTool: tab.cliTool,
      savedSessionId: tab.savedSessionId ?? null,
      terminalSessionIds: sessionId ? [sessionId] : [],
      terminalLeaves: [
        { sessionId: tab.sessionId ?? null, savedSessionId: tab.savedSessionId ?? null, cliTool: leafCliTool(tab) },
      ],
    };
  }
  const active = resolveLeafSession(leaf, liveness);
  const leaves = collectTerminalLeaves(tab.terminalRootPane);
  const terminalSessionIds = leaves
    .map((item) => resolveLeafSession(item, liveness).sessionId)
    .filter((id): id is string => Boolean(id));
  return {
    sessionId: active.sessionId,
    sessionState: active.sessionState,
    cliTool: leaf.cliTool ?? tab.cliTool,
    launchId: leaf.launchId,
    savedSessionId: leaf.savedSessionId ?? null,
    terminalSessionIds,
    terminalLeaves: leaves.map(leafEntry),
  };
}

function tabEntry(tab: Tab, displayNumber: string | null, liveness: SessionLiveness) {
  const base = {
    id: tab.id,
    displayNumber,
    title: tab.title,
    contentType: tab.contentType,
    projectPath: tab.projectPath,
  };
  if (tab.contentType !== "terminal") return { ...base, sessionId: tab.sessionId };
  return { ...base, ...terminalTabFields(tab, liveness) };
}

export interface PanesQueryInput {
  layouts: LayoutEntry[];
  currentLayoutId: string;
  liveness: SessionLiveness;
}

/** 构造 orchestrator-query-panes 回包。`layouts` 须为 listLayouts() 投影（当前布局用活树）。 */
export function buildPanesQueryPayload({ layouts, currentLayoutId, liveness }: PanesQueryInput) {
  const layoutViews = layouts.map((layout) => {
    const tabNumbers = computeGlobalTabNumbers(layout.rootPane);
    const panes = collectPanels(layout.rootPane).map((panel) => ({
      paneId: panel.id,
      layoutId: layout.id,
      tabCount: panel.tabs.length,
      isActive: layout.id === currentLayoutId && panel.id === layout.activePaneId,
      tabs: panel.tabs.map((tab) => tabEntry(tab, tabNumbers.get(tab.id) ?? null, liveness)),
    }));
    return {
      id: layout.id,
      name: layout.name,
      isCurrent: layout.id === currentLayoutId,
      activePaneId: layout.activePaneId,
      panes,
      total: panes.length,
    };
  });
  const panes = layoutViews.find((layout) => layout.id === currentLayoutId)?.panes ?? [];
  return {
    panes,
    total: panes.length,
    layouts: layoutViews,
    currentLayoutId,
    layoutCount: layoutViews.length,
  };
}
