// 布局条分组 / 拖拽纯函数单测的共用夹具（仅测试引用）。
import { createPanel } from "@/lib/paneTree";
import type { LayoutEntry, LayoutGroup } from "@/types";
import type { LayoutGroupChange, LayoutGroupState } from "./layoutGroupModel";
import { buildLayoutStripEntries } from "./layoutStripGroups";

export function layout(id: string, extra: Partial<LayoutEntry> = {}): LayoutEntry {
  const rootPane = createPanel();
  return { id, name: id, kind: "normal", rootPane, activePaneId: rootPane.id, ...extra };
}

export function group(id: string, memberIds: string[], extra: Partial<LayoutGroup> = {}): LayoutGroup {
  return { id, collapsed: false, memberIds, ...extra };
}

/** 显示形状：组头写成 [id] / [id+]（折叠），后接可见成员；星标 / 固定不在条内。 */
export function display(state: LayoutGroupState, currentLayoutId = ""): string[] {
  const strip = state.layouts.filter((item) => item.kind !== "starred" && !state.pinnedIds.includes(item.id));
  return buildLayoutStripEntries(strip as LayoutEntry[], { currentLayoutId, groups: state.groups })
    .map((entry) => entry.type === "group"
      ? `[${entry.group.key}${entry.group.collapsed ? "+" : ""}]`
      : entry.layout.id);
}

/** 把操作结果套回状态（与 store 的 setLayoutOrder + setLayoutGroups 等价）。 */
export function applyChange(state: LayoutGroupState, change: LayoutGroupChange | null): LayoutGroupState {
  if (!change) throw new Error("expected a change");
  const byId = new Map(state.layouts.map((item) => [item.id, item]));
  return { ...state, layouts: change.order.map((id) => byId.get(id)!), groups: change.groups };
}

/** 原始顺序（含星标 / 固定）。 */
export function rawOrder(state: LayoutGroupState): string[] {
  return state.layouts.map((item) => item.id);
}
