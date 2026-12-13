// 布局条的手动分组（Chrome 标签组式）：数据模型与纯函数，不碰 store。
//
// - 分组是存储状态（useLayoutGroupsStore.layoutGroups），不再按工作空间实时推导；
//   顺序仍以 usePanesStore.layouts 的原始顺序为准。
// - 组成员在条内连续：显示时整组落在第一个成员处（contiguousOrder），
//   每次分组/拖拽操作都把原始顺序一并改写成显示顺序，保证二者一致。
// - 星标、固定布局不在条内，永不入组；它们在原始数组里的槽位保持不动。
// - 成员离开后只剩 1 个的组自动解散；「新建分组」显式建出的单成员组保留（同 Chrome）。
// - 迁移：首次加载没有存储的分组时，按旧规则（同一工作空间 ≥2 个布局）播种，
//   组记下来源 workspaceName，名称/颜色未改时沿用工作空间别名与颜色。
import type { LayoutEntry, LayoutGroup, PaneNode, WorkspaceColor } from "@/types";

export type { LayoutGroup };
import { getLayoutWorkspaceBinding } from "@/utils/layoutWorkspace";

/** 新建分组时轮换的颜色（跳过已被现有分组占用的）。 */
export const LAYOUT_GROUP_COLORS: readonly WorkspaceColor[] = [
  "blue", "green", "amber", "purple", "pink", "cyan", "red", "gray",
];

export type StripLayout = Pick<LayoutEntry, "id" | "kind" | "workspaceName"> & { rootPane?: PaneNode };

/** 布局条与分组操作的输入：原始布局 + 条外布局（固定） + 存储的分组。 */
export interface LayoutGroupState {
  /** store 原始顺序的全部布局（含星标、固定）。 */
  layouts: readonly StripLayout[];
  pinnedIds: readonly string[];
  groups: readonly LayoutGroup[];
}

/** 操作结果：新的原始顺序（全部布局 id）与新的分组列表。 */
export interface LayoutGroupChange {
  order: string[];
  groups: LayoutGroup[];
}

export function layoutGroupKey(layout: StripLayout, rootPane?: PaneNode): string | null {
  if (layout.kind === "starred") return null;
  const tree = rootPane ?? layout.rootPane;
  if (!tree) return layout.workspaceName?.trim() || null;
  return getLayoutWorkspaceBinding({ workspaceName: layout.workspaceName, rootPane: tree })?.workspaceName ?? null;
}

export function isStripLayout(layout: Pick<LayoutEntry, "id" | "kind">, pinnedIds: readonly string[]): boolean {
  return layout.kind !== "starred" && !pinnedIds.includes(layout.id);
}

export function stripIdsOf(state: Pick<LayoutGroupState, "layouts" | "pinnedIds">): string[] {
  return stripLayoutsOf(state).map((layout) => layout.id);
}

/** 条内布局（去掉星标、固定），原始顺序。 */
export function stripLayoutsOf<T extends StripLayout>(state: { layouts: readonly T[]; pinnedIds: readonly string[] }): T[] {
  return state.layouts.filter((layout) => isStripLayout(layout, state.pinnedIds));
}

/**
 * 读时规范化：成员只保留在条内的、每个布局只归第一个组；成员按条内顺序排列；空组丢弃。
 * 不改存储（固定一个成员后取消固定，它还回原组）。
 */
export function resolveLayoutGroups(groups: readonly LayoutGroup[], stripIds: readonly string[]): LayoutGroup[] {
  const position = new Map(stripIds.map((id, index) => [id, index]));
  const claimed = new Set<string>();
  const resolved: LayoutGroup[] = [];
  for (const group of groups) {
    // 存储在持久化 merge 里已校验过；这里再兜一层，坏条目跳过而不是让整条布局条崩掉。
    if (!group || typeof group.id !== "string" || !Array.isArray(group.memberIds)) continue;
    const memberIds = group.memberIds
      .filter((id) => typeof id === "string" && position.has(id) && !claimed.has(id))
      .sort((a, b) => position.get(a)! - position.get(b)!);
    memberIds.forEach((id) => claimed.add(id));
    if (memberIds.length > 0) resolved.push({ ...group, memberIds });
  }
  return resolved;
}

/** 条内 id 的显示顺序：每组成员连续排在该组第一个成员原本的位置。O(n + Σ成员)。 */
export function contiguousOrder(stripIds: readonly string[], groups: readonly LayoutGroup[]): string[] {
  const groupOf = new Map<string, LayoutGroup>();
  for (const group of groups) for (const id of group.memberIds) if (!groupOf.has(id)) groupOf.set(id, group);
  // 每组在条内出现的成员（按条内顺序，去重）
  const membersOf = new Map<LayoutGroup, string[]>();
  const seen = new Set<string>();
  for (const id of stripIds) {
    const group = groupOf.get(id);
    if (!group || seen.has(id)) continue;
    seen.add(id);
    const members = membersOf.get(group);
    if (members) members.push(id);
    else membersOf.set(group, [id]);
  }
  const emitted = new Set<string>();
  const result: string[] = [];
  for (const id of stripIds) {
    if (emitted.has(id)) continue;
    const group = groupOf.get(id);
    for (const member of group ? membersOf.get(group)! : [id]) {
      if (emitted.has(member)) continue;
      emitted.add(member);
      result.push(member);
    }
  }
  return result;
}

/** 条内新顺序填回条内布局原本占的槽位；星标 / 固定布局原地不动。 */
export function fillStripSlots(state: Pick<LayoutGroupState, "layouts" | "pinnedIds">, nextStrip: readonly string[]): string[] {
  let cursor = 0;
  return state.layouts.map((layout) => isStripLayout(layout, state.pinnedIds) ? nextStrip[cursor++] : layout.id);
}

/** 迁移播种：同一工作空间 ≥2 个条内布局成组；旧的按工作空间名折叠状态带过来。 */
export function seedLayoutGroups(
  state: Pick<LayoutGroupState, "layouts" | "pinnedIds">,
  options: { currentLayoutId: string; liveRootPane?: PaneNode; collapsedKeys: readonly string[]; newId: (index: number) => string },
): LayoutGroup[] {
  const members = new Map<string, string[]>();
  for (const layout of state.layouts) {
    if (!isStripLayout(layout, state.pinnedIds)) continue;
    const key = layoutGroupKey(layout, layout.id === options.currentLayoutId ? options.liveRootPane : undefined);
    if (key) members.set(key, [...(members.get(key) ?? []), layout.id]);
  }
  return [...members.entries()]
    .filter(([, ids]) => ids.length >= 2)
    .map(([key, ids], index) => ({
      id: options.newId(index),
      collapsed: options.collapsedKeys.includes(key),
      memberIds: ids,
      workspaceName: key,
    }));
}

/** 下一个未被占用的分组颜色（全占满时按数量轮换）。 */
export function nextLayoutGroupColor(groups: readonly LayoutGroup[]): WorkspaceColor {
  const used = new Set(groups.map((group) => group.color).filter(Boolean));
  return LAYOUT_GROUP_COLORS.find((color) => !used.has(color))
    ?? LAYOUT_GROUP_COLORS[groups.length % LAYOUT_GROUP_COLORS.length];
}

// ---- 组合操作的内部工具 -------------------------------------------------------

export interface WorkingState {
  base: Pick<LayoutGroupState, "layouts" | "pinnedIds">;
  /** 条内 id，显示顺序 */
  order: string[];
  groups: LayoutGroup[];
}

export function openWorking(state: LayoutGroupState): WorkingState {
  const stripIds = stripIdsOf(state);
  const groups = resolveLayoutGroups(state.groups, stripIds);
  return { base: state, order: contiguousOrder(stripIds, groups), groups };
}

export function groupOfId(work: WorkingState, layoutId: string): LayoutGroup | null {
  return work.groups.find((group) => group.memberIds.includes(layoutId)) ?? null;
}

/** 组成员按当前显示顺序。 */
export function membersInOrder(work: WorkingState, group: LayoutGroup): string[] {
  const members = new Set(group.memberIds);
  return work.order.filter((id) => members.has(id));
}

/** 把布局移出所在组；组只剩 1 个成员时解散（原本就只有 1 个的显式单成员组随之消失）。 */
export function detachMember(work: WorkingState, layoutId: string): void {
  work.groups = work.groups.flatMap((group) => {
    if (!group.memberIds.includes(layoutId)) return [group];
    const memberIds = group.memberIds.filter((id) => id !== layoutId);
    return memberIds.length >= 2 ? [{ ...group, memberIds }] : [];
  });
}

export function addMember(work: WorkingState, groupId: string, layoutId: string): void {
  work.groups = work.groups.map((group) => group.id === groupId && !group.memberIds.includes(layoutId)
    ? { ...group, memberIds: [...group.memberIds, layoutId] }
    : group);
}

export type Anchor = { before: string } | { after: string } | { end: true };

/** 把 moving（按给定顺序）从显示序列里摘出，插到 anchor 处。anchor 引用的 id 不能在 moving 里。 */
export function placeIds(work: WorkingState, moving: readonly string[], anchor: Anchor): void {
  const rest = work.order.filter((id) => !moving.includes(id));
  let index = rest.length;
  if ("before" in anchor) index = rest.indexOf(anchor.before);
  else if ("after" in anchor) index = rest.indexOf(anchor.after) + 1;
  if (index < 0) index = rest.length;
  rest.splice(index, 0, ...moving);
  work.order = rest;
}

/** 收尾：重新整理连续性，填回原始槽位；与输入完全一致时返回 null。 */
export function commitWorking(work: WorkingState, original: LayoutGroupState): LayoutGroupChange | null {
  const order = fillStripSlots(work.base, contiguousOrder(work.order, work.groups));
  const sameOrder = order.every((id, index) => id === original.layouts[index].id);
  const before = JSON.stringify(resolveLayoutGroups(original.groups, stripIdsOf(original)));
  const after = JSON.stringify(resolveLayoutGroups(work.groups, stripIdsOf(work.base)));
  if (sameOrder && before === after) return null;
  return { order, groups: mergeUnresolved(original.groups, work.groups, original) };
}

/**
 * 写回存储时保留读时规范化丢掉的成员（被固定的成员），免得一次拖拽就把它们踢出组；
 * 成员全被固定的组原样保留。已删除的布局顺手清掉；被解散的组不复活。
 */
function mergeUnresolved(original: readonly LayoutGroup[], next: LayoutGroup[], state: LayoutGroupState): LayoutGroup[] {
  const inStrip = new Set(stripIdsOf(state));
  const exists = new Set(state.layouts.map((layout) => layout.id));
  const merged = next.map((group) => {
    const source = original.find((item) => item.id === group.id);
    if (!source) return group;
    const parked = source.memberIds.filter((id) => exists.has(id) && !inStrip.has(id) && !group.memberIds.includes(id));
    return parked.length ? { ...group, memberIds: [...group.memberIds, ...parked] } : group;
  });
  const parkedOnly = original
    .filter((group) => !group.memberIds.some((id) => inStrip.has(id)) && group.memberIds.some((id) => exists.has(id)))
    .filter((group) => !merged.some((item) => item.id === group.id))
    .map((group) => ({ ...group, memberIds: group.memberIds.filter((id) => exists.has(id)) }));
  return [...merged, ...parkedOnly];
}

// ---- 菜单操作 ------------------------------------------------------------------

/** 「新建分组」：布局离开原组，自成一个新组（停在原组之后，避免把原组拆开）。 */
export function createGroupWith(
  state: LayoutGroupState,
  layoutId: string,
  newGroup: Pick<LayoutGroup, "id"> & Partial<LayoutGroup>,
): LayoutGroupChange | null {
  const work = openWorking(state);
  if (!work.order.includes(layoutId)) return null;
  const previous = groupOfId(work, layoutId);
  if (previous) {
    const last = membersInOrder(work, previous).filter((id) => id !== layoutId).pop();
    detachMember(work, layoutId);
    if (last) placeIds(work, [layoutId], { after: last });
  }
  work.groups.push({
    collapsed: false,
    ...newGroup,
    color: newGroup.color ?? nextLayoutGroupColor(work.groups),
    memberIds: [layoutId],
  });
  return commitWorking(work, state);
}

/** 「移出分组」：落到原组之后，成为未分组。 */
export function leaveGroup(state: LayoutGroupState, layoutId: string): LayoutGroupChange | null {
  const work = openWorking(state);
  const group = groupOfId(work, layoutId);
  if (!group) return null;
  const last = membersInOrder(work, group).filter((id) => id !== layoutId).pop();
  detachMember(work, layoutId);
  if (last) placeIds(work, [layoutId], { after: last });
  return commitWorking(work, state);
}

/** 「移到分组 ▸」：加入目标组，排到组尾。 */
export function moveToGroup(state: LayoutGroupState, layoutId: string, groupId: string): LayoutGroupChange | null {
  const work = openWorking(state);
  const target = work.groups.find((group) => group.id === groupId);
  if (!target || !work.order.includes(layoutId) || target.memberIds.includes(layoutId)) return null;
  const last = membersInOrder(work, target).pop()!;
  detachMember(work, layoutId);
  addMember(work, groupId, layoutId);
  placeIds(work, [layoutId], { after: last });
  return commitWorking(work, state);
}

/** 「解散分组」：成员按当前显示位置原地留下，成为未分组。 */
export function dissolveGroup(state: LayoutGroupState, groupId: string): LayoutGroupChange | null {
  const work = openWorking(state);
  if (!work.groups.some((group) => group.id === groupId)) {
    return state.groups.some((group) => group.id === groupId)
      ? { order: state.layouts.map((layout) => layout.id), groups: state.groups.filter((group) => group.id !== groupId) }
      : null;
  }
  work.groups = work.groups.filter((group) => group.id !== groupId);
  const change = commitWorking(work, state);
  return change && { ...change, groups: change.groups.filter((group) => group.id !== groupId) };
}

export function updateGroup(
  groups: readonly LayoutGroup[],
  groupId: string,
  patch: Partial<Pick<LayoutGroup, "name" | "color" | "collapsed">>,
): LayoutGroup[] {
  return groups.map((group) => group.id === groupId ? { ...group, ...patch } : group);
}

/**
 * 新建布局归组：布局已绑定工作空间 W 时，加入「来源工作空间是 W」的组；
 * 没有的话加入「全部成员都绑定 W」的组。都没有就保持未分组。
 * 只考虑仍有成员存在的组：成员全被删掉的组不会被新布局「复活」。
 */
export function assignNewLayouts(
  groups: readonly LayoutGroup[],
  layouts: readonly StripLayout[],
  newIds: readonly string[],
): LayoutGroup[] {
  let next = [...groups];
  const byId = new Map(layouts.map((layout) => [layout.id, layout]));
  const alive = (group: LayoutGroup) => group.memberIds.some((member) => byId.has(member));
  for (const id of newIds) {
    const layout = byId.get(id);
    const key = layout ? layoutGroupKey(layout) : null;
    if (!layout || !key || next.some((group) => group.memberIds.includes(id))) continue;
    const target = next.find((group) => group.workspaceName === key && alive(group))
      ?? next.find((group) => {
        const members = group.memberIds.map((member) => byId.get(member)).filter(Boolean) as StripLayout[];
        return members.length > 0 && members.every((member) => layoutGroupKey(member) === key);
      });
    if (target) next = next.map((group) => group === target ? { ...group, memberIds: [...group.memberIds, id] } : group);
  }
  return next;
}

/**
 * 自动入组候选分拣：ready = 已能判定工作空间、可以尝试入组一次；
 * dropped = 已不在条内（被删除、星标、固定），不再是候选；其余仍在等工作空间绑定。
 */
export function triageAutoJoinCandidates(
  state: Pick<LayoutGroupState, "layouts" | "pinnedIds">,
  candidates: Iterable<string>,
): { ready: string[]; dropped: string[] } {
  const byId = new Map(state.layouts.map((layout) => [layout.id, layout] as const));
  const ready: string[] = [];
  const dropped: string[] = [];
  for (const id of candidates) {
    const layout = byId.get(id);
    if (!layout || !isStripLayout(layout, state.pinnedIds)) dropped.push(id);
    else if (layoutGroupKey(layout)) ready.push(id);
  }
  return { ready, dropped };
}

/**
 * 删除对账（布局被删除 / 快照恢复后不复存在）。规则：
 * - 只把「已不存在于 layouts」的成员当删除；固定、星标的布局仍存在，成员身份保留。
 * - 因删除而只剩 ≤1 个成员的组解散（与「离组后剩 1 个自动解散」一致）。
 * - 没受删除影响的组原样保留，包括用户「新建分组」显式建出的单成员组。
 * - 没有成员的组一律删除。
 * 无变化时返回 null。
 */
export function pruneDeletedLayoutMembers(
  groups: readonly LayoutGroup[],
  isDeleted: (layoutId: string) => boolean,
): LayoutGroup[] | null {
  let changed = false;
  const next = groups.flatMap((group) => {
    const memberIds = group.memberIds.filter((id) => !isDeleted(id));
    const lost = memberIds.length !== group.memberIds.length;
    if (lost) changed = true;
    if (memberIds.length === 0 || (lost && memberIds.length < 2)) {
      changed = true;
      return [];
    }
    return [lost ? { ...group, memberIds } : group];
  });
  return changed ? next : null;
}

/** 用新的分组列表（如自动入组的结果）重排：原始顺序一并改写成显示顺序。 */
export function regroup(state: LayoutGroupState, groups: readonly LayoutGroup[]): LayoutGroupChange | null {
  const work = openWorking(state);
  work.groups = resolveLayoutGroups(groups, work.order);
  return commitWorking(work, state);
}
