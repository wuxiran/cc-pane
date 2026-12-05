// 插件运行时：设置（host.data "settings"）、媒体地址缓存、背景音乐驱动、面板半透明请求。
// 和 React 无关：激活时建一个，停用时 dispose。组件经 hooks.ts 订阅这里。
import type { PluginHost } from "../../types/host";
import { browserMusicEnvironment, MusicController, type MusicEnvironment } from "./musicController";
import {
  DEFAULT_SETTINGS,
  normalizeSettings,
  resolveMusicSource,
  SETTINGS_KEY,
  videoConfigured,
  type LiveWallpaperSettings,
} from "./settings";

type Listener = () => void;

export interface SettingsStore {
  get(): LiveWallpaperSettings;
  loaded(): boolean;
  subscribe(fn: Listener): () => void;
  /** 改设置：先更新内存（界面立即跟手），再按顺序落盘。 */
  update(mutate: (current: LiveWallpaperSettings) => LiveWallpaperSettings): Promise<void>;
  reload(): Promise<void>;
}

export function createSettingsStore(data: PluginHost["data"]): SettingsStore {
  let current = DEFAULT_SETTINGS;
  let isLoaded = false;
  let writing: Promise<void> = Promise.resolve();
  let pendingWrites = 0;
  const listeners = new Set<Listener>();
  const emit = () => listeners.forEach((fn) => fn());

  const reload = async () => {
    // 自己的写入还在路上时，磁盘上的是旧值，别拿它覆盖内存
    if (pendingWrites > 0) return;
    const raw = await data.get<unknown>(SETTINGS_KEY, null);
    if (pendingWrites > 0) return;
    current = normalizeSettings(raw);
    isLoaded = true;
    emit();
  };

  return {
    get: () => current,
    loaded: () => isLoaded,
    subscribe(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    update(mutate) {
      const next = normalizeSettings(mutate(current));
      current = next;
      emit();
      pendingWrites++;
      writing = writing
        .catch(() => {})
        .then(() => data.set(SETTINGS_KEY, next))
        .finally(() => {
          pendingWrites--;
        });
      return writing;
    },
    reload,
  };
}

/** host.media 地址缓存：url() 可能在媒体目录预取前抛错，统一走 urlAsync。 */
export interface MediaUrls {
  get(name: string | null): string | null;
  resolve(name: string): Promise<string | null>;
  subscribe(fn: Listener): () => void;
  forget(name: string): void;
}

export function createMediaUrls(media: PluginHost["media"]): MediaUrls {
  const cache = new Map<string, string | null>();
  const inflight = new Map<string, Promise<string | null>>();
  const listeners = new Set<Listener>();
  return {
    get: (name) => (name ? (cache.get(name) ?? null) : null),
    resolve(name) {
      if (cache.has(name)) return Promise.resolve(cache.get(name) ?? null);
      const existing = inflight.get(name);
      if (existing) return existing;
      const promise = media
        .urlAsync(name)
        .then(
          (url) => url,
          () => null,
        )
        .then((url) => {
          inflight.delete(name);
          cache.set(name, url);
          listeners.forEach((fn) => fn());
          return url;
        });
      inflight.set(name, promise);
      return promise;
    },
    subscribe(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    forget(name) {
      cache.delete(name);
    },
  };
}

/** 媒体名 → 播放列表显示名：去掉导入时加的扩展名。 */
export function trackTitle(name: string): string {
  return name.replace(/\.[a-z0-9]+$/i, "");
}

export interface Runtime {
  settings: SettingsStore;
  urls: MediaUrls;
  music: MusicController;
  dispose(): void;
}

/**
 * 把设置接到音乐播放器和面板半透明上：
 * - 视频配好且地址能解析 → host.backdrop.set({ glassBlur, terminalOpacity })，否则 null；
 * - 音乐来源（视频音轨 / 播放列表）解析成地址后交给 MusicController；
 * - 窗口焦点 / 可见性变化转给播放器（暂停规则）。
 */
export function createRuntime(host: PluginHost, musicEnv: MusicEnvironment = browserMusicEnvironment()): Runtime {
  const settings = createSettingsStore(host.data);
  const urls = createMediaUrls(host.media);
  const music = new MusicController(musicEnv);
  let disposed = false;
  let syncToken = 0;

  const sync = async () => {
    const token = ++syncToken;
    const current = settings.get();
    const videoUrl = videoConfigured(current) ? await urls.resolve(current.video!) : null;
    const source = resolveMusicSource(current);
    let tracks: Array<{ url: string; title: string }> = [];
    if (source?.kind === "videoAudio" && videoUrl) {
      tracks = [{ url: videoUrl, title: trackTitle(source.video) }];
    } else if (source?.kind === "tracks") {
      const resolved = await Promise.all(source.tracks.map(async (name) => ({ name, url: await urls.resolve(name) })));
      tracks = resolved.filter((entry) => entry.url !== null).map((entry) => ({ url: entry.url!, title: trackTitle(entry.name) }));
    }
    if (disposed || token !== syncToken) return;
    host.backdrop.set(videoUrl ? { glassBlur: current.glassBlur, terminalOpacity: current.terminalOpacity } : null);
    music.configure(
      tracks.length > 0
        ? {
            tracks,
            volume: current.music.volume,
            loop: current.music.loop,
            autoplay: current.music.autoplay,
            pauseWhenUnfocused: current.music.pauseWhenUnfocused,
          }
        : null,
    );
  };

  const unsubs = [
    settings.subscribe(() => void sync()),
    host.data.subscribe(SETTINGS_KEY, () => void settings.reload()),
    host.app.onWindowFocusChange(() => music.handleEnvironmentChange()),
  ];

  return {
    settings,
    urls,
    music,
    dispose() {
      disposed = true;
      unsubs.forEach((unsub) => unsub());
      music.dispose();
      host.backdrop.set(null);
    },
  };
}
