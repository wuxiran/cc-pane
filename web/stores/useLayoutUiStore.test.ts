import { beforeEach, describe, expect, it } from "vitest";
import { LAYOUT_UI_STORAGE_KEY, useLayoutUiStore } from "./useLayoutUiStore";

describe("useLayoutUiStore", () => {
  beforeEach(async () => {
    localStorage.clear();
    useLayoutUiStore.setState({
      switcherMode: "corner",
      layoutBarDensity: "comfortable",
      collapsedWorkspaceGroups: [],
      expandedWorktreeGroups: [],
      collapsedLayoutGroups: [],
      layoutGroups: [],
      layoutGroupsSeeded: false,
      pinnedLayoutIds: [],
      pinnedLayoutSide: "left",
    });
    await useLayoutUiStore.persist.rehydrate();
  });

  it("手动分组按 id 折叠，幂等写入并持久化；坏的分组数据回落为空并重新播种", async () => {
    const { setLayoutGroups, setLayoutGroupCollapsed, seedLayoutGroups } = useLayoutUiStore.getState();
    seedLayoutGroups([{ id: "g1", collapsed: false, memberIds: ["a", "b"], workspaceName: "fe" }]);
    expect(useLayoutUiStore.getState().layoutGroupsSeeded).toBe(true);
    setLayoutGroupCollapsed("g1", true);
    const before = useLayoutUiStore.getState().layoutGroups;
    setLayoutGroupCollapsed("g1", true);
    setLayoutGroupCollapsed("missing", true);
    expect(useLayoutUiStore.getState().layoutGroups).toBe(before);
    expect(JSON.parse(localStorage.getItem(LAYOUT_UI_STORAGE_KEY) ?? "null")).toMatchObject({
      state: { layoutGroupsSeeded: true, layoutGroups: [{ id: "g1", collapsed: true, memberIds: ["a", "b"] }] },
    });
    setLayoutGroups([]);
    expect(useLayoutUiStore.getState().layoutGroups).toEqual([]);

    localStorage.setItem(LAYOUT_UI_STORAGE_KEY, JSON.stringify({
      state: { layoutGroups: "oops", layoutGroupsSeeded: true },
      version: 0,
    }));
    await useLayoutUiStore.persist.rehydrate();
    expect(useLayoutUiStore.getState()).toMatchObject({ layoutGroups: [], layoutGroupsSeeded: false });
  });

  it("固定布局去重持久化，固定区方向坏值回落 left", async () => {
    const { setLayoutPinned, setPinnedLayoutSide } = useLayoutUiStore.getState();
    setLayoutPinned("a", true);
    setLayoutPinned("a", true);
    setPinnedLayoutSide("right");
    expect(useLayoutUiStore.getState()).toMatchObject({ pinnedLayoutIds: ["a"], pinnedLayoutSide: "right" });

    localStorage.setItem(LAYOUT_UI_STORAGE_KEY, JSON.stringify({
      state: { pinnedLayoutIds: ["b"], pinnedLayoutSide: "top" },
      version: 0,
    }));
    await useLayoutUiStore.persist.rehydrate();
    expect(useLayoutUiStore.getState()).toMatchObject({ pinnedLayoutIds: ["b"], pinnedLayoutSide: "right" });
  });

  it("布局条密度默认使用舒适档", () => {
    expect(useLayoutUiStore.getInitialState().layoutBarDensity).toBe("comfortable");
  });

  it("切换布局条密度并持久化", () => {
    useLayoutUiStore.getState().setLayoutBarDensity("compact");

    expect(useLayoutUiStore.getState().layoutBarDensity).toBe("compact");
    expect(JSON.parse(localStorage.getItem(LAYOUT_UI_STORAGE_KEY) ?? "null")).toMatchObject({
      state: {
        switcherMode: "corner",
        layoutBarDensity: "compact",
      },
    });
  });

  it("切换工作空间分组折叠状态并持久化", () => {
    useLayoutUiStore.getState().toggleWorkspaceGroup("Backend");

    expect(useLayoutUiStore.getState().collapsedWorkspaceGroups).toEqual(["Backend"]);
    expect(JSON.parse(localStorage.getItem(LAYOUT_UI_STORAGE_KEY) ?? "null")).toMatchObject({
      state: {
        collapsedWorkspaceGroups: ["Backend"],
      },
    });

    useLayoutUiStore.getState().toggleWorkspaceGroup("Backend");
    expect(useLayoutUiStore.getState().collapsedWorkspaceGroups).toEqual([]);
  });

  // 存「展开」而非「折叠」：默认收起是这个功能的诉求，空数组必须等于全部收起
  it("worktree 分组默认全部收起", () => {
    expect(useLayoutUiStore.getInitialState().expandedWorktreeGroups).toEqual([]);
  });

  it("切换 worktree 分组展开状态并持久化", () => {
    useLayoutUiStore.getState().toggleWorktreeGroup("d:\\repo");

    expect(useLayoutUiStore.getState().expandedWorktreeGroups).toEqual(["d:\\repo"]);
    expect(JSON.parse(localStorage.getItem(LAYOUT_UI_STORAGE_KEY) ?? "null")).toMatchObject({
      state: { expandedWorktreeGroups: ["d:\\repo"] },
    });

    useLayoutUiStore.getState().toggleWorktreeGroup("d:\\repo");
    expect(useLayoutUiStore.getState().expandedWorktreeGroups).toEqual([]);
  });

  it("空 repoKey 不写入展开列表", () => {
    useLayoutUiStore.getState().toggleWorktreeGroup("   ");
    expect(useLayoutUiStore.getState().expandedWorktreeGroups).toEqual([]);
  });
});
