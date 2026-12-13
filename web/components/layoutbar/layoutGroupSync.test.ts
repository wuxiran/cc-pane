// 布局生命周期 × 手动分组：自动入组、删除后的分组对账、快照恢复。
// 走真实的 usePanesStore 动作（createLayout / bindLayoutWorkspace / deleteLayout）与
// useLayoutGroupSync，验证存储里的分组、原始顺序与显示顺序一致。
import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useLayoutGroupsStore, useLayoutUiStore, usePanesStore } from "@/stores";
import { LAYOUT_GROUPS_STORAGE_KEY } from "@/stores/useLayoutGroupsStore";
import type { LayoutEntry, LayoutGroup } from "@/types";
import { dropOnLayoutStrip, useLayoutGroupSync } from "./layoutGroupCommands";
import { buildLayoutStripEntries } from "./layoutStripGroups";
import { group, layout } from "./layoutStripTestUtils";

function seed(layouts: LayoutEntry[], groups: LayoutGroup[], pinnedIds: string[] = []) {
  localStorage.clear();
  usePanesStore.setState({
    layouts,
    currentLayoutId: layouts[0].id,
    rootPane: layouts[0].rootPane,
    activePaneId: layouts[0].activePaneId,
  });
  useLayoutUiStore.setState({ pinnedLayoutIds: pinnedIds, collapsedLayoutGroups: [] });
  useLayoutGroupsStore.setState({ layoutGroups: groups, layoutGroupsSeeded: true });
}

const groups = () => useLayoutGroupsStore.getState().layoutGroups;
const rawOrder = () => usePanesStore.getState().layouts.map((item) => item.id);
const memberIds = () => groups().map((item) => item.memberIds);

/** 条内显示顺序（不含组头）。 */
function displayedOrder(): string[] {
  const pinned = useLayoutUiStore.getState().pinnedLayoutIds;
  const strip = usePanesStore.getState().layouts.filter((item) => item.kind !== "starred" && !pinned.includes(item.id));
  return buildLayoutStripEntries(strip, { currentLayoutId: "", groups: groups() })
    .flatMap((entry) => entry.type === "layout" ? [entry.layout.id] : []);
}

/** 新建并绑定工作空间：twoStep = 编排器式两步写入（先建布局，下一轮再绑定）。 */
function createBoundLayout(workspaceName: string, twoStep = false): string {
  let id = "";
  act(() => {
    id = usePanesStore.getState().createLayout("new");
    if (!twoStep) usePanesStore.getState().bindLayoutWorkspace(id, workspaceName);
  });
  if (twoStep) {
    act(() => {
      usePanesStore.getState().bindLayoutWorkspace(id, workspaceName);
    });
  }
  return id;
}

beforeEach(() => {
  seed([layout("A", { workspaceName: "fe" }), layout("B", { workspaceName: "fe" }), layout("X"), layout("S", { kind: "starred" })],
    [group("g", ["A", "B"], { workspaceName: "fe" })]);
});

describe("自动入组", () => {
  it.each([false, true])("新建并绑定工作空间的布局自动入组；第一次拖出组后不会被再次拉回（两步写入=%s）", (twoStep) => {
    renderHook(() => useLayoutGroupSync());
    const id = createBoundLayout("fe", twoStep);
    expect(memberIds()).toEqual([["A", "B", id]]);

    // 拖到 X 之后：离组
    act(() => {
      dropOnLayoutStrip({ kind: "layout", id }, { kind: "layout", id: "X" }, "after");
    });
    expect(memberIds()).toEqual([["A", "B"]]);
    // 布局变化触发下一轮同步，也不能再把它拉回组里
    act(() => {
      usePanesStore.getState().renameLayout("X", "X2");
    });
    expect(memberIds()).toEqual([["A", "B"]]);
  });

  it("绑定前就被用户手动挪过的新布局，之后绑定也不再自动入组", () => {
    renderHook(() => useLayoutGroupSync());
    let id = "";
    act(() => {
      id = usePanesStore.getState().createLayout("new");
    });
    act(() => {
      dropOnLayoutStrip({ kind: "layout", id }, { kind: "layout", id: "X" }, "before");
    });
    act(() => {
      usePanesStore.getState().bindLayoutWorkspace(id, "fe");
    });
    expect(memberIds()).toEqual([["A", "B"]]);
  });

  it("端到端：新建绑定布局自动入组 → 立刻拖出 → 重新水合后显示顺序、原始顺序与持久化成员一致", async () => {
    renderHook(() => useLayoutGroupSync());
    const id = createBoundLayout("fe");
    // 自动入组同时改写原始顺序（不只是显示顺序）
    expect(rawOrder()).toEqual(["A", "B", id, "X", "S"]);
    expect(displayedOrder()).toEqual(rawOrder().slice(0, -1));

    act(() => {
      dropOnLayoutStrip({ kind: "layout", id }, { kind: "layout", id: "X" }, "after");
    });
    act(() => {
      usePanesStore.getState().renameLayout("A", "A2");
    });

    await act(async () => {
      await usePanesStore.persist.rehydrate();
      await useLayoutGroupsStore.persist.rehydrate();
    });
    expect(rawOrder()).toEqual(["A", "B", "X", id, "S"]);
    expect(displayedOrder()).toEqual(rawOrder().slice(0, -1));
    const persisted = JSON.parse(localStorage.getItem(LAYOUT_GROUPS_STORAGE_KEY) ?? "null");
    expect(persisted.state.layoutGroups.map((item: LayoutGroup) => item.memberIds)).toEqual([["A", "B"]]);
    expect(memberIds()).toEqual([["A", "B"]]);
  });
});

describe("删除布局后的分组对账", () => {
  it("两成员组删掉一个 → 组解散；三成员组删掉一个 → 剩两个", () => {
    seed([layout("A"), layout("B"), layout("C"), layout("D"), layout("E"), layout("X")],
      [group("two", ["A", "B"]), group("three", ["C", "D", "E"])]);
    renderHook(() => useLayoutGroupSync());
    act(() => {
      usePanesStore.getState().deleteLayout("A");
      usePanesStore.getState().deleteLayout("D");
    });
    expect(groups()).toMatchObject([{ id: "three", memberIds: ["C", "E"] }]);
  });

  it("用户显式建的单成员组：别的布局删除不影响它；它自己的成员删除后组一并删除", () => {
    seed([layout("A"), layout("B"), layout("X")], [group("solo", ["A"])]);
    renderHook(() => useLayoutGroupSync());
    act(() => {
      usePanesStore.getState().deleteLayout("X");
    });
    expect(memberIds()).toEqual([["A"]]);
    act(() => {
      usePanesStore.getState().deleteLayout("A");
    });
    expect(groups()).toEqual([]);
  });

  it("固定的成员不算删除，保留成员身份", () => {
    seed([layout("A"), layout("B"), layout("P"), layout("X")], [group("g", ["A", "B", "P"])], ["P"]);
    renderHook(() => useLayoutGroupSync());
    act(() => {
      usePanesStore.getState().deleteLayout("A");
    });
    expect(memberIds()).toEqual([["B", "P"]]);
  });

  it("来源工作空间的组被删空后不会因新布局自动入组而复活", () => {
    seed([layout("D", { workspaceName: "fe" }), layout("X")], [group("g", ["D"], { workspaceName: "fe" })]);
    renderHook(() => useLayoutGroupSync());
    act(() => {
      usePanesStore.getState().deleteLayout("D");
    });
    expect(groups()).toEqual([]);
    createBoundLayout("fe");
    expect(groups()).toEqual([]);
  });

  it("启动时清掉指向已不存在布局的悬空成员与空组", () => {
    seed([layout("A"), layout("B"), layout("X")],
      [group("ghost", ["gone-1", "gone-2"], { workspaceName: "fe" }), group("half", ["A", "gone"]), group("ok", ["A", "B"])]);
    renderHook(() => useLayoutGroupSync());
    expect(groups()).toMatchObject([{ id: "ok", memberIds: ["A", "B"] }]);
  });
});

describe("快照恢复", () => {
  it("恢复带来的布局不当作新建自动入组；恢复后消失的成员按删除对账", () => {
    renderHook(() => useLayoutGroupSync());
    const restored = layout("R", { workspaceName: "fe" });
    // 真实快照是反序列化来的普通对象（store 里的是 immer 冻结对象）
    const [a, b, x, starred] = JSON.parse(JSON.stringify(usePanesStore.getState().layouts)) as LayoutEntry[];
    act(() => {
      usePanesStore.getState().applyLayoutSnapshotPayload({
        schemaVersion: 2, layouts: JSON.parse(JSON.stringify([a, b, x, restored, starred])), currentLayoutId: "A",
      });
    });
    // R 是快照带来的、已绑定 fe 的布局：不拉进 fe 组，也不改写原始顺序
    expect(rawOrder()).toEqual(["A", "B", "X", "R", "S"]);
    expect(memberIds()).toEqual([["A", "B"]]);
    // 后续布局变化也不会把它当新建布局补入组
    act(() => {
      usePanesStore.getState().renameLayout("X", "X2");
    });
    expect(memberIds()).toEqual([["A", "B"]]);

    act(() => {
      usePanesStore.getState().applyLayoutSnapshotPayload({
        schemaVersion: 2, layouts: JSON.parse(JSON.stringify([a, x, restored, starred])), currentLayoutId: "A",
      });
    });
    // B 不在新快照里：g = {A, B} 只剩 A → 解散
    expect(groups()).toEqual([]);
  });
});

describe("播种迁移的健壮性", () => {
  it("播种标记缺失时不覆盖已有的有效分组，只补标记", () => {
    seed([layout("A", { workspaceName: "fe" }), layout("B", { workspaceName: "fe" }), layout("X")],
      [group("mine", ["B", "X"], { name: "手动" })]);
    useLayoutGroupsStore.setState({ layoutGroupsSeeded: false });
    renderHook(() => useLayoutGroupSync());
    expect(groups()).toMatchObject([{ id: "mine", memberIds: ["B", "X"], name: "手动" }]);
    expect(useLayoutGroupsStore.getState().layoutGroupsSeeded).toBe(true);
  });
});
