// 从内置动态壁纸迁过来：宿主启动时把 config.toml 的 [wallpaper] 整段和用到的视频 / 音乐文件交给插件
// （cc_panes_core::services::plugin_legacy_wallpaper），写成 plugin-data/live-wallpaper/legacy-import.json：
//   { settings: <[wallpaper] 原样，camelCase>, media: { file, musicFile }, missing: [], exportedAt, source }
// 文件已复制进本插件的 media/，名字不变。这里只做纯映射；读写和「只导一次」在 activate 里。
import { DEFAULT_SETTINGS, normalizeSettings, type LiveWallpaperSettings } from "./settings";

export const LEGACY_IMPORT_KEY = "legacy-import";
export const META_KEY = "meta";

export interface LegacyImport {
  settings?: Record<string, unknown> | null;
  media?: { file?: string | null; musicFile?: string | null } | null;
  missing?: string[] | null;
  exportedAt?: string;
  source?: string;
}

export interface PluginMeta {
  /** 已处理过 legacy-import.json 的时间（不管有没有用上），之后不再导。 */
  legacyImportedAt?: string;
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}

function nameOrNull(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value : null;
}

export interface LegacyMapping {
  settings: LiveWallpaperSettings;
  /** 设置引用了、但宿主没找到的文件（提示用户）。 */
  missing: string[];
}

/**
 * 旧设置 → 插件设置。只有 kind = "video" 时才接管视频（图片壁纸仍由核心画）；
 * 音乐的单个文件变成只有一首的播放列表；显示效果（浓度、模糊、压暗、玻璃模糊、终端底色）随视频一起带过来。
 */
export function mapLegacyImport(raw: unknown): LegacyMapping {
  const legacy = record(raw);
  const old = record(legacy.settings);
  const media = record(legacy.media);
  const video = record(old.video);
  const music = record(old.music);

  const videoFile = old.kind === "video" ? nameOrNull(media.file) : null;
  const musicFile = nameOrNull(media.musicFile);
  const missing = Array.isArray(legacy.missing) ? legacy.missing.filter((name): name is string => typeof name === "string") : [];

  const settings = normalizeSettings({
    ...DEFAULT_SETTINGS,
    enabled: videoFile !== null && old.enabled !== false,
    video: videoFile,
    fit: old.fit,
    opacity: old.opacity,
    blur: old.blur,
    dim: old.dim,
    glassBlur: old.glassBlur,
    terminalOpacity: old.terminalOpacity,
    autoplay: video.autoplay,
    playbackRate: video.playbackRate,
    pauseWhenUnfocused: video.pauseWhenUnfocused,
    powerSaver: video.powerSaver,
    music: {
      // 「用视频的声音」不需要单独的文件
      enabled: music.enabled === true && (musicFile !== null || (music.useVideoAudio === true && videoFile !== null)),
      tracks: musicFile ? [musicFile] : [],
      volume: music.volume,
      loop: music.loopPlayback,
      autoplay: music.autoplay,
      pauseWhenUnfocused: music.pauseWhenUnfocused,
      useVideoAudio: music.useVideoAudio,
    },
  });
  return { settings, missing };
}

/** host.data 的最小子集（便于单测注入）。 */
export interface DataLike {
  get<T = unknown>(key: string, fallback?: T): Promise<T>;
  set(key: string, value: unknown): Promise<void>;
}

export type LegacyImportResult =
  | { status: "already" }
  /** 宿主还没交接（或旧版没配视频 / 音乐）：不记标记，下次启用再看。 */
  | { status: "none" }
  /** 已经有自己的设置：不覆盖，只记标记。 */
  | { status: "skipped" }
  | { status: "imported"; settings: LiveWallpaperSettings; missing: string[] };

/**
 * 首次启用时导入旧设置，只导一次：
 * - 读到 legacy-import.json 才处理，处理完在 meta.json 记 legacyImportedAt；原文件保留。
 * - 插件已经有 settings.json（用户先配过）时不覆盖。
 */
export async function importLegacyOnce(data: DataLike, now: () => Date = () => new Date()): Promise<LegacyImportResult> {
  const meta = record(await data.get<PluginMeta | null>(META_KEY, null)) as PluginMeta;
  if (meta.legacyImportedAt) return { status: "already" };
  const legacy = await data.get<unknown>(LEGACY_IMPORT_KEY, null);
  if (legacy === null || legacy === undefined) return { status: "none" };
  const existing = await data.get<unknown>("settings", null);
  const markDone = () => data.set(META_KEY, { ...meta, legacyImportedAt: now().toISOString() });
  if (existing !== null && existing !== undefined) {
    await markDone();
    return { status: "skipped" };
  }
  const { settings, missing } = mapLegacyImport(legacy);
  await data.set("settings", settings);
  await markDone();
  return { status: "imported", settings, missing };
}
