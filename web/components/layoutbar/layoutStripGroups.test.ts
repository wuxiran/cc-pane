import { describe, expect, it } from "vitest";
import type { LayoutGroupState } from "./layoutGroupModel";
import { groupLayoutsForMenu } from "./layoutStripGroups";
import { display, group, layout } from "./layoutStripTestUtils";

const state: LayoutGroupState = {
  layouts: [layout("a"), layout("b"), layout("c"), layout("d"), layout("e")],
  pinnedIds: [],
  groups: [group("fe", ["a", "d", "e"]), group("ghost", ["zzz"])],
};

describe("buildLayoutStripEntries", () => {
  it("组头在第一个成员处，成员连续排列；未分组照常平铺；不存在的成员 / 空组忽略", () => {
    expect(display(state, "b")).toEqual(["[fe]", "a", "d", "e", "b", "c"]);
  });

  it("折叠的组只剩组头，当前布局在组里时仍紧跟组头", () => {
    const collapsed = { ...state, groups: [group("fe", ["a", "d", "e"], { collapsed: true })] };
    expect(display(collapsed, "b")).toEqual(["[fe+]", "b", "c"]);
    expect(display(collapsed, "d")).toEqual(["[fe+]", "d", "b", "c"]);
  });

  it("一个布局只归第一个组", () => {
    const dup = { ...state, groups: [group("x", ["a", "b"]), group("y", ["b", "c"])] };
    expect(display(dup)).toEqual(["[x]", "a", "b", "[y]", "c", "d", "e"]);
  });
});

describe("groupLayoutsForMenu", () => {
  it("按手动分组分段，未分组的放最后", () => {
    const sections = groupLayoutsForMenu(state.layouts as never, state.groups);
    expect(sections.map((section) => [section.key, section.members.map((item) => item.id)]))
      .toEqual([["fe", ["a", "d", "e"]], [null, ["b", "c"]]]);
  });
});
