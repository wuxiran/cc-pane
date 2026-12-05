// apiVersion 2：外观（host.appearance）、窗口焦点（host.app.useWindowFocused）、
// 背景是否被亮色终端垫层完全挡住（host.backdrop.useCovered）。都只读，`ui` 权限。
import { useSyncExternalStore } from "react";
import { collectPanels } from "@/lib/paneTree";
import { useCanvasDisplayStore, type CanvasAnimationIntensity } from "@/stores/useCanvasDisplayStore";
import { usePanesStore } from "@/stores/usePanesStore";
import { useThemeStore } from "@/stores/useThemeStore";
import { usePluginRuntimeStore } from "./usePluginRuntimeStore";

export interface PluginAppearance {
  isDark: boolean;
  /** 系统「减少动态效果」。 */
  reducedMotion: boolean;
  /** 动效强度（canvas 模式的动画设置）："off" | "reduced" | "full"。 */
  animationIntensity: CanvasAnimationIntensity;
  /** 当前主题 id（如 "dark"、"light"、自定义主题 id）。 */
  themeId: string;
}

const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";

function reducedMotionQuery(): MediaQueryList | null {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(REDUCED_MOTION_QUERY) : null;
}

let appearanceCache: PluginAppearance | null = null;

export function getAppearance(): PluginAppearance {
  const theme = useThemeStore.getState();
  const next: PluginAppearance = {
    isDark: theme.isDark,
    reducedMotion: reducedMotionQuery()?.matches ?? false,
    animationIntensity: useCanvasDisplayStore.getState().animationIntensity,
    themeId: theme.themeId,
  };
  const prev = appearanceCache;
  if (
    prev &&
    prev.isDark === next.isDark &&
    prev.reducedMotion === next.reducedMotion &&
    prev.animationIntensity === next.animationIntensity &&
    prev.themeId === next.themeId
  ) {
    return prev;
  }
  appearanceCache = next;
  return next;
}

export function subscribeAppearance(fn: () => void): () => void {
  const unsubs = [useThemeStore.subscribe(fn), useCanvasDisplayStore.subscribe(fn)];
  const query = reducedMotionQuery();
  query?.addEventListener?.("change", fn);
  return () => {
    unsubs.forEach((unsub) => unsub());
    query?.removeEventListener?.("change", fn);
  };
}

/** 窗口有焦点且没被隐藏（最小化 / 切到别的桌面）。 */
export function getWindowFocused(): boolean {
  if (typeof document === "undefined") return true;
  return document.visibilityState !== "hidden" && document.hasFocus();
}

export function subscribeWindowFocus(fn: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  window.addEventListener("focus", fn);
  window.addEventListener("blur", fn);
  document.addEventListener("visibilitychange", fn);
  return () => {
    window.removeEventListener("focus", fn);
    window.removeEventListener("blur", fn);
    document.removeEventListener("visibilitychange", fn);
  };
}

/**
 * 插件要了半透明面板（host.backdrop.set）、浅色主题、分屏模式、当前布局里有终端时，
 * 分屏区会垫一层不透明面板色把背景完全挡住（MainViewSwitcher 的 terminalSolidUnderlay，
 * 内置壁纸据此暂停视频）。规则必须与那里保持一致。
 */
export function getBackdropCovered(): boolean {
  const backdropActive = Object.keys(usePluginRuntimeStore.getState().backdrops).length > 0;
  if (!backdropActive || useThemeStore.getState().isDark) return false;
  if (useCanvasDisplayStore.getState().mode !== "panel") return false;
  return collectPanels(usePanesStore.getState().rootPane).some((panel) =>
    panel.tabs.some((tab) => tab.contentType === "terminal"),
  );
}

export function subscribeBackdropCovered(fn: () => void): () => void {
  const unsubs = [
    usePluginRuntimeStore.subscribe(fn),
    useThemeStore.subscribe(fn),
    useCanvasDisplayStore.subscribe(fn),
    usePanesStore.subscribe(fn),
  ];
  return () => unsubs.forEach((unsub) => unsub());
}

export function useAppearanceSnapshot(): PluginAppearance {
  return useSyncExternalStore(subscribeAppearance, getAppearance);
}

export function useWindowFocusedSnapshot(): boolean {
  return useSyncExternalStore(subscribeWindowFocus, getWindowFocused);
}

export function useBackdropCoveredSnapshot(): boolean {
  return useSyncExternalStore(subscribeBackdropCovered, getBackdropCovered);
}
