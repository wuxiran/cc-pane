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
    const sections = groupLayoutsForMenu(state.layouts as never, state.groups, []);
    expect(sections.map((section) => [section.key, section.members.map((item) => item.id)]))
      .toEqual([["fe", ["a", "d", "e"]], [null, ["b", "c"]]]);
  });

  it("分段按各组第一个成员在实际布局顺序里的位置排（整组拖动后随之变化），不按存储顺序", () => {
    const layouts = [layout("c"), layout("d"), layout("a"), layout("b"), layout("x")];
    const sections = groupLayoutsForMenu(layouts as never, [group("ab", ["a", "b"]), group("cd", ["c", "d"])], []);
    expect(sections.map((section) => [section.key, section.members.map((item) => item.id)]))
      .toEqual([["cd", ["c", "d"]], ["ab", ["a", "b"]], [null, ["x"]]]);
  });

  it("固定的布局单独成「已固定」段（放最前），不出现在所属分组里；只剩固定成员的组不成段", () => {
    const layouts = [layout("a"), layout("p"), layout("b"), layout("q"), layout("x")];
    const sections = groupLayoutsForMenu(layouts as never, [group("g", ["a", "p", "b"]), group("only-pinned", ["q"])], ["p", "q"]);
    expect(sections.map((section) => [section.key, section.pinned ?? false, section.members.map((item) => item.id)]))
      .toEqual([["pinned", true, ["p", "q"]], ["g", false, ["a", "b"]], [null, false, ["x"]]]);
  });
});
