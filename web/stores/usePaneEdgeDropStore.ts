import { create } from "zustand";
import type { Tab } from "@/types";

export interface PaneEdgeDropPreview {
  paneId: string;
  edge: "right" | "bottom";
}

/** 布局条拖布局时的落点提示：悬停目标（布局 id 或组头 sortable id）+ 命中区。 */
export interface LayoutDropHint {
  overId: string;
  zone: "before" | "merge" | "after";
}

interface PaneEdgeDropState {
  /** 正在拖的标签（引用落点据此判断目标能不能接）。 */
  draggedTab: Tab | null;
  /** 当前悬停的引用落点所在窗格。 */
  referencePaneId: string | null;
  setDraggedTab: (tab: Tab | null) => void;
  setReferencePaneId: (paneId: string | null) => void;
  /** 正在拖拽 tab：边缘落点条只在此期间渲染，避免与 tab 落点常驻竞争碰撞。 */
  draggingTab: boolean;
  /** 当前悬停的边缘落点预览（Panel 据此渲染半格高亮）。 */
  preview: PaneEdgeDropPreview | null;
  setDraggingTab: (dragging: boolean) => void;
  setPreview: (preview: PaneEdgeDropPreview | null) => void;
  layoutHint: LayoutDropHint | null;
  setLayoutHint: (hint: LayoutDropHint | null) => void;
}

/** 拖拽落边分屏的瞬态 UI 状态（DndPaneProvider 写，Panel/PaneEdgeDropZones 读）。 */
export const usePaneEdgeDropStore = create<PaneEdgeDropState>((set) => ({
  draggedTab: null,
  referencePaneId: null,
  setDraggedTab: (draggedTab) => set({ draggedTab }),
  setReferencePaneId: (referencePaneId) => set({ referencePaneId }),
  draggingTab: false,
  preview: null,
  setDraggingTab: (draggingTab) => set({ draggingTab }),
  setPreview: (preview) => set({ preview }),
  layoutHint: null,
  setLayoutHint: (layoutHint) => set({ layoutHint }),
}));
