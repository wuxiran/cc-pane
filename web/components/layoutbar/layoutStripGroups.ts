// 布局条的分组展示（Chrome 标签组式，手动分组）：纯函数，不碰 store。
//
// - 分组来自存储（useLayoutGroupsStore.layoutGroups，模型见 layoutGroupModel）。
// - 组成员在条内连续排列，整组落在第一个成员原本的位置上，组头放在最前。
// - 折叠的组只剩组头；当前布局若在折叠组里，仍紧跟组头完整显示，避免「看不到自己在哪」。
import type { LayoutEntry } from "@/types";
import { contiguousOrder, resolveLayoutGroups, type LayoutGroup } from "./layoutGroupModel";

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
  const stripGroups = new Map<string, LayoutStripGroup>();
  const groupOf = new Map<string, LayoutStripGroup>();
  for (const meta of groups) {
    const group: LayoutStripGroup = {
      key: meta.id,
      meta,
      members: order.filter((id) => meta.memberIds.includes(id)).map((id) => byId.get(id)!),
      collapsed: meta.collapsed,
    };
    stripGroups.set(meta.id, group);
    for (const id of meta.memberIds) groupOf.set(id, group);
  }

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

/** 「全部布局」下拉用：按手动分组分段（条内顺序），未分组的归到末尾 null 段。 */
export function groupLayoutsForMenu(
  layouts: readonly LayoutEntry[],
  groups: readonly LayoutGroup[],
): Array<{ key: string | null; group: LayoutGroup | null; members: LayoutEntry[] }> {
  const resolved = resolveLayoutGroups(groups, layouts.map((layout) => layout.id));
  const sections: Array<{ key: string | null; group: LayoutGroup | null; members: LayoutEntry[] }> = resolved
    .map((group) => ({
      key: group.id,
      group,
      members: layouts.filter((layout) => group.memberIds.includes(layout.id)),
    }));
  const claimed = new Set(resolved.flatMap((group) => group.memberIds));
  const loose = layouts.filter((layout) => !claimed.has(layout.id));
  if (loose.length) sections.push({ key: null, group: null, members: loose });
  return sections;
}
