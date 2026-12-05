// 动态壁纸的设置模型：存在 plugin-data/live-wallpaper/settings.json（host.data "settings"）。
// 字段语义沿用内置版（cc-panes-core WallpaperSettings 的视频 / 音乐部分），音乐从单个文件
// 扩成播放列表。媒体只存 host.media 的文件名，用时再取地址。

export type WallpaperFit = "cover" | "contain" | "tile" | "center";
export type PowerSaver = "auto" | "always" | "never";

export interface MusicSettings {
  enabled: boolean;
  /** 播放列表：host.media 文件名，按顺序播。 */
  tracks: string[];
  /** 0..1 */
  volume: number;
  /** 列表放完从头再来；只有一首时就是单曲循环。 */
  loop: boolean;
  autoplay: boolean;
  /** 失焦是否暂停：独立于视频的同名开关，默认 false（BGM 属全局氛围）。 */
  pauseWhenUnfocused: boolean;
  /** 用视频壁纸自带的声音当 BGM（忽略 tracks）。走独立 audio 喂同一个文件，视频本身保持静音。 */
  useVideoAudio: boolean;
}

export interface LiveWallpaperSettings {
  schemaVersion: 1;
  enabled: boolean;
  /** 视频：host.media 文件名。 */
  video: string | null;
  fit: WallpaperFit;
  /** 视频层不透明度 0.1..1 */
  opacity: number;
  /** 高斯模糊 px 0..64 */
  blur: number;
  /** 压暗遮罩 0..0.9 */
  dim: number;
  /** 面板玻璃模糊 px 0..24（host.backdrop.set 的 glassBlur） */
  glassBlur: number;
  /**
   * 终端底色浓度 0..1。从内置版带过来的值，原样保存；宿主的 host.backdrop 目前还不能
   * 调终端底色，所以暂不生效、也不在设置里显示。
   */
  terminalOpacity: number;
  autoplay: boolean;
  /** 0.25..2 */
  playbackRate: number;
  pauseWhenUnfocused: boolean;
  powerSaver: PowerSaver;
  music: MusicSettings;
}

export const SETTINGS_KEY = "settings";

export const DEFAULT_MUSIC: MusicSettings = {
  enabled: false,
  tracks: [],
  volume: 0.5,
  loop: true,
  autoplay: true,
  pauseWhenUnfocused: false,
  useVideoAudio: false,
};

export const DEFAULT_SETTINGS: LiveWallpaperSettings = {
  schemaVersion: 1,
  enabled: false,
  video: null,
  fit: "cover",
  opacity: 1,
  blur: 0,
  dim: 0.35,
  glassBlur: 8,
  terminalOpacity: 0.85,
  autoplay: true,
  playbackRate: 1,
  pauseWhenUnfocused: true,
  powerSaver: "auto",
  music: DEFAULT_MUSIC,
};

export const FITS: readonly WallpaperFit[] = ["cover", "contain", "tile", "center"];
export const POWER_SAVERS: readonly PowerSaver[] = ["auto", "always", "never"];
export const VIDEO_EXTENSIONS = ["mp4", "webm", "m4v", "mov"];
export const AUDIO_EXTENSIONS = ["mp3", "m4a", "aac", "ogg", "opus", "wav", "flac"];

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function clampNumber(value: unknown, min: number, max: number, fallback: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, value));
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
  return allowed.includes(value as T) ? (value as T) : fallback;
}

function bool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function mediaName(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value : null;
}

export function normalizeMusic(raw: unknown): MusicSettings {
  const value = isRecord(raw) ? raw : {};
  const tracks = Array.isArray(value.tracks)
    ? value.tracks.map(mediaName).filter((name): name is string => name !== null)
    : [];
  return {
    enabled: bool(value.enabled, DEFAULT_MUSIC.enabled),
    tracks: [...new Set(tracks)],
    volume: clampNumber(value.volume, 0, 1, DEFAULT_MUSIC.volume),
    loop: bool(value.loop, DEFAULT_MUSIC.loop),
    autoplay: bool(value.autoplay, DEFAULT_MUSIC.autoplay),
    pauseWhenUnfocused: bool(value.pauseWhenUnfocused, DEFAULT_MUSIC.pauseWhenUnfocused),
    useVideoAudio: bool(value.useVideoAudio, DEFAULT_MUSIC.useVideoAudio),
  };
}

/** 任何来源（磁盘、旧数据）读进来的设置都先过这里：缺的补默认、越界的收回合法域。 */
export function normalizeSettings(raw: unknown): LiveWallpaperSettings {
  const value = isRecord(raw) ? raw : {};
  const d = DEFAULT_SETTINGS;
  return {
    schemaVersion: 1,
    enabled: bool(value.enabled, d.enabled),
    video: mediaName(value.video),
    fit: oneOf(value.fit, FITS, d.fit),
    opacity: clampNumber(value.opacity, 0.1, 1, d.opacity),
    blur: clampNumber(value.blur, 0, 64, d.blur),
    dim: clampNumber(value.dim, 0, 0.9, d.dim),
    glassBlur: clampNumber(value.glassBlur, 0, 24, d.glassBlur),
    terminalOpacity: clampNumber(value.terminalOpacity, 0, 1, d.terminalOpacity),
    autoplay: bool(value.autoplay, d.autoplay),
    playbackRate: clampNumber(value.playbackRate, 0.25, 2, d.playbackRate),
    pauseWhenUnfocused: bool(value.pauseWhenUnfocused, d.pauseWhenUnfocused),
    powerSaver: oneOf(value.powerSaver, POWER_SAVERS, d.powerSaver),
    music: normalizeMusic(value.music),
  };
}

/** 视频壁纸是否该画出来（还要看地址能不能解析）。 */
export function videoConfigured(settings: LiveWallpaperSettings): boolean {
  return settings.enabled && settings.video !== null;
}

/** BGM 的来源：视频音轨 / 播放列表 / 没有。useVideoAudio 只在有视频时成立，否则回落列表。 */
export type MusicSource = { kind: "videoAudio"; video: string } | { kind: "tracks"; tracks: string[] } | null;

export function resolveMusicSource(settings: LiveWallpaperSettings): MusicSource {
  const music = settings.music;
  if (!music.enabled) return null;
  if (music.useVideoAudio && videoConfigured(settings)) {
    return { kind: "videoAudio", video: settings.video! };
  }
  return music.tracks.length > 0 ? { kind: "tracks", tracks: music.tracks } : null;
}

/** 文件名是否还被设置引用（换掉 / 移除媒体时决定能不能删文件）。 */
export function isMediaReferenced(settings: LiveWallpaperSettings, name: string): boolean {
  return settings.video === name || settings.music.tracks.includes(name);
}
