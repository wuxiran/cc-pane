// 布局条的手动分组（Chrome 标签组式）存储，模型见 components/layoutbar/layoutGroupModel。
//
// 独立持久化键（不与 useLayoutUiStore 的 UI 偏好共用）：zustand persist 每次写回整包状态，
// 共用一个键时，另一个窗口改密度会把它内存里陈旧的分组一并写回，抹掉本窗口刚建的分组。
// 跨窗口同步：useSettingsWindowBridge 收到本键的 storage 事件时 rehydrate。
// 迁移：本键不存在时读取旧键 cc-panes-layout-ui 里的 layoutGroups / layoutGroupsSeeded，
// 走 persist 的 migrate 流程，迁移后立即写入本键。
import { create } from "zustand";
import { createJSONStorage, persist, type StateStorage } from "zustand/middleware";
import { WORKSPACE_COLORS, type LayoutGroup, type WorkspaceColor } from "@/types";

export const LAYOUT_GROUPS_STORAGE_KEY = "cc-panes-layout-groups";
/** 分组拆出来之前与 UI 偏好共用的旧键（见 useLayoutUiStore）。 */
const LEGACY_LAYOUT_UI_STORAGE_KEY = "cc-panes-layout-ui";
const VERSION = 1;

interface LayoutGroupsState {
  layoutGroups: LayoutGroup[];
  /** 是否已从旧的工作空间自动分组播种过；播种只做一次。 */
  layoutGroupsSeeded: boolean;
  /** 按分组 id 折叠 / 展开。 */
  setLayoutGroupCollapsed: (groupId: string, collapsed: boolean) => void;
  setLayoutGroups: (groups: LayoutGroup[]) => void;
  /** 写入播种结果并标记已播种。 */
  seedLayoutGroups: (groups: LayoutGroup[]) => void;
}

const isNonEmptyString = (value: unknown): value is string => typeof value === "string" && value.length > 0;

/** 校验单个分组的形状；坏条目返回 null（丢弃），可选字段坏值去掉。 */
function sanitizeGroup(raw: unknown): LayoutGroup | null {
  if (!raw || typeof raw !== "object") return null;
  const item = raw as Record<string, unknown>;
  if (!isNonEmptyString(item.id) || !Array.isArray(item.memberIds)) return null;
  const memberIds = [...new Set(item.memberIds.filter(isNonEmptyString))];
  const group: LayoutGroup = { id: item.id, collapsed: item.collapsed === true, memberIds };
  if (isNonEmptyString(item.name)) group.name = item.name;
  if (WORKSPACE_COLORS.includes(item.color as WorkspaceColor)) group.color = item.color as WorkspaceColor;
  if (isNonEmptyString(item.workspaceName)) group.workspaceName = item.workspaceName;
  return group;
}

/** 持久化数据的分组列表：非数组返回 null；逐条校验，坏条目与重复 id 丢弃。 */
export function sanitizeLayoutGroups(raw: unknown): LayoutGroup[] | null {
  if (!Array.isArray(raw)) return null;
  const seen = new Set<string>();
  const groups: LayoutGroup[] = [];
  for (const item of raw) {
    const group = sanitizeGroup(item);
    if (!group || seen.has(group.id)) continue;
    seen.add(group.id);
    groups.push(group);
  }
  return groups;
}

/** 本键缺失时，从旧的 UI 偏好键里取出分组，包装成旧版本号的持久化值交给 migrate。 */
function readLegacyGroups(): string | null {
  try {
    const legacy = JSON.parse(localStorage.getItem(LEGACY_LAYOUT_UI_STORAGE_KEY) ?? "null") as
      { state?: { layoutGroups?: unknown; layoutGroupsSeeded?: unknown } } | null;
    const state = legacy?.state;
    if (!state || (state.layoutGroups === undefined && state.layoutGroupsSeeded === undefined)) return null;
    return JSON.stringify({
      state: { layoutGroups: state.layoutGroups, layoutGroupsSeeded: state.layoutGroupsSeeded },
      version: 0,
    });
  } catch {
    return null;
  }
}

const storageWithLegacyFallback: StateStorage = {
  getItem: (name) => localStorage.getItem(name) ?? (name === LAYOUT_GROUPS_STORAGE_KEY ? readLegacyGroups() : null),
  setItem: (name, value) => localStorage.setItem(name, value),
  removeItem: (name) => localStorage.removeItem(name),
};

export const useLayoutGroupsStore = create<LayoutGroupsState>()(
  persist(
    (set) => ({
      layoutGroups: [],
      layoutGroupsSeeded: false,
      setLayoutGroupCollapsed: (groupId, collapsed) => set((state) => {
        const target = state.layoutGroups.find((group) => group.id === groupId);
        if (!target || target.collapsed === collapsed) return state;
        return {
          layoutGroups: state.layoutGroups.map((group) => group === target ? { ...group, collapsed } : group),
        };
      }),
      setLayoutGroups: (layoutGroups) => set({ layoutGroups }),
      seedLayoutGroups: (layoutGroups) => set({ layoutGroups, layoutGroupsSeeded: true }),
    }),
    {
      name: LAYOUT_GROUPS_STORAGE_KEY,
      version: VERSION,
      storage: createJSONStorage(() => storageWithLegacyFallback),
      partialize: (state) => ({ layoutGroups: state.layoutGroups, layoutGroupsSeeded: state.layoutGroupsSeeded }),
      // v0 = 旧键里取出的数据，形状相同；返回即触发写入本键。
      migrate: (persisted) => persisted as Partial<LayoutGroupsState>,
      // 逐条校验分组形状，坏条目丢弃；整列坏掉时清空并允许重新播种。
      merge: (persisted, current) => {
        const data = (persisted ?? {}) as Partial<Record<keyof LayoutGroupsState, unknown>>;
        const groups = sanitizeLayoutGroups(data.layoutGroups);
        return {
          ...current,
          layoutGroups: groups ?? current.layoutGroups,
          layoutGroupsSeeded: groups ? data.layoutGroupsSeeded === true : false,
        };
      },
    },
  ),
);

/**
 * 快照恢复带来的布局 id（layoutActions.applyLayoutSnapshotPayload 写入）：
 * 分组同步据此不把它们当「新建布局」自动入组。取走即清空。
 */
const restoredLayoutIds = new Set<string>();

export function markLayoutsRestored(ids: Iterable<string>): void {
  for (const id of ids) restoredLayoutIds.add(id);
}

export function takeRestoredLayoutIds(): Set<string> {
  const taken = new Set(restoredLayoutIds);
  restoredLayoutIds.clear();
  return taken;
}
