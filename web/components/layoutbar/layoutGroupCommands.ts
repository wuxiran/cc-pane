// 布局分组命令：从 store 取状态 → 调 layoutGroupModel / layoutStripReorder 纯函数 →
// 同时写回布局原始顺序（usePanesStore.setLayoutOrder）与分组（useLayoutGroupsStore）。
// 拖放（DndPaneProvider）与右键菜单共用这一层，保证两条路径结果一致。
import { useEffect, useRef } from "react";
import { generateId } from "@/lib/paneTree";
import { useLayoutGroupsStore, useLayoutUiStore, usePanesStore } from "@/stores";
import type { WorkspaceColor } from "@/types";
import { takeRestoredLayoutIds } from "@/stores/useLayoutGroupsStore";
import {
  assignNewLayouts,
  createGroupWith,
  dissolveGroup,
  leaveGroup,
  moveToGroup,
  pruneDeletedLayoutMembers,
  regroup,
  seedLayoutGroups,
  stripLayoutsOf,
  triageAutoJoinCandidates,
  updateGroup,
  type LayoutGroupChange,
  type LayoutGroupState,
} from "./layoutGroupModel";
import { applyLayoutStripDrop, type LayoutDropZone, type LayoutStripDragNode } from "./layoutStripReorder";
import { buildLayoutStripEntries, groupBoundaryHint } from "./layoutStripGroups";

export function readLayoutGroupState(): LayoutGroupState {
  return {
    layouts: usePanesStore.getState().layouts,
    pinnedIds: useLayoutUiStore.getState().pinnedLayoutIds,
    groups: useLayoutGroupsStore.getState().layoutGroups,
  };
}

/**
 * 等待自动入组的新布局：新建时还没绑定工作空间（编排器是「先建布局、再绑定」两步写入），
 * 绑定后尝试入组一次就移出。已入组、被用户手动挪动过、被删除的布局都不再是候选——
 * 否则用户第一次把自动入组的布局拖出组，下一轮同步又会把它拉回去。
 */
const pendingAutoJoin = new Set<string>();

/** 用户手动挪动 / 改组后，这些布局不再参与自动入组。 */
function forgetAutoJoin(ids: Iterable<string>): void {
  for (const id of ids) pendingAutoJoin.delete(id);
}

/** 写回原始顺序与分组：所有分组改动都走这里，保证原始顺序与显示顺序一致。 */
function apply(change: LayoutGroupChange | null): boolean {
  if (!change) return false;
  usePanesStore.getState().setLayoutOrder(change.order);
  useLayoutGroupsStore.getState().setLayoutGroups(change.groups);
  return true;
}

/** 用户的手动操作：涉及的布局退出自动入组候选。 */
function applyManual(change: LayoutGroupChange | null, layoutIds: Iterable<string>): boolean {
  forgetAutoJoin(layoutIds);
  return apply(change);
}

const newGroupId = () => generateId("layout-group");

function draggedLayoutIds(node: LayoutStripDragNode): string[] {
  if (node.kind === "layout") return [node.id];
  return useLayoutGroupsStore.getState().layoutGroups.find((group) => group.id === node.groupId)?.memberIds ?? [];
}

export function dropOnLayoutStrip(active: LayoutStripDragNode, over: LayoutStripDragNode, zone: LayoutDropZone): boolean {
  return applyManual(
    applyLayoutStripDrop({ ...readLayoutGroupState(), active, over, zone, newGroup: { id: newGroupId() } }),
    draggedLayoutIds(active),
  );
}

export function createLayoutGroupFor(layoutId: string): boolean {
  return applyManual(createGroupWith(readLayoutGroupState(), layoutId, { id: newGroupId() }), [layoutId]);
}

export function leaveLayoutGroup(layoutId: string): boolean {
  return applyManual(leaveGroup(readLayoutGroupState(), layoutId), [layoutId]);
}

export function moveLayoutToGroup(layoutId: string, groupId: string): boolean {
  return applyManual(moveToGroup(readLayoutGroupState(), layoutId, groupId), [layoutId]);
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

/**
 * 拖动中的落点提示目标。拖组头到另一组（组头或成员）上时，落点是整组之前 / 之后，
 * 提示画在那一组的边界上，而不是悬停的那张卡片上。
 */
export function layoutDropHintFor(
  active: LayoutStripDragNode,
  over: LayoutStripDragNode,
  overDndId: string,
  zone: LayoutDropZone,
): { overId: string; zone: LayoutDropZone } {
  if (active.kind !== "group" || zone === "merge") return { overId: overDndId, zone };
  const panes = usePanesStore.getState();
  const state = readLayoutGroupState();
  const entries = buildLayoutStripEntries(stripLayoutsOf({ layouts: panes.layouts, pinnedIds: state.pinnedIds }), {
    currentLayoutId: panes.currentLayoutId,
    groups: state.groups,
  });
  const overGroupId = over.kind === "group"
    ? over.groupId
    : entries.find((entry) => entry.type === "layout" && entry.layout.id === over.id && entry.group)?.group?.key;
  if (!overGroupId || overGroupId === active.groupId) return { overId: overDndId, zone };
  return groupBoundaryHint(entries, overGroupId, zone);
}

/**
 * 首次加载：按旧的工作空间自动分组播种（只做一次），并把旧折叠状态带过去；
 * 原始顺序一并改写成显示顺序。已有分组（例如播种标记丢了）时只补标记，绝不覆盖。
 */
export function seedLayoutGroupsOnce(): void {
  const ui = useLayoutUiStore.getState();
  const store = useLayoutGroupsStore.getState();
  if (store.layoutGroupsSeeded) return;
  if (store.layoutGroups.length > 0) {
    store.seedLayoutGroups(store.layoutGroups);
    return;
  }
  const panes = usePanesStore.getState();
  const seeded = seedLayoutGroups(
    { layouts: panes.layouts, pinnedIds: ui.pinnedLayoutIds },
    {
      currentLayoutId: panes.currentLayoutId,
      liveRootPane: panes.rootPane,
      collapsedKeys: ui.collapsedLayoutGroups,
      newId: newGroupId,
    },
  );
  const change = regroup({ ...readLayoutGroupState(), groups: [] }, seeded);
  if (change) usePanesStore.getState().setLayoutOrder(change.order);
  store.seedLayoutGroups(change?.groups ?? seeded);
}

/** 删除对账：成员里已不存在的布局移除，规则见 pruneDeletedLayoutMembers。 */
function pruneGroups(isDeleted: (layoutId: string) => boolean): void {
  const store = useLayoutGroupsStore.getState();
  const next = pruneDeletedLayoutMembers(store.layoutGroups, isDeleted);
  if (next) store.setLayoutGroups(next);
}

/** 新布局自动入组（只处理已能判定工作空间的候选），原始顺序一并改写。 */
function autoJoinPending(): void {
  const state = readLayoutGroupState();
  const { ready, dropped } = triageAutoJoinCandidates(state, pendingAutoJoin);
  // 尝试过一次（不论是否入组）或已不在条内的，都不再是候选；没绑定工作空间的继续等。
  forgetAutoJoin([...ready, ...dropped]);
  if (ready.length === 0) return;
  const next = assignNewLayouts(state.groups, state.layouts, ready);
  if (JSON.stringify(next) === JSON.stringify(state.groups)) return;
  apply(regroup(state, next));
}

/**
 * 布局生命周期 × 分组同步（MainViewSwitcher 常驻挂载，corner / topbar 两种模式都生效）：
 * - 首次播种；挂载时清掉指向已不存在布局的悬空成员（旧版删除布局不对账留下的）。
 * - 布局消失（删除、快照恢复换掉）→ 删除对账。
 * - 新出现的布局（快照恢复带来的除外）→ 自动入组候选，绑定工作空间后入组一次。
 */
export function useLayoutGroupSync(): void {
  const knownIds = useRef<Set<string> | null>(null);
  const layouts = usePanesStore((s) => s.layouts);

  useEffect(() => {
    const ids = new Set(layouts.map((layout) => layout.id));
    const previous = knownIds.current;
    knownIds.current = ids;
    const restored = takeRestoredLayoutIds();
    if (!previous) {
      pruneGroups((id) => !ids.has(id));
      seedLayoutGroupsOnce();
      return;
    }
    const removed = [...previous].filter((id) => !ids.has(id));
    if (removed.length > 0) {
      const gone = new Set(removed);
      forgetAutoJoin(gone);
      pruneGroups((id) => gone.has(id));
    }
    for (const id of ids) {
      if (!previous.has(id) && !restored.has(id)) pendingAutoJoin.add(id);
    }
    if (pendingAutoJoin.size > 0) autoJoinPending();
  }, [layouts]);
}
