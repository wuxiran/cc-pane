// 分组持久化的跨窗口回归：分组曾与 UI 偏好共用 cc-panes-layout-ui 一个持久化键，
// 窗口 B 改密度时把它那份陈旧的整包状态写回去，窗口 A 刚建的分组被清空。
import { beforeEach, describe, expect, it } from "vitest";
import { useLayoutGroupsStore, useLayoutUiStore, usePanesStore } from "@/stores";
import { LAYOUT_UI_STORAGE_KEY } from "@/stores/useLayoutUiStore";
import { createLayoutGroupFor, readLayoutGroupState } from "./layoutGroupCommands";
import { layout } from "./layoutStripTestUtils";

beforeEach(async () => {
  useLayoutGroupsStore.setState({ layoutGroups: [], layoutGroupsSeeded: true });
  localStorage.clear();
  const layouts = [layout("l1"), layout("l2"), layout("l3")];
  usePanesStore.setState({ layouts, currentLayoutId: "l1", rootPane: layouts[0].rootPane, activePaneId: layouts[0].activePaneId });
  await useLayoutUiStore.persist.rehydrate();
});

describe("布局分组持久化（多窗口）", () => {
  it("另一个窗口写回陈旧的 UI 偏好（改密度）不会抹掉本窗口刚建的分组", async () => {
    // 窗口 B 打开时的 UI 偏好快照（那时还没有分组）
    useLayoutUiStore.getState().setLayoutBarDensity("comfortable");
    const staleFromWindowB = JSON.parse(localStorage.getItem(LAYOUT_UI_STORAGE_KEY)!);

    // 窗口 A 建了一个分组
    expect(createLayoutGroupFor("l1")).toBe(true);
    expect(readLayoutGroupState().groups).toHaveLength(1);

    // 窗口 B 改密度：把它内存里的整包 UI 状态写回同一个键
    staleFromWindowB.state.layoutBarDensity = "compact";
    localStorage.setItem(LAYOUT_UI_STORAGE_KEY, JSON.stringify(staleFromWindowB));

    // 窗口 A 同步 / 重启后重新读取 UI 偏好
    await useLayoutUiStore.persist.rehydrate();
    expect(useLayoutUiStore.getState().layoutBarDensity).toBe("compact");
    expect(readLayoutGroupState().groups).toMatchObject([{ memberIds: ["l1"] }]);
  });
});
