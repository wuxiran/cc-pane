import { usePluginRuntimeStore } from "@/plugins/usePluginRuntimeStore";
import { useWallpaperStore } from "@/stores/useWallpaperStore";

/**
 * 终端底色浓度（0..1）：内置静态壁纸生效时用它的 terminalOpacity；否则界面插件
 * 通过 host.backdrop.set({ terminalOpacity }) 要了半透明背景时用插件给的值；都没有为 1。
 * 原子数值 selector：开关背景只走终端主题热更新，不重建终端。
 */
export function useTerminalBackdropAlpha(): number {
  const wallpaperAlpha = useWallpaperStore((s) =>
    s.resolved !== null && s.assetUrl !== null ? s.resolved.terminalOpacity : null,
  );
  const pluginAlpha = usePluginRuntimeStore((s) => {
    const first = Object.values(s.backdrops)[0];
    return first ? first.terminalOpacity : null;
  });
  return wallpaperAlpha ?? pluginAlpha ?? 1;
}
