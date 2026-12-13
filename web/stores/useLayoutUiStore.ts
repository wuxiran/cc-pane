// 布局切换器的展示模式（纯 UI 偏好，与 layouts 数据无关）：
// - corner：经典模式，ActivityBar 左下角 Command 按钮 + 悬浮面板（LayoutBar）
// - topbar：布局条模式，终端标签上方多一层水平布局条（LayoutTopBar）
// 两种模式共用 usePanesStore 的同一份 layouts 状态，随时互切、互不丢数据。
import { create } from "zustand";
import { persist } from "zustand/middleware";
import type { LayoutGroup } from "@/types";

export type LayoutSwitcherMode = "corner" | "topbar";
export type LayoutBarDensity = "comfortable" | "compact";
/** 固定布局常驻区在布局条的哪一端。 */
export type PinnedLayoutSide = "left" | "right";

export const LAYOUT_UI_STORAGE_KEY = "cc-panes-layout-ui";

interface LayoutUiState {
  switcherMode: LayoutSwitcherMode;
  layoutBarDensity: LayoutBarDensity;
  collapsedWorkspaceGroups: string[];
  /**
   * 已展开的 worktree 分组（按 repoKey）。
   * 存「展开」而非「折叠」：默认必须是收起，用 collapsed 语义就得预先塞入所有 key。
   * 键用 repoKey 而非 project.id——项目移除再导入时 id 会变，展开状态不该丢。
   */
  expandedWorktreeGroups: string[];
  /**
   * 旧版：布局条上被折叠的工作空间分组（按 workspaceName）。分组改为手动后只在
   * 首次播种 layoutGroups 时读取一次，把折叠状态带过去。
   */
  collapsedLayoutGroups: string[];
  /** 布局条的手动分组（Chrome 标签组式），模型见 layoutGroupModel。 */
  layoutGroups: LayoutGroup[];
  /** 是否已从旧的工作空间自动分组播种过；播种只做一次。 */
  layoutGroupsSeeded: boolean;
  /** 固定的布局：只显示图标，常驻在布局条一端，不随卡片区滚动。 */
  pinnedLayoutIds: string[];
  pinnedLayoutSide: PinnedLayoutSide;
  setSwitcherMode: (mode: LayoutSwitcherMode) => void;
  setLayoutBarDensity: (density: LayoutBarDensity) => void;
  toggleWorkspaceGroup: (group: string) => void;
  toggleWorktreeGroup: (repoKey: string) => void;
  /** 按分组 id 折叠 / 展开。 */
  setLayoutGroupCollapsed: (groupId: string, collapsed: boolean) => void;
  setLayoutGroups: (groups: LayoutGroup[]) => void;
  /** 写入播种结果并标记已播种。 */
  seedLayoutGroups: (groups: LayoutGroup[]) => void;
  setLayoutPinned: (layoutId: string, pinned: boolean) => void;
  setPinnedLayoutSide: (side: PinnedLayoutSide) => void;
}

export const useLayoutUiStore = create<LayoutUiState>()(
  persist(
    (set) => ({
      switcherMode: "corner",
      layoutBarDensity: "comfortable",
      collapsedWorkspaceGroups: [],
      expandedWorktreeGroups: [],
      collapsedLayoutGroups: [],
      layoutGroups: [],
      layoutGroupsSeeded: false,
      pinnedLayoutIds: [],
      pinnedLayoutSide: "left",
      setSwitcherMode: (mode) => set({ switcherMode: mode }),
      setLayoutBarDensity: (density) => set({ layoutBarDensity: density }),
      toggleWorkspaceGroup: (group) => set((state) => {
        const normalized = group.trim();
        if (!normalized) return state;
        return {
          collapsedWorkspaceGroups: state.collapsedWorkspaceGroups.includes(normalized)
            ? state.collapsedWorkspaceGroups.filter((item) => item !== normalized)
            : [...state.collapsedWorkspaceGroups, normalized],
        };
      }),
      toggleWorktreeGroup: (repoKey) => set((state) => {
        const normalized = repoKey.trim();
        if (!normalized) return state;
        return {
          expandedWorktreeGroups: state.expandedWorktreeGroups.includes(normalized)
            ? state.expandedWorktreeGroups.filter((item) => item !== normalized)
            : [...state.expandedWorktreeGroups, normalized],
        };
      }),
      setLayoutGroupCollapsed: (groupId, collapsed) => set((state) => {
        const target = state.layoutGroups.find((group) => group.id === groupId);
        if (!target || target.collapsed === collapsed) return state;
        return {
          layoutGroups: state.layoutGroups.map((group) => group === target ? { ...group, collapsed } : group),
        };
      }),
      setLayoutGroups: (layoutGroups) => set({ layoutGroups }),
      seedLayoutGroups: (layoutGroups) => set({ layoutGroups, layoutGroupsSeeded: true }),
      setLayoutPinned: (layoutId, pinned) => set((state) => {
        if (!layoutId || state.pinnedLayoutIds.includes(layoutId) === pinned) return state;
        return {
          pinnedLayoutIds: pinned
            ? [...state.pinnedLayoutIds, layoutId]
            : state.pinnedLayoutIds.filter((id) => id !== layoutId),
        };
      }),
      setPinnedLayoutSide: (side) => set({ pinnedLayoutSide: side }),
    }),
    {
      name: LAYOUT_UI_STORAGE_KEY,
      // 手改坏的固定区方向回落 left，其余字段照旧浅合并。
      merge: (persisted, current) => {
        const next = { ...current, ...(persisted as Partial<LayoutUiState> | undefined) };
        if (next.pinnedLayoutSide !== "left" && next.pinnedLayoutSide !== "right") {
          next.pinnedLayoutSide = current.pinnedLayoutSide;
        }
        if (!Array.isArray(next.pinnedLayoutIds)) next.pinnedLayoutIds = current.pinnedLayoutIds;
        if (!Array.isArray(next.layoutGroups)) {
          next.layoutGroups = current.layoutGroups;
          next.layoutGroupsSeeded = false;
        }
        return next;
      },
    },
  ),
);
