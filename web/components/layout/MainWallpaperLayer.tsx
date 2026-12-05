// 主区壁纸层：挂在 MainViewSwitcher 的 panes 容器内（不挂 AppShell，避免铺到
// TitleBar/ActivityBar/StatusBar 底下）。遵循装饰层惯例：
// absolute inset-0 z-0 pointer-events-none + aria-hidden。
// 内部自下而上：图片层 → blur/scale 容器 → dim 遮罩 → 顶部渐变 scrim。
//
// 只画静态图片；视频壁纸和背景音乐在官方插件 live-wallpaper（挂 app.background 同一层）。
import { useEffect } from "react";
import { useWallpaperStore } from "@/stores/useWallpaperStore";
import { isTauriRuntime } from "@/services/runtime";
import type { WallpaperFit } from "@/types";

const FIT_STYLES: Record<WallpaperFit, React.CSSProperties> = {
  cover: { backgroundSize: "cover", backgroundRepeat: "no-repeat", backgroundPosition: "center" },
  contain: {
    backgroundSize: "contain",
    backgroundRepeat: "no-repeat",
    backgroundPosition: "center",
  },
  tile: { backgroundSize: "auto", backgroundRepeat: "repeat", backgroundPosition: "top left" },
  center: { backgroundSize: "auto", backgroundRepeat: "no-repeat", backgroundPosition: "center" },
};

export default function MainWallpaperLayer() {
  const resolved = useWallpaperStore((s) => s.resolved);
  const assetUrl = useWallpaperStore((s) => s.assetUrl);
  const active = resolved !== null && assetUrl !== null;

  // 仍保留 --app-orbs-opacity 给 token 消费方：壁纸激活时压到 0。
  useEffect(() => {
    if (!active) return;
    const root = document.documentElement;
    root.style.setProperty("--app-orbs-opacity", "0");
    return () => {
      root.style.removeProperty("--app-orbs-opacity");
    };
  }, [active]);

  if (!isTauriRuntime()) return null;
  if (!active || !resolved) return null;

  const blur = resolved.blur > 0 ? resolved.blur : 0;

  return (
    <div
      aria-hidden="true"
      className="absolute inset-0 z-0 pointer-events-none overflow-hidden"
      data-wallpaper-layer=""
    >
      {/* blur/scale 容器：blur 时轻微放大，避免边缘露出透明晕边 */}
      <div
        className="absolute inset-0"
        style={{
          filter: blur > 0 ? `blur(${blur}px)` : undefined,
          transform: blur > 0 ? "scale(1.06)" : undefined,
        }}
      >
        {resolved.kind === "image" && (
          <div
            className="absolute inset-0"
            style={{
              backgroundImage: `url("${assetUrl}")`,
              opacity: resolved.opacity,
              ...FIT_STYLES[resolved.fit],
            }}
          />
        )}
      </div>
      {/* dim 遮罩：保证前景文字对比度 */}
      {resolved.dim > 0 && (
        <div
          className="absolute inset-0"
          style={{ background: "#000", opacity: resolved.dim }}
        />
      )}
      {/* 顶部渐变 scrim：dim 是均匀的，而标签栏/工具栏的文字密度最高，单独在顶部
          再垫一层由深到透明的渐变。用 --app-bg-deep 配 color-mix 构造（随主题走，
          不引入裸色值），h-36 渐隐 + 50% 浓度，克制为主，不影响壁纸主体辨识。 */}
      <div
        className="absolute inset-x-0 top-0 h-36"
        style={{
          background:
            "linear-gradient(to bottom, color-mix(in srgb, var(--app-bg-deep) 50%, transparent), transparent)",
        }}
      />
    </div>
  );
}
