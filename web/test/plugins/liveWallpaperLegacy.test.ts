// live-wallpaper 插件：内置版设置（宿主交接的 legacy-import.json）→ 插件设置的映射与「只导一次」。
import { describe, expect, it, vi } from "vitest";
import {
  importLegacyOnce,
  LEGACY_IMPORT_KEY,
  mapLegacyImport,
  META_KEY,
  type DataLike,
} from "../../../plugins/live-wallpaper/src/legacy";
import {
  DEFAULT_SETTINGS,
  normalizeSettings,
  resolveMusicSource,
} from "../../../plugins/live-wallpaper/src/settings";

/** 与 cc_panes_core::services::plugin_legacy_wallpaper 写出的格式一致。 */
const HANDOVER = {
  settings: {
    enabled: true,
    kind: "video",
    file: "abc.mp4",
    fit: "contain",
    opacity: 0.8,
    blur: 4,
    dim: 0.2,
    terminalOpacity: 0.5,
    glassBlur: 6,
    video: { autoplay: false, playbackRate: 1.5, pauseWhenUnfocused: false, powerSaver: "never" },
    music: { enabled: true, file: "song.mp3", volume: 0.4, loopPlayback: false, autoplay: false, pauseWhenUnfocused: true, useVideoAudio: false },
  },
  media: { file: "abc.mp4", musicFile: "song.mp3" },
  missing: [],
  exportedAt: "2026-12-01T00:00:00Z",
  source: "config.toml [wallpaper]",
};

describe("mapLegacyImport", () => {
  it("视频 + 音乐：逐项带过来，单个音乐文件变成一首的播放列表", () => {
    const { settings, missing } = mapLegacyImport(HANDOVER);
    expect(missing).toEqual([]);
    expect(settings).toEqual({
      schemaVersion: 1,
      enabled: true,
      video: "abc.mp4",
      fit: "contain",
      opacity: 0.8,
      blur: 4,
      dim: 0.2,
      glassBlur: 6,
      terminalOpacity: 0.5,
      autoplay: false,
      playbackRate: 1.5,
      pauseWhenUnfocused: false,
      powerSaver: "never",
      music: {
        enabled: true,
        tracks: ["song.mp3"],
        volume: 0.4,
        loop: false,
        autoplay: false,
        pauseWhenUnfocused: true,
        useVideoAudio: false,
      },
    });
  });

  it("旧版壁纸是关着的：视频带过来但不启用", () => {
    const { settings } = mapLegacyImport({ ...HANDOVER, settings: { ...HANDOVER.settings, enabled: false } });
    expect(settings.video).toBe("abc.mp4");
    expect(settings.enabled).toBe(false);
  });

  it("图片壁纸 + 音乐：图片留给核心，只接管音乐", () => {
    const { settings } = mapLegacyImport({
      settings: { enabled: true, kind: "image", file: "pic.png", music: { enabled: true, file: "song.mp3" } },
      media: { file: "pic.png", musicFile: "song.mp3" },
    });
    expect(settings.video).toBeNull();
    expect(settings.enabled).toBe(false);
    expect(settings.music).toMatchObject({ enabled: true, tracks: ["song.mp3"] });
    // 缺省的旧键回落插件默认
    expect(settings.music.volume).toBe(0.5);
    expect(settings.music.loop).toBe(true);
  });

  it("用视频的声音：不需要音乐文件也启用", () => {
    const { settings } = mapLegacyImport({
      settings: { enabled: true, kind: "video", file: "abc.mp4", music: { enabled: true, useVideoAudio: true } },
      media: { file: "abc.mp4", musicFile: null },
    });
    expect(settings.music).toMatchObject({ enabled: true, tracks: [], useVideoAudio: true });
    expect(resolveMusicSource(settings)).toEqual({ kind: "videoAudio", video: "abc.mp4" });
  });

  it("文件丢了：对应媒体为空、音乐不启用，missing 原样带出", () => {
    const { settings, missing } = mapLegacyImport({
      ...HANDOVER,
      media: { file: null, musicFile: null },
      missing: ["abc.mp4", "song.mp3"],
    });
    expect(missing).toEqual(["abc.mp4", "song.mp3"]);
    expect(settings.video).toBeNull();
    expect(settings.enabled).toBe(false);
    expect(settings.music.enabled).toBe(false);
  });

  it("越界 / 非法的旧值收回合法域", () => {
    const { settings } = mapLegacyImport({
      settings: {
        kind: "video",
        fit: "stretch",
        opacity: 5,
        glassBlur: 99,
        video: { playbackRate: 10, powerSaver: "eco" },
        music: { enabled: true, volume: -1 },
      },
      media: { file: "abc.mp4", musicFile: "song.mp3" },
    });
    expect(settings).toMatchObject({ fit: "cover", opacity: 1, glassBlur: 24, playbackRate: 2, powerSaver: "auto" });
    expect(settings.music.volume).toBe(0);
  });

  it("垃圾输入不抛错，得到默认设置", () => {
    for (const raw of [null, undefined, 42, "x", [], { settings: "nope" }]) {
      expect(mapLegacyImport(raw).settings).toEqual(DEFAULT_SETTINGS);
    }
  });
});

describe("normalizeSettings", () => {
  it("播放列表去重、去空值", () => {
    const settings = normalizeSettings({ music: { tracks: ["a.mp3", "", null, "a.mp3", "b.mp3"] } });
    expect(settings.music.tracks).toEqual(["a.mp3", "b.mp3"]);
  });
});

function fakeData(initial: Record<string, unknown>) {
  const store = new Map(Object.entries(initial));
  const data: DataLike = {
    get: vi.fn(async (key: string, fallback?: unknown) => (store.has(key) ? store.get(key) : fallback)) as DataLike["get"],
    set: vi.fn(async (key: string, value: unknown) => {
      store.set(key, value);
    }),
  };
  return { data, store };
}

describe("importLegacyOnce", () => {
  const now = () => new Date("2026-12-04T00:00:00Z");

  it("首次：写入映射后的设置并记标记，原文件保留；第二次不再导", async () => {
    const { data, store } = fakeData({ [LEGACY_IMPORT_KEY]: HANDOVER });
    const result = await importLegacyOnce(data, now);
    expect(result.status).toBe("imported");
    expect(store.get("settings")).toMatchObject({ video: "abc.mp4", music: { tracks: ["song.mp3"] } });
    expect(store.get(META_KEY)).toEqual({ legacyImportedAt: "2026-12-04T00:00:00.000Z" });
    expect(store.has(LEGACY_IMPORT_KEY)).toBe(true);

    store.set("settings", { enabled: false });
    expect(await importLegacyOnce(data, now)).toEqual({ status: "already" });
    expect(store.get("settings")).toEqual({ enabled: false });
  });

  it("宿主还没交接：什么都不写，下次再看", async () => {
    const { data, store } = fakeData({});
    expect(await importLegacyOnce(data, now)).toEqual({ status: "none" });
    expect(store.size).toBe(0);
    store.set(LEGACY_IMPORT_KEY, HANDOVER);
    expect((await importLegacyOnce(data, now)).status).toBe("imported");
  });

  it("用户已经配过插件：不覆盖，只记标记", async () => {
    const mine = { enabled: true, video: "mine.mp4" };
    const { data, store } = fakeData({ [LEGACY_IMPORT_KEY]: HANDOVER, settings: mine });
    expect(await importLegacyOnce(data, now)).toEqual({ status: "skipped" });
    expect(store.get("settings")).toBe(mine);
    expect(store.get(META_KEY)).toMatchObject({ legacyImportedAt: expect.any(String) });
  });
});
