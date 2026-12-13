import { describe, expect, it } from "vitest";
import type { LayoutGroupState } from "./layoutGroupModel";
import {
  applyLayoutStripDrop,
  layoutDropZone,
  type LayoutDropZone,
  type LayoutStripDragNode,
} from "./layoutStripReorder";
import { applyChange, display, group, layout, rawOrder } from "./layoutStripTestUtils";

const L = (id: string): LayoutStripDragNode => ({ kind: "layout", id });
const G = (groupId: string): LayoutStripDragNode => ({ kind: "group", groupId });

function drop(state: LayoutGroupState, active: LayoutStripDragNode, over: LayoutStripDragNode, zone: LayoutDropZone) {
  return applyLayoutStripDrop({ ...state, active, over, zone, newGroup: { id: "new", color: "red" } });
}

function dropTo(state: LayoutGroupState, active: LayoutStripDragNode, over: LayoutStripDragNode, zone: LayoutDropZone) {
  return applyChange(state, drop(state, active, over, zone));
}

// 原始顺序故意不连续：g = {a, d}，显示为 [g] a d b c
const base: LayoutGroupState = {
  layouts: [layout("a"), layout("b"), layout("c"), layout("d")],
  pinnedIds: [],
  groups: [group("g", ["a", "d"])],
};

describe("layoutDropZone", () => {
  const rect = { left: 100, width: 100 };
  it("拖布局到卡片：左 25% 前、中间合并、右 25% 后", () => {
    expect(layoutDropZone(110, rect, "layout", "layout")).toBe("before");
    expect(layoutDropZone(150, rect, "layout", "layout")).toBe("merge");
    expect(layoutDropZone(190, rect, "layout", "layout")).toBe("after");
  });
  it("拖布局到组头：左半前、右半入组；拖组头只有前 / 后", () => {
    expect(layoutDropZone(120, rect, "layout", "group")).toBe("before");
    expect(layoutDropZone(160, rect, "layout", "group")).toBe("merge");
    expect(layoutDropZone(150, rect, "group", "layout")).toBe("after");
    expect(layoutDropZone(149, rect, "group", "group")).toBe("before");
  });
});

describe("applyLayoutStripDrop", () => {
  it("显示顺序就是起点：单个 ↔ 单个按前 / 后落位，结果持久成原始顺序", () => {
    expect(display(base)).toEqual(["[g]", "a", "d", "b", "c"]);
    const next = dropTo(base, L("c"), L("b"), "before");
    expect(display(next)).toEqual(["[g]", "a", "d", "c", "b"]);
    // 原始顺序被改写成显示顺序（组连续）
    expect(rawOrder(next)).toEqual(["a", "d", "c", "b"]);
    expect(display(dropTo(base, L("b"), L("c"), "after"))).toEqual(["[g]", "a", "d", "c", "b"]);
  });

  it("落回原位（原始顺序已连续时）不产生变化", () => {
    const tidy = { ...base, layouts: [layout("a"), layout("d"), layout("b"), layout("c")] };
    expect(drop(tidy, L("b"), L("c"), "before")).toBeNull();
    expect(drop(tidy, L("b"), L("b"), "merge")).toBeNull();
    expect(drop(tidy, L("a"), L("d"), "before")).toBeNull();
  });

  it("合并到未分组卡片 → 新建一组，拖动者排在目标之后", () => {
    const next = dropTo(base, L("c"), L("b"), "merge");
    expect(display(next)).toEqual(["[g]", "a", "d", "[new]", "b", "c"]);
    expect(next.groups.find((item) => item.id === "new")).toMatchObject({ color: "red", memberIds: ["b", "c"] });
  });

  it("组内成员自由重排", () => {
    expect(display(dropTo(base, L("d"), L("a"), "before"))).toEqual(["[g]", "d", "a", "b", "c"]);
    expect(display(dropTo(base, L("a"), L("d"), "merge"))).toEqual(["[g]", "d", "a", "b", "c"]);
  });

  it("未分组布局放到组成员前 / 合并到成员 → 加入该组", () => {
    expect(display(dropTo(base, L("c"), L("d"), "before"))).toEqual(["[g]", "a", "c", "d", "b"]);
    expect(display(dropTo(base, L("b"), L("a"), "merge"))).toEqual(["[g]", "a", "b", "d", "c"]);
  });

  it("放到组最后一个成员之后 = 拖出组尾：落在组后、未分组；原组剩 1 个时解散", () => {
    // b 本来就在组尾之后：显示不变（只是把不连续的原始顺序整理成显示顺序）
    expect(display(dropTo(base, L("b"), L("d"), "after"))).toEqual(display(base));
    const next = dropTo(base, L("c"), L("d"), "after");
    expect(display(next)).toEqual(["[g]", "a", "d", "c", "b"]);
    expect(next.groups[0].memberIds).toEqual(["a", "d"]);
    // 成员 a 拖出组尾 → 组只剩 d，自动解散
    const left = dropTo(base, L("a"), L("d"), "after");
    expect(display(left)).toEqual(["d", "a", "b", "c"]);
    expect(left.groups).toEqual([]);
  });

  it("成员拖到组外的未分组卡片前 / 后 → 离组", () => {
    const three = { ...base, groups: [group("g", ["a", "b", "d"])] };
    expect(display(three)).toEqual(["[g]", "a", "b", "d", "c"]);
    const next = dropTo(three, L("b"), L("c"), "after");
    expect(display(next)).toEqual(["[g]", "a", "d", "c", "b"]);
    expect(next.groups[0].memberIds).toEqual(["a", "d"]);
  });

  it("拖到组头：左半 = 放到整组之前（不入组），右半 = 入组排第一", () => {
    expect(display(dropTo(base, L("c"), G("g"), "before"))).toEqual(["c", "[g]", "a", "d", "b"]);
    const joined = dropTo(base, L("c"), G("g"), "merge");
    expect(display(joined)).toEqual(["[g]", "c", "a", "d", "b"]);
    // 成员拖到本组组头左半 → 从组头一侧拖出（2 人组随之解散）
    expect(display(dropTo(base, L("d"), G("g"), "before"))).toEqual(["d", "a", "b", "c"]);
  });

  it("从一组拖进另一组：原组只剩 1 个成员时解散", () => {
    const two: LayoutGroupState = { ...base, groups: [group("g", ["a", "d"]), group("h", ["b", "c"])] };
    expect(display(two)).toEqual(["[g]", "a", "d", "[h]", "b", "c"]);
    const next = dropTo(two, L("d"), L("b"), "merge");
    expect(display(next)).toEqual(["a", "[h]", "b", "d", "c"]);
    expect(next.groups.map((item) => item.id)).toEqual(["h"]);
  });

  it("拖组头 = 整组搬动：到未分组卡片前后、到别组之前 / 之后，永不拆组", () => {
    expect(display(dropTo(base, G("g"), L("c"), "after"))).toEqual(["b", "c", "[g]", "a", "d"]);
    const two: LayoutGroupState = { ...base, groups: [group("g", ["a", "d"]), group("h", ["b", "c"])] };
    expect(display(dropTo(two, G("g"), G("h"), "after"))).toEqual(["[h]", "b", "c", "[g]", "a", "d"]);
    // 落在别组成员上也只能整组落到那组前 / 后
    expect(display(dropTo(two, G("h"), L("d"), "before"))).toEqual(["[h]", "b", "c", "[g]", "a", "d"]);
    expect(drop(two, G("g"), L("a"), "after")).toBeNull();
  });

  it("折叠的组整组搬动时隐藏成员跟着走、保持连续", () => {
    const collapsed: LayoutGroupState = {
      layouts: [layout("a"), layout("x"), layout("b"), layout("c"), layout("d")],
      pinnedIds: [],
      groups: [group("g", ["a", "x", "d"], { collapsed: true })],
    };
    expect(display(collapsed)).toEqual(["[g+]", "b", "c"]);
    const next = dropTo(collapsed, G("g"), L("c"), "after");
    expect(display(next)).toEqual(["b", "c", "[g+]"]);
    expect(rawOrder(next)).toEqual(["b", "c", "a", "x", "d"]);
    // 拖布局进折叠组（组头右半）→ 排第一，隐藏成员都还在、仍连续
    const joined = dropTo(collapsed, L("c"), G("g"), "merge");
    expect(rawOrder(joined)).toEqual(["c", "a", "x", "d", "b"]);
  });

  it("当前布局在折叠组里：仍显示，可拖出组（合并到别的卡片）", () => {
    const collapsed: LayoutGroupState = {
      layouts: [layout("a"), layout("b"), layout("c"), layout("d")],
      pinnedIds: [],
      groups: [group("g", ["a", "b", "d"], { collapsed: true })],
    };
    expect(display(collapsed, "b")).toEqual(["[g+]", "b", "c"]);
    const next = dropTo(collapsed, L("b"), L("c"), "merge");
    expect(display(next, "b")).toEqual(["[g+]", "[new]", "c", "b"]);
    expect(next.groups.find((item) => item.id === "g")!.memberIds).toEqual(["a", "d"]);
  });

  it("星标与固定布局不在条内：原始槽位不动、永不入组；固定的成员留在存储里", () => {
    const state: LayoutGroupState = {
      layouts: [layout("a"), layout("p"), layout("b"), layout("c"), layout("s", { kind: "starred" })],
      pinnedIds: ["p"],
      groups: [group("g", ["a", "p", "b"])],
    };
    expect(display(state)).toEqual(["[g]", "a", "b", "c"]);
    const next = dropTo(state, L("c"), L("a"), "before");
    expect(rawOrder(next)).toEqual(["c", "p", "a", "b", "s"]);
    expect([...next.groups[0].memberIds].sort()).toEqual(["a", "b", "c", "p"]);
    expect(drop(state, L("c"), L("s"), "merge")).toBeNull();
    expect(drop(state, L("p"), L("a"), "merge")).toBeNull();
  });
});

describe("拖组尾成员落回前一个成员右侧", () => {
  // 离组边界按拖动前的组尾算：组尾成员落到前一个成员右侧 = 原地，不离组
  it("两成员组：组尾成员落在前一个成员右侧是空操作，组不解散", () => {
    const tidy: LayoutGroupState = {
      layouts: [layout("a"), layout("d"), layout("b")],
      pinnedIds: [],
      groups: [group("g", ["a", "d"])],
    };
    expect(drop(tidy, L("d"), L("a"), "after")).toBeNull();
  });

  it("三成员组：组尾成员落在前一个成员右侧留在组里；落到组尾右侧才离组", () => {
    const tidy: LayoutGroupState = {
      layouts: [layout("a"), layout("b"), layout("c"), layout("x")],
      pinnedIds: [],
      groups: [group("g", ["a", "b", "c"])],
    };
    expect(drop(tidy, L("c"), L("b"), "after")).toBeNull();
    // 组中间的成员落到组尾右侧：离组，落在组后
    const out = dropTo(tidy, L("b"), L("c"), "after");
    expect(display(out)).toEqual(["[g]", "a", "c", "b", "x"]);
    expect(out.groups).toMatchObject([{ id: "g", memberIds: ["a", "c"] }]);
  });
});
