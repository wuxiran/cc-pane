// 布局条的分组展示（Chrome 标签组式，手动分组）：纯函数，不碰 store。
//
// - 分组来自存储（useLayoutGroupsStore.layoutGroups，模型见 layoutGroupModel）。
// - 组成员在条内连续排列，整组落在第一个成员原本的位置上，组头放在最前。
// - 折叠的组只剩组头；当前布局若在折叠组里，仍紧跟组头完整显示，避免「看不到自己在哪」。
import type { LayoutEntry } from "@/types";
import { contiguousOrder, resolveLayoutGroups, type LayoutGroup } from "./layoutGroupModel";
import { layoutGroupDndId } from "./layoutStripReorder";

export { layoutGroupKey } from "./layoutGroupModel";

export interface LayoutStripGroup {
  /** 分组 id */
  key: string;
  meta: LayoutGroup;
  members: LayoutEntry[];
  collapsed: boolean;
}

export type LayoutStripEntry =
  | { type: "group"; group: LayoutStripGroup }
  | { type: "layout"; layout: LayoutEntry; group: LayoutStripGroup | null };

/** layouts 须是条内布局（已去掉星标、固定），按原始顺序。 */
export function buildLayoutStripEntries(
  layouts: readonly LayoutEntry[],
  options: { currentLayoutId: string; groups: readonly LayoutGroup[] },
): LayoutStripEntry[] {
  const byId = new Map(layouts.map((layout) => [layout.id, layout]));
  const groups = resolveLayoutGroups(options.groups, layouts.map((layout) => layout.id));
  const order = contiguousOrder(layouts.map((layout) => layout.id), groups);
  // 一遍建好 layoutId → 组；成员按显示顺序一遍填入（resolveLayoutGroups 已保证每个布局只归一组）。
  const groupOf = new Map<string, LayoutStripGroup>();
  for (const meta of groups) {
    const group: LayoutStripGroup = { key: meta.id, meta, members: [], collapsed: meta.collapsed };
    for (const id of meta.memberIds) groupOf.set(id, group);
  }
  for (const id of order) groupOf.get(id)?.members.push(byId.get(id)!);

  const emitted = new Set<string>();
  const entries: LayoutStripEntry[] = [];
  for (const id of order) {
    const layout = byId.get(id)!;
    const group = groupOf.get(id) ?? null;
    if (!group) {
      entries.push({ type: "layout", layout, group: null });
      continue;
    }
    if (emitted.has(group.key)) continue;
    emitted.add(group.key);
    entries.push({ type: "group", group });
    for (const member of group.members) {
      if (group.collapsed && member.id !== options.currentLayoutId) continue;
      entries.push({ type: "layout", layout: member, group });
    }
  }
  return entries;
}

/**
 * 整组边界上的落点提示（拖组头到别的组上时，落点是整组之前 / 之后）：
 * 之前 → 画在组头左侧；之后 → 画在该组最后一张可见卡片右侧（折叠且无可见成员时画在组头右侧）。
 */
export function groupBoundaryHint(
  entries: readonly LayoutStripEntry[],
  groupId: string,
  zone: "before" | "after",
): { overId: string; zone: "before" | "after" } {
  if (zone === "after") {
    for (let index = entries.length - 1; index >= 0; index -= 1) {
      const entry = entries[index];
      if (entry.type === "layout" && entry.group?.key === groupId) return { overId: entry.layout.id, zone };
    }
  }
  return { overId: layoutGroupDndId(groupId), zone };
}

export interface LayoutMenuSection {
  /** 分组 id；"pinned" = 已固定段；null = 未分组段 */
  key: string | null;
  group: LayoutGroup | null;
  pinned?: boolean;
  members: LayoutEntry[];
}

/**
 * 「全部布局」下拉用（layouts 为条内 + 固定布局，实际顺序）：
 * - 固定的布局单独成「已固定」段放最前，不出现在所属分组里（与布局条一致：固定的不在组内显示）。
 * - 分组段按各组第一个成员在实际顺序里的位置排列，整组拖动后下拉随之变化。
 * - 未分组的放最后。
 */
export function groupLayoutsForMenu(
  layouts: readonly LayoutEntry[],
  groups: readonly LayoutGroup[],
  pinnedIds: readonly string[],
): LayoutMenuSection[] {
  const pinnedSet = new Set(pinnedIds);
  const pinned = layouts.filter((layout) => pinnedSet.has(layout.id));
  const strip = layouts.filter((layout) => !pinnedSet.has(layout.id));
  const position = new Map(strip.map((layout, index) => [layout.id, index]));
  const byId = new Map(strip.map((layout) => [layout.id, layout]));
  const resolved = resolveLayoutGroups(groups, strip.map((layout) => layout.id));
  const sections: LayoutMenuSection[] = resolved
    .map((group) => ({ key: group.id, group, members: group.memberIds.map((id) => byId.get(id)!) }))
    .sort((a, b) => position.get(a.members[0].id)! - position.get(b.members[0].id)!);
  const claimed = new Set(resolved.flatMap((group) => group.memberIds));
  const loose = strip.filter((layout) => !claimed.has(layout.id));
  if (loose.length) sections.push({ key: null, group: null, members: loose });
  return pinned.length ? [{ key: "pinned", group: null, pinned: true, members: pinned }, ...sections] : sections;
}
