import { describe, expect, it } from "vitest";
import type { Tab } from "@/types";
import {
  assignNewLayouts,
  createGroupWith,
  dissolveGroup,
  leaveGroup,
  moveToGroup,
  nextLayoutGroupColor,
  resolveLayoutGroups,
  seedLayoutGroups,
  updateGroup,
  type LayoutGroupState,
} from "./layoutGroupModel";
import { applyChange, display, group, layout, rawOrder } from "./layoutStripTestUtils";

const base: LayoutGroupState = {
  layouts: [layout("a"), layout("b"), layout("c"), layout("d")],
  pinnedIds: [],
  groups: [group("g", ["a", "b", "c"], { color: "blue" })],
};

describe("seedLayoutGroups（迁移）", () => {
  it("同一工作空间 ≥2 个条内布局成组，带来源工作空间与旧折叠状态；星标 / 固定不参与", () => {
    const terminalIn = (workspaceName: string) => {
      const item = layout(`derived-${workspaceName}`);
      if (item.rootPane.type === "panel") {
        item.rootPane.tabs = [{ id: "t", contentType: "terminal", workspaceName } as Tab];
      }
      return item;
    };
    const derived = terminalIn("fe");
    const layouts = [
      layout("a", { workspaceName: "fe" }),
      layout("b"),
      layout("c", { workspaceName: "be" }),
      derived,
      layout("p", { workspaceName: "be" }),
      layout("s", { kind: "starred", workspaceName: "be" }),
    ];
    const groups = seedLayoutGroups({ layouts, pinnedIds: ["p"] }, {
      currentLayoutId: "b",
      collapsedKeys: ["fe"],
      newId: (index) => `seed-${index}`,
    });
    expect(groups).toEqual([
      { id: "seed-0", collapsed: true, memberIds: ["a", derived.id], workspaceName: "fe" },
    ]);
  });
});

describe("菜单操作", () => {
  it("新建分组：离开原组，自成单成员新组并停在原组之后", () => {
    const next = applyChange(base, createGroupWith(base, "b", { id: "n" }));
    expect(display(next)).toEqual(["[g]", "a", "c", "[n]", "b", "d"]);
    expect(next.groups.find((item) => item.id === "n")).toMatchObject({ memberIds: ["b"], color: "green" });
  });

  it("移出分组：落在原组之后；只剩 1 个成员时解散", () => {
    const next = applyChange(base, leaveGroup(base, "a"));
    expect(display(next)).toEqual(["[g]", "b", "c", "a", "d"]);
    const dissolved = applyChange(next, leaveGroup(next, "b"));
    expect(display(dissolved)).toEqual(["c", "b", "a", "d"]);
    expect(dissolved.groups).toEqual([]);
    expect(leaveGroup(base, "d")).toBeNull();
  });

  it("移到分组：加入目标组排到组尾，原组剩 1 个时解散", () => {
    const two: LayoutGroupState = { ...base, groups: [group("g", ["a", "b"]), group("h", ["c", "d"])] };
    const next = applyChange(two, moveToGroup(two, "a", "h"));
    expect(display(next)).toEqual(["b", "[h]", "c", "d", "a"]);
    expect(next.groups.map((item) => item.id)).toEqual(["h"]);
    expect(moveToGroup(two, "c", "h")).toBeNull();
  });

  it("解散分组成员原地不动；改名 / 改色 / 折叠只动元数据", () => {
    const scattered: LayoutGroupState = { ...base, layouts: [layout("a"), layout("d"), layout("b"), layout("c")] };
    expect(display(scattered)).toEqual(["[g]", "a", "b", "c", "d"]);
    const dissolved = applyChange(scattered, dissolveGroup(scattered, "g"));
    expect(display(dissolved)).toEqual(["a", "b", "c", "d"]);
    expect(dissolved.groups).toEqual([]);
    expect(updateGroup(base.groups, "g", { name: "前端", color: "red", collapsed: true })[0])
      .toMatchObject({ name: "前端", color: "red", collapsed: true, memberIds: ["a", "b", "c"] });
  });

  it("新建分组颜色跳过已占用的", () => {
    expect(nextLayoutGroupColor([group("x", [], { color: "blue" })])).toBe("green");
  });

  it("原始顺序不连续时显示仍连续，任一操作后原始顺序也连续", () => {
    const scattered: LayoutGroupState = {
      layouts: [layout("a"), layout("x"), layout("b")],
      pinnedIds: [],
      groups: [group("g", ["a", "b"])],
    };
    expect(display(scattered)).toEqual(["[g]", "a", "b", "x"]);
    const next = applyChange(scattered, createGroupWith(scattered, "x", { id: "n" }));
    expect(rawOrder(next)).toEqual(["a", "b", "x"]);
  });
});

describe("assignNewLayouts（新建布局归组）", () => {
  it("绑定工作空间 W 的新布局加入来源为 W 的组，或成员全绑定 W 的组；否则不动", () => {
    const layouts = [
      layout("a", { workspaceName: "fe" }),
      layout("b", { workspaceName: "be" }),
      layout("c", { workspaceName: "be" }),
      layout("n1", { workspaceName: "fe" }),
      layout("n2", { workspaceName: "be" }),
      layout("n3"),
    ];
    const groups = [
      group("seeded", ["a"], { workspaceName: "fe" }),
      group("manual", ["b", "c"]),
    ];
    const next = assignNewLayouts(groups, layouts, ["n1", "n2", "n3"]);
    expect(next.map((item) => item.memberIds)).toEqual([["a", "n1"], ["b", "c", "n2"]]);
  });
});

describe("resolveLayoutGroups（读时规范化的健壮性）", () => {
  it("形状坏掉的分组条目被跳过而不是抛错", () => {
    const broken = [
      null,
      { id: "no-members" },
      { id: "bad-members", memberIds: "a" },
      { id: "mixed", collapsed: false, memberIds: ["a", 1, "b"] },
    ] as unknown as LayoutGroupState["groups"];
    expect(() => resolveLayoutGroups(broken, ["a", "b", "c"])).not.toThrow();
    expect(resolveLayoutGroups(broken, ["a", "b", "c"])).toEqual([{ id: "mixed", collapsed: false, memberIds: ["a", "b"] }]);
  });
});
