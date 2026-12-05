/**
 * 壁纸相关类型（镜像 cc-panes-core WallpaperSettings）。核心只管静态图片；
 * 视频壁纸和背景音乐在官方插件 live-wallpaper（plugins/live-wallpaper）。
 *
 * 从 settings.ts 抽出以遵守文件行数棘轮；settings.ts 通过 `export * from "./wallpaper"`
 * 重导出，所有现有 `@/types` 导入零改动。
 */

/**
 * 壁纸种类 / 铺放方式。老配置里可能还是 "video"（已移到插件）：前端按 "none" 处理，
 * Rust 端原样保留给插件数据交接。
 */
export type WallpaperKind = "none" | "image";
export type WallpaperFit = "cover" | "contain" | "tile" | "center";

/** 主区壁纸设置（镜像 cc-panes-core WallpaperSettings） */
export interface WallpaperSettings {
  enabled: boolean;
  kind: WallpaperKind;
  /** wallpapers_dir 下的相对文件名（受控 uuid 文件名） */
  file: string | null;
  fit: WallpaperFit;
  /** 媒体层不透明度 0.1..1 */
  opacity: number;
  /** 高斯模糊 px 0..64 */
  blur: number;
  /** 压暗遮罩 0..0.9 */
  dim: number;
  /** 终端背景不透明度 0..1（1 = 不透明走原路径；0 = 全透明，字直接浮在壁纸上） */
  terminalOpacity: number;
  /**
   * 面板玻璃模糊 px 0..24。壁纸激活时面板背景变透明，面板自身的
   * backdrop-filter 会直接糊在壁纸上，此值接管该 token。
   * 默认 0 = 壁纸之上不叠玻璃模糊。
   */
  glassBlur: number;
}

/** 壁纸库文件（list_wallpapers 返回项） */
export interface WallpaperFileInfo {
  name: string;
  kind: "image";
  sizeBytes: number;
}
