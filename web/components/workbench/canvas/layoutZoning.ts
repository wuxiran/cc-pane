/**
 * 按布局分区（工具条开关）：一张卡归到它的会话标签所在的布局（认法见 lib/workbench/taskTabs）。
 * 没有标签的卡归到绑定它工作空间的布局——双击它续接时就会打开在那里；再没有就进「不在布局里」。
 */
import { useSyncExternalStore } from "react";
import i18n from "@/i18n";
import { findThreadTab, indexTerminalTabs, type LayoutSource, type TerminalTabIndex } from "@/lib/workbench/taskTabs";
import { setZoneResolver, type ZoneRef } from "@/lib/workbench/zoning";
import { usePanesStore } from "@/stores/usePanesStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import type { Workspace } from "@/types/workspace";
import type { TaskThread } from "@/types/workbench";
import { findLayoutForWorkspace } from "@/utils/layoutWorkspace";
import { getCanvasBook, subscribeCanvasBook } from "./canvasStore";

export interface LayoutRef {
  id: string;
  name: string;
}

function samePath(a: string, b: string): boolean {
  return a.replace(/[\\/]+$/, "") === b.replace(/[\\/]+$/, "");
}

/**
 * 卡片所属工作空间。任务没记工作空间时（比如从项目而不是工作空间启动的），
 * 按项目路径反查：恰好一个工作空间登记了这个项目才认，认不出返回 null。
 */
export function workspaceOfThread(thread: TaskThread, workspaces: Workspace[] = useWorkspacesStore.getState().workspaces): string | null {
  const recorded = thread.project.workspace?.trim();
  if (recorded) return recorded;
  const path = thread.project.path;
  if (!path) return null;
  const owners = workspaces.filter((ws) => ws.projects.some((project) => !project.archivedAt && samePath(project.path, path)));
  return owners.length === 1 ? owners[0].name : null;
}

/** 这张卡的会话标签在哪个布局；没有标签就是绑定它工作空间的布局；都没有返回 null。 */
export function layoutOfThread(thread: TaskThread, state: LayoutSource, index: TerminalTabIndex = indexTerminalTabs(state)): LayoutRef | null {
  const tab = findThreadTab(thread, index);
  if (tab) return { id: tab.layoutId, name: tab.layoutName };
  const workspace = workspaceOfThread(thread);
  if (!workspace) return null;
  const bound = findLayoutForWorkspace(state.layouts, workspace);
  return bound ? { id: bound.id, name: bound.name } : null;
}

export const NO_LAYOUT_ZONE_KEY = "layout:none";

// 窗格数据没变就复用同一份索引：分区在一次渲染里会被问很多遍。
let cached: { layouts: unknown; rootPane: unknown; currentLayoutId: string; index: TerminalTabIndex } | null = null;

function currentIndex(state: LayoutSource): TerminalTabIndex {
  if (cached && cached.layouts === state.layouts && cached.rootPane === state.rootPane && cached.currentLayoutId === state.currentLayoutId) {
    return cached.index;
  }
  const index = indexTerminalTabs(state);
  cached = { layouts: state.layouts, rootPane: state.rootPane, currentLayoutId: state.currentLayoutId, index };
  return index;
}

export function layoutZoneOf(thread: TaskThread, state: LayoutSource = usePanesStore.getState()): ZoneRef {
  const layout = layoutOfThread(thread, state, currentIndex(state));
  return layout
    ? { key: `layout:${layout.id}`, label: layout.name, kind: "layout" }
    : { key: NO_LAYOUT_ZONE_KEY, label: i18n.t("workbench:zoneNoLayout"), kind: "none" };
}

/** 按工作空间分区：任务没记工作空间但能按路径认出来时，和同工作空间的卡归到一起（否则按项目目录名单独成区）。 */
export function workspaceZoneFallback(thread: TaskThread): ZoneRef | null {
  if (thread.project.workspace?.trim()) return null;
  const workspace = workspaceOfThread(thread);
  return workspace ? { key: `ws:${workspace}`, label: workspace, kind: "workspace" } : null;
}

setZoneResolver((thread) => (getCanvasBook().zoneBy === "layout" ? layoutZoneOf(thread) : workspaceZoneFallback(thread)));

function subscribeZoning(listener: () => void): () => void {
  const offBook = subscribeCanvasBook(listener);
  const offPanes = usePanesStore.subscribe(listener);
  const offWorkspaces = useWorkspacesStore.subscribe(listener);
  return () => {
    offBook();
    offPanes();
    offWorkspaces();
  };
}

/**
 * 分区依据的变化信号：按工作空间时工作空间列表一变（加载完、增删项目）就变；按布局时窗格一变（标签挪布局、开关标签）就变，
 * 让画布重算区域、让自动整理重排。返回值只拿来当依赖。
 */
export function useZoningVersion(): string {
  return useSyncExternalStore(subscribeZoning, zoningSnapshot, zoningSnapshot);
}

function zoningSnapshot(): string {
  if (getCanvasBook().zoneBy !== "layout") return `workspace#${workspacesVersion()}`;
  const state = usePanesStore.getState();
  currentIndex(state);
  return `layout#${layoutVersion(state)}`;
}

let versionSeq = 0;
let versionOf: { index: TerminalTabIndex; seq: number } | null = null;

/** 索引对象换了（窗格数据变了）就换一个号。 */
function layoutVersion(state: LayoutSource): number {
  const index = currentIndex(state);
  if (!versionOf || versionOf.index !== index) {
    versionSeq += 1;
    versionOf = { index, seq: versionSeq };
  }
  return versionOf.seq;
}

let workspacesSeq = 0;
let workspacesSeen: Workspace[] | null = null;

/** 工作空间列表换了就换一个号：没记工作空间的卡要靠它按路径归区。 */
function workspacesVersion(): number {
  const list = useWorkspacesStore.getState().workspaces;
  if (list !== workspacesSeen) {
    workspacesSeq += 1;
    workspacesSeen = list;
  }
  return workspacesSeq;
}
