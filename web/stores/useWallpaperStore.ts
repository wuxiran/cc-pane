// 壁纸解析状态（静态图片；视频 / 音乐在 live-wallpaper 插件）：持有**已解析的扁平结果**。
//
// ⚠️ 不要写 useSettingsStore(s => resolveWallpaper(...)) 这种 selector——每次返回
// 新对象会撞 `Maximum update depth exceeded`（CLAUDE.md「Zustand selector」条目）。
// 解析只发生在 recompute()（settings 变更 / 切工作空间时触发），组件只做原子字段 selector。
import { create } from "zustand";
import type { WallpaperSettings } from "@/types";
import { setTerminalTransparencyProvider } from "@/components/panes/terminalRenderer";
import { resolveWallpaper } from "@/utils/wallpaper";
import { isTauriRuntime } from "@/services/runtime";
import { wallpaperService } from "@/services";
import { useSettingsStore } from "./useSettingsStore";
import { useWorkspacesStore } from "./useWorkspacesStore";

interface WallpaperState {
  /** 当前生效的壁纸配置；null = 未激活（界面走原始不透明路径） */
  resolved: WallpaperSettings | null;
  /** kind 为 image 且文件校验通过时的 asset URL */
  assetUrl: string | null;
  recompute: () => Promise<void>;
}

let recomputeToken = 0;

export const useWallpaperStore = create<WallpaperState>((set) => ({
  resolved: null,
  assetUrl: null,

  recompute: async () => {
    const token = ++recomputeToken;
    // 跨端门控：Web 端不消费壁纸
    if (!isTauriRuntime()) {
      set({ resolved: null, assetUrl: null });
      return;
    }
    const global = useSettingsStore.getState().settings?.wallpaper ?? null;
    const workspace = useWorkspacesStore.getState().selectedWorkspace();
    const resolved = resolveWallpaper(global, workspace?.wallpaperOverride ?? null);

    if (!resolved) {
      set({ resolved: null, assetUrl: null });
      return;
    }

    let assetUrl: string | null = null;
    if (resolved.kind === "image" && resolved.file) {
      try {
        assetUrl = await wallpaperService.resolveWallpaperAsset(resolved.file, "image");
      } catch {
        assetUrl = null; // 文件缺失/校验失败：壁纸层静默不显示，不打断主界面
      }
    }
    // 竞态守卫：仅最后一次 recompute 允许落盘
    if (token !== recomputeToken) return;
    set({ resolved, assetUrl });
  },
}));

// 终端渲染器的透明需求 provider：decideTerminalRenderer 是纯函数模块，不 import store，
// 由这里注入。壁纸 alpha 由终端主题处理；保留注册入口兼容既有调用，透明不再强制切换 DOM。
setTerminalTransparencyProvider(() => {
  const state = useWallpaperStore.getState();
  return state.resolved !== null && state.assetUrl !== null && state.resolved.terminalOpacity < 1;
});

// settings / 选中工作空间变更时重算（模块级订阅，避免组件层反复接线）
useSettingsStore.subscribe((state, prev) => {
  if (state.settings?.wallpaper !== prev.settings?.wallpaper) {
    void useWallpaperStore.getState().recompute();
  }
});
useWorkspacesStore.subscribe((state, prev) => {
  if (
    state.expandedWorkspaceId !== prev.expandedWorkspaceId ||
    state.workspaces !== prev.workspaces
  ) {
    void useWallpaperStore.getState().recompute();
  }
});
