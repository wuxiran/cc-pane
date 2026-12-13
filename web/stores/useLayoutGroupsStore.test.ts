import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useSettingsWindowBridge } from "@/hooks/useSettingsWindowBridge";
import { LAYOUT_GROUPS_STORAGE_KEY, sanitizeLayoutGroups, useLayoutGroupsStore } from "./useLayoutGroupsStore";
import { LAYOUT_UI_STORAGE_KEY } from "./useLayoutUiStore";

const persisted = () => JSON.parse(localStorage.getItem(LAYOUT_GROUPS_STORAGE_KEY) ?? "null");

beforeEach(async () => {
  useLayoutGroupsStore.setState({ layoutGroups: [], layoutGroupsSeeded: false });
  localStorage.clear();
  await useLayoutGroupsStore.persist.rehydrate();
});

describe("useLayoutGroupsStore", () => {
  it("按 id 折叠，幂等写入并持久化到独立的键", () => {
    const { seedLayoutGroups, setLayoutGroupCollapsed } = useLayoutGroupsStore.getState();
    seedLayoutGroups([{ id: "g1", collapsed: false, memberIds: ["a", "b"], workspaceName: "fe" }]);
    setLayoutGroupCollapsed("g1", true);
    const before = useLayoutGroupsStore.getState().layoutGroups;
    setLayoutGroupCollapsed("g1", true);
    setLayoutGroupCollapsed("missing", true);
    expect(useLayoutGroupsStore.getState().layoutGroups).toBe(before);
    expect(persisted()).toMatchObject({
      state: { layoutGroupsSeeded: true, layoutGroups: [{ id: "g1", collapsed: true, memberIds: ["a", "b"] }] },
    });
    expect(localStorage.getItem(LAYOUT_UI_STORAGE_KEY)).toBeNull();
  });

  it("从旧的 cc-panes-layout-ui 键迁移分组，并立即写入新键", async () => {
    localStorage.setItem(LAYOUT_UI_STORAGE_KEY, JSON.stringify({
      state: {
        layoutBarDensity: "compact",
        layoutGroups: [{ id: "g1", collapsed: true, memberIds: ["a", "b"], workspaceName: "fe" }],
        layoutGroupsSeeded: true,
      },
      version: 0,
    }));
    await useLayoutGroupsStore.persist.rehydrate();
    expect(useLayoutGroupsStore.getState()).toMatchObject({
      layoutGroupsSeeded: true,
      layoutGroups: [{ id: "g1", collapsed: true, memberIds: ["a", "b"], workspaceName: "fe" }],
    });
    expect(persisted()).toMatchObject({ state: { layoutGroupsSeeded: true, layoutGroups: [{ id: "g1" }] } });
  });

  it("持久化数据逐条校验：坏条目丢弃，整列坏掉时清空并允许重新播种", async () => {
    localStorage.setItem(LAYOUT_GROUPS_STORAGE_KEY, JSON.stringify({
      state: {
        layoutGroups: [
          { id: "ok", collapsed: "yes", memberIds: ["a", 3, "b", "a"], color: "neon", name: "" },
          { id: "", memberIds: [] },
          { id: "no-members" },
          null,
          { id: "ok", memberIds: ["dup"] },
        ],
        layoutGroupsSeeded: true,
      },
      version: 1,
    }));
    await useLayoutGroupsStore.persist.rehydrate();
    expect(useLayoutGroupsStore.getState()).toMatchObject({
      layoutGroupsSeeded: true,
      layoutGroups: [{ id: "ok", collapsed: false, memberIds: ["a", "b"] }],
    });
    expect(useLayoutGroupsStore.getState().layoutGroups[0]).not.toHaveProperty("color");

    // 整列坏掉：不信任存储，保留内存里已有的分组，但标记未播种（播种不会覆盖已有分组）
    localStorage.setItem(LAYOUT_GROUPS_STORAGE_KEY, JSON.stringify({ state: { layoutGroups: "oops", layoutGroupsSeeded: true }, version: 1 }));
    await useLayoutGroupsStore.persist.rehydrate();
    expect(useLayoutGroupsStore.getState()).toMatchObject({ layoutGroups: [{ id: "ok" }], layoutGroupsSeeded: false });
    expect(sanitizeLayoutGroups(undefined)).toBeNull();
  });

  it("另一个窗口改了分组：收到 storage 事件后重读，不会再写回陈旧分组", async () => {
    renderHook(() => useSettingsWindowBridge());
    useLayoutGroupsStore.getState().setLayoutGroups([{ id: "mine", collapsed: false, memberIds: ["a"] }]);
    // 另一个窗口写入了新的分组
    const other = { state: { layoutGroups: [{ id: "theirs", collapsed: false, memberIds: ["b"] }], layoutGroupsSeeded: true }, version: 1 };
    localStorage.setItem(LAYOUT_GROUPS_STORAGE_KEY, JSON.stringify(other));
    window.dispatchEvent(new StorageEvent("storage", { key: LAYOUT_GROUPS_STORAGE_KEY }));
    await Promise.resolve();
    expect(useLayoutGroupsStore.getState().layoutGroups.map((group) => group.id)).toEqual(["theirs"]);
  });
});
