// 布局分组命令：从 store 取状态 → 调 layoutGroupModel / layoutStripReorder 纯函数 →
// 同时写回布局原始顺序（usePanesStore.setLayoutOrder）与分组（useLayoutUiStore）。
// 拖放（DndPaneProvider）与右键菜单共用这一层，保证两条路径结果一致。
import { useEffect, useRef } from "react";
import { generateId } from "@/lib/paneTree";
import { useLayoutGroupsStore, useLayoutUiStore, usePanesStore } from "@/stores";
import type { WorkspaceColor } from "@/types";
import {
  assignNewLayouts,
  createGroupWith,
  dissolveGroup,
  leaveGroup,
  moveToGroup,
  seedLayoutGroups,
  stripIdsOf,
  updateGroup,
  type LayoutGroupChange,
  type LayoutGroupState,
} from "./layoutGroupModel";
import { applyLayoutStripDrop, type LayoutDropZone, type LayoutStripDragNode } from "./layoutStripReorder";

export function readLayoutGroupState(): LayoutGroupState {
  return {
    layouts: usePanesStore.getState().layouts,
    pinnedIds: useLayoutUiStore.getState().pinnedLayoutIds,
    groups: useLayoutGroupsStore.getState().layoutGroups,
  };
}

function apply(change: LayoutGroupChange | null): boolean {
  if (!change) return false;
  usePanesStore.getState().setLayoutOrder(change.order);
  useLayoutGroupsStore.getState().setLayoutGroups(change.groups);
  return true;
}

const newGroupId = () => generateId("layout-group");

export function dropOnLayoutStrip(active: LayoutStripDragNode, over: LayoutStripDragNode, zone: LayoutDropZone): boolean {
  return apply(applyLayoutStripDrop({ ...readLayoutGroupState(), active, over, zone, newGroup: { id: newGroupId() } }));
}

export function createLayoutGroupFor(layoutId: string): boolean {
  return apply(createGroupWith(readLayoutGroupState(), layoutId, { id: newGroupId() }));
}

export function leaveLayoutGroup(layoutId: string): boolean {
  return apply(leaveGroup(readLayoutGroupState(), layoutId));
}

export function moveLayoutToGroup(layoutId: string, groupId: string): boolean {
  return apply(moveToGroup(readLayoutGroupState(), layoutId, groupId));
}

export function dissolveLayoutGroup(groupId: string): boolean {
  return apply(dissolveGroup(readLayoutGroupState(), groupId));
}

export function renameLayoutGroup(groupId: string, name: string): void {
  const store = useLayoutGroupsStore.getState();
  store.setLayoutGroups(updateGroup(store.layoutGroups, groupId, { name: name.trim() || undefined }));
}

export function recolorLayoutGroup(groupId: string, color: WorkspaceColor): void {
  const store = useLayoutGroupsStore.getState();
  store.setLayoutGroups(updateGroup(store.layoutGroups, groupId, { color }));
}

/** 首次加载：按旧的工作空间自动分组播种（只做一次），并把旧折叠状态带过去。 */
export function seedLayoutGroupsOnce(): void {
  const ui = useLayoutUiStore.getState();
  const store = useLayoutGroupsStore.getState();
  if (store.layoutGroupsSeeded) return;
  const panes = usePanesStore.getState();
  store.seedLayoutGroups(seedLayoutGroups(
    { layouts: panes.layouts, pinnedIds: ui.pinnedLayoutIds },
    {
      currentLayoutId: panes.currentLayoutId,
      liveRootPane: panes.rootPane,
      collapsedKeys: ui.collapsedLayoutGroups,
      newId: newGroupId,
    },
  ));
}

/**
 * 布局条挂载期间的分组同步：首次播种；之后新出现的布局若绑定的工作空间已有对应分组
 * （来源工作空间相同，或组内成员全绑定该工作空间）就自动入组，否则保持未分组。
 */
export function useLayoutGroupSync(): void {
  const knownIds = useRef<Set<string> | null>(null);
  // 上一轮刚出现的布局再看一轮：编排器是「先建布局、再绑定工作空间」两步写入。
  const lastFresh = useRef<string[]>([]);
  const layouts = usePanesStore((s) => s.layouts);

  useEffect(() => {
    seedLayoutGroupsOnce();
  }, []);

  useEffect(() => {
    const ids = new Set(layouts.map((layout) => layout.id));
    const previous = knownIds.current;
    knownIds.current = ids;
    if (!previous) return;
    const ui = useLayoutUiStore.getState();
    const store = useLayoutGroupsStore.getState();
    const stripIds = stripIdsOf({ layouts, pinnedIds: ui.pinnedLayoutIds });
    const fresh = stripIds.filter((id) => !previous.has(id));
    const candidates = [...new Set([...lastFresh.current, ...fresh])].filter((id) => stripIds.includes(id));
    lastFresh.current = fresh;
    if (candidates.length === 0) return;
    const next = assignNewLayouts(store.layoutGroups, layouts, candidates);
    if (JSON.stringify(next) !== JSON.stringify(store.layoutGroups)) store.setLayoutGroups(next);
  }, [layouts]);
}
