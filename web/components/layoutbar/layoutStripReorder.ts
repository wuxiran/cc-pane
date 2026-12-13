// 布局条拖拽的落点计算（纯函数，不碰 store）。
//
// 布局条按「显示顺序」渲染（分组成员连续），store 里的 layouts 是原始顺序。旧实现直接
// 对原始数组做 arrayMove，重建分组时卡片被「弹回去」，表现为拖不动。这里一律按显示
// 顺序算落点，再把原始顺序改写成显示顺序（见 layoutGroupModel.commitWorking）。
//
// 命中区（只在拖「布局」时生效；拖终端 tab 不看命中区）：
// - 拖布局到布局卡片：左 25% = 放到它前面，中间 50% = 合并/入组，右 25% = 放到它后面。
// - 拖布局到组头（展开的组标签或折叠的卡片叠）：左半 = 放到整组前面（不入组），右半 = 入组排第一。
// - 拖组头：只有前/后两半，整组（含折叠隐藏的成员）作为一块搬动。
//
// 规则：
// - 合并到未分组卡片 → 两者新建一组（拖动者排在目标之后）；合并到组成员 → 加入该组排在目标之后。
// - 放到未分组卡片前/后 → 拖动者成为未分组（若原本在组里就离组）。
// - 放到组成员前/后 → 加入该组；唯一例外：放到组最后一个成员（按拖动前算，含被拖者）之后
//   = 拖出组尾，落在组后、未分组。组尾成员落回前一个成员右侧是原地不动。
//   从组头一侧拖出则是放到组头左半。
// - 离组后原组只剩 1 个成员 → 自动解散。
// - 拖组头到别组（组头或成员）→ 整组落到那一组之前/之后，永不嵌套、不拆组；拖到未分组卡片 → 前/后。
import {
  addMember,
  commitWorking,
  detachMember,
  groupOfId,
  membersInOrder,
  nextLayoutGroupColor,
  openWorking,
  placeIds,
  type LayoutGroup,
  type LayoutGroupChange,
  type LayoutGroupState,
} from "./layoutGroupModel";

/** 布局条里组头的 sortable id 前缀；后接分组 id。 */
export const LAYOUT_GROUP_DND_PREFIX = "layout-group:";

export function layoutGroupDndId(groupId: string): string {
  return `${LAYOUT_GROUP_DND_PREFIX}${groupId}`;
}

export type LayoutStripDragNode = { kind: "layout"; id: string } | { kind: "group"; groupId: string };
export type LayoutDropZone = "before" | "merge" | "after";

/** 由指针横坐标与落点矩形算命中区，规则见文件头。 */
export function layoutDropZone(
  pointerX: number,
  rect: { left: number; width: number },
  active: LayoutStripDragNode["kind"],
  over: LayoutStripDragNode["kind"],
): LayoutDropZone {
  const ratio = rect.width > 0 ? (pointerX - rect.left) / rect.width : 0.5;
  if (active === "group") return ratio < 0.5 ? "before" : "after";
  if (over === "group") return ratio < 0.5 ? "before" : "merge";
  if (ratio < 0.25) return "before";
  if (ratio > 0.75) return "after";
  return "merge";
}

export interface LayoutStripDropInput extends LayoutGroupState {
  active: LayoutStripDragNode;
  over: LayoutStripDragNode;
  zone: LayoutDropZone;
  /** 需要新建分组时使用的 id 与颜色（颜色缺省取下一个未占用色）。 */
  newGroup: Pick<LayoutGroup, "id"> & Partial<Pick<LayoutGroup, "color">>;
}

/** 计算一次拖放的结果；无效或不产生变化时返回 null。 */
export function applyLayoutStripDrop(input: LayoutStripDropInput): LayoutGroupChange | null {
  const work = openWorking(input);
  const { active, over, zone } = input;
  const findGroup = (groupId: string) => work.groups.find((group) => group.id === groupId) ?? null;
  const overGroup = over.kind === "group" ? findGroup(over.groupId) : groupOfId(work, over.id);
  if (over.kind === "layout" && !work.order.includes(over.id)) return null;
  if (over.kind === "group" && !overGroup) return null;

  if (active.kind === "group") {
    const moving = findGroup(active.groupId);
    if (!moving || overGroup?.id === moving.id) return null;
    const ids = membersInOrder(work, moving);
    if (overGroup) {
      const span = membersInOrder(work, overGroup);
      placeIds(work, ids, zone === "before" ? { before: span[0] } : { after: span[span.length - 1] });
    } else if (over.kind === "layout") {
      placeIds(work, ids, zone === "before" ? { before: over.id } : { after: over.id });
    }
    return commitWorking(work, input);
  }

  const layoutId = active.id;
  if (!work.order.includes(layoutId) || (over.kind === "layout" && over.id === layoutId)) return null;
  const source = groupOfId(work, layoutId);

  if (over.kind === "group") {
    const target = overGroup!;
    const others = membersInOrder(work, target).filter((id) => id !== layoutId);
    if (others.length === 0) {
      // 显式单成员组的组头：左半 = 离组（组随之消失），右半 = 原地不动
      if (zone !== "before") return null;
      detachMember(work, layoutId);
      return commitWorking(work, input);
    }
    if (zone === "before") {
      detachMember(work, layoutId);
    } else if (source?.id !== target.id) {
      detachMember(work, layoutId);
      addMember(work, target.id, layoutId);
    }
    placeIds(work, [layoutId], { before: others[0] });
    return commitWorking(work, input);
  }

  const targetId = over.id;
  if (!overGroup) {
    detachMember(work, layoutId);
    if (zone === "merge") {
      work.groups.push({
        id: input.newGroup.id,
        color: input.newGroup.color ?? nextLayoutGroupColor(work.groups),
        collapsed: false,
        memberIds: [targetId, layoutId],
      });
    }
    placeIds(work, [layoutId], zone === "before" ? { before: targetId } : { after: targetId });
    return commitWorking(work, input);
  }

  // 离组边界按拖动前的组尾算（含被拖的成员）：组尾成员落回前一个成员右侧 = 原地，不离组。
  const span = membersInOrder(work, overGroup);
  const pastEnd = zone === "after" && targetId === span[span.length - 1];
  if (pastEnd) {
    detachMember(work, layoutId);
  } else if (source?.id !== overGroup.id) {
    detachMember(work, layoutId);
    addMember(work, overGroup.id, layoutId);
  }
  placeIds(work, [layoutId], zone === "before" ? { before: targetId } : { after: targetId });
  return commitWorking(work, input);
}
