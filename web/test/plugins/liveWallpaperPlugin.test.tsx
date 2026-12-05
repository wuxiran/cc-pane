// live-wallpaper 插件整体：用假宿主激活，验证背景层起停、面板半透明请求、状态栏按钮与旧设置导入。
import { act, fireEvent, render, screen } from "@testing-library/react";
import * as React from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ComponentType } from "react";
import type { PluginHost } from "../../../plugins/types/host";
import { activate } from "../../../plugins/live-wallpaper/src/index";

type Listener = () => void;

function createFakeHost(initialData: Record<string, unknown>) {
  const data = new Map(Object.entries(initialData));
  const dataListeners = new Map<string, Set<Listener>>();
  const slots = new Map<string, ComponentType<object>>();
  let settingsPanel: ComponentType<object> | null = null;
  const env = { viewMode: "panes", focused: true, visible: true, covered: false, reducedMotion: false };
  const envListeners = new Set<Listener>();
  const focusListeners = new Set<(focused: boolean) => void>();
  const useEnv = <T,>(pick: () => T) =>
    React.useSyncExternalStore(
      (fn) => {
        envListeners.add(fn);
        return () => envListeners.delete(fn);
      },
      pick,
    );
  const appearance = { isDark: true, reducedMotion: false, animationIntensity: "full" as const, themeId: "dark" };
  const reducedAppearance = { ...appearance, reducedMotion: true };

  const host = {
    id: "live-wallpaper",
    version: "1.0.0",
    apiVersion: 2,
    register: vi.fn((slot: string, component: ComponentType<object>) => {
      slots.set(slot, component);
      return () => slots.delete(slot);
    }),
    settings: vi.fn((component: ComponentType<object>) => {
      settingsPanel = component;
      return () => {};
    }),
    data: {
      get: vi.fn(async (key: string, fallback?: unknown) => (data.has(key) ? structuredClone(data.get(key)) : fallback)),
      set: vi.fn(async (key: string, value: unknown) => {
        data.set(key, structuredClone(value));
        dataListeners.get(key)?.forEach((fn) => fn());
      }),
      subscribe: (key: string, fn: Listener) => {
        const set = dataListeners.get(key) ?? new Set();
        set.add(fn);
        dataListeners.set(key, set);
        return () => set.delete(fn);
      },
    },
    media: {
      urlAsync: vi.fn(async (name: string) => `asset://media/${name}`),
      remove: vi.fn(async () => true),
      import: vi.fn(),
    },
    files: { pick: vi.fn(async () => []) },
    backdrop: {
      set: vi.fn(),
      useCovered: () => useEnv(() => env.covered),
    },
    app: {
      useViewMode: () => useEnv(() => env.viewMode),
      useWindowFocused: () => useEnv(() => env.focused),
      useWindowVisible: () => useEnv(() => env.visible),
      onWindowFocusChange: (fn: (focused: boolean) => void) => {
        focusListeners.add(fn);
        return () => focusListeners.delete(fn);
      },
    },
    appearance: { use: () => useEnv(() => (env.reducedMotion ? reducedAppearance : appearance)) },
    notify: vi.fn(),
    useLang: () => "zh",
    t: (zh: string) => zh,
  } as unknown as PluginHost;

  const setEnv = (patch: Partial<typeof env>) => {
    Object.assign(env, patch);
    envListeners.forEach((fn) => fn());
    if (patch.focused !== undefined) focusListeners.forEach((fn) => fn(env.focused));
  };

  return { host, data, slots, setEnv, panel: () => settingsPanel };
}

const VIDEO_SETTINGS = {
  enabled: true,
  video: "clip.mp4",
  powerSaver: "never",
  music: { enabled: true, tracks: ["a.mp3", "b.mp3"], autoplay: false },
};

async function settle() {
  await act(async () => {
    for (let i = 0; i < 10; i++) await Promise.resolve();
  });
}

describe("live-wallpaper 插件", () => {
  let play: ReturnType<typeof vi.spyOn>;
  let pause: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
    pause = vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    vi.spyOn(HTMLMediaElement.prototype, "load").mockImplementation(() => {});
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("视频壁纸：静音循环播放，挡住 / 切走 / 失焦时暂停；面板半透明", async () => {
    const fake = createFakeHost({ settings: VIDEO_SETTINGS });
    const dispose = await activate(fake.host);
    await settle();
    expect(fake.host.backdrop.set).toHaveBeenLastCalledWith({ glassBlur: 8, terminalOpacity: 0.85 });

    const Background = fake.slots.get("app.background")!;
    const { container } = render(<Background />);
    await settle();
    const video = container.querySelector("video")!;
    expect(video).not.toBeNull();
    expect(video.muted).toBe(true);
    expect(video.loop).toBe(true);
    expect(video.getAttribute("src")).toBe("asset://media/clip.mp4");
    expect(play).toHaveBeenCalled();

    pause.mockClear();
    act(() => fake.setEnv({ covered: true }));
    expect(pause).toHaveBeenCalled();

    play.mockClear();
    act(() => fake.setEnv({ covered: false }));
    expect(play).toHaveBeenCalled();

    pause.mockClear();
    act(() => fake.setEnv({ viewMode: "home" }));
    expect(pause).toHaveBeenCalled();
    act(() => fake.setEnv({ viewMode: "panes" }));

    pause.mockClear();
    act(() => fake.setEnv({ visible: false }));
    expect(pause).toHaveBeenCalled();
    act(() => fake.setEnv({ visible: true }));

    pause.mockClear();
    act(() => fake.setEnv({ focused: false }));
    expect(pause).toHaveBeenCalled();

    if (typeof dispose === "function") dispose();
    expect(fake.host.backdrop.set).toHaveBeenLastCalledWith(null);
  });

  it("系统减少动态效果（省电策略 auto）：不放视频，只留压暗层", async () => {
    const fake = createFakeHost({ settings: { ...VIDEO_SETTINGS, powerSaver: "auto" } });
    fake.setEnv({ reducedMotion: true });
    await activate(fake.host);
    await settle();
    const Background = fake.slots.get("app.background")!;
    const { container } = render(<Background />);
    await settle();
    expect(container.querySelector("video")).toBeNull();
    expect(container.querySelector("[data-policy='reduced-motion']")).not.toBeNull();
  });

  it("没配视频：背景层不渲染，也不要求面板半透明", async () => {
    const fake = createFakeHost({});
    await activate(fake.host);
    await settle();
    const Background = fake.slots.get("app.background")!;
    const { container } = render(<Background />);
    expect(container.innerHTML).toBe("");
    expect(fake.host.backdrop.set).toHaveBeenLastCalledWith(null);
  });

  it("状态栏：播放 / 暂停与下一首", async () => {
    const fake = createFakeHost({ settings: VIDEO_SETTINGS });
    await activate(fake.host);
    await settle();
    const Status = fake.slots.get("statusbar.item")!;
    render(<Status />);
    await settle();
    play.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "播放背景音乐" }));
    await settle();
    expect(play).toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "暂停背景音乐" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "下一首" }));
    await settle();
    expect(screen.getByRole("button", { name: "暂停背景音乐" }).getAttribute("title")).toContain("b");
  });

  it("首次启用导入旧设置并提示；设置面板显示导入的播放列表", async () => {
    const fake = createFakeHost({
      "legacy-import": {
        settings: { enabled: true, kind: "video", file: "old.mp4", music: { enabled: true, file: "old-song.mp3", volume: 0.3 } },
        media: { file: "old.mp4", musicFile: "old-song.mp3" },
        missing: [],
      },
    });
    await activate(fake.host);
    await settle();
    expect(fake.data.get("settings")).toMatchObject({ enabled: true, video: "old.mp4", music: { tracks: ["old-song.mp3"], volume: 0.3 } });
    expect(fake.data.get("meta")).toMatchObject({ legacyImportedAt: expect.any(String) });
    expect(fake.host.notify).toHaveBeenCalledWith(expect.stringContaining("已导入"), "success");

    const Panel = fake.panel()!;
    render(<Panel />);
    await settle();
    expect(screen.getByText("old-song")).toBeTruthy();
  });

  it("设置面板：终端底色浓度透传给 host.backdrop.set", async () => {
    const fake = createFakeHost({ settings: VIDEO_SETTINGS });
    await activate(fake.host);
    await settle();
    const Panel = fake.panel()!;
    render(<Panel />);
    await settle();
    const slider = screen.getByLabelText(/终端底色浓度/) as HTMLInputElement;
    expect(slider.value).toBe("0.85");
    fireEvent.change(slider, { target: { value: "0.4" } });
    await settle();
    expect(fake.data.get("settings")).toMatchObject({ terminalOpacity: 0.4 });
    expect(fake.host.backdrop.set).toHaveBeenLastCalledWith({ glassBlur: 8, terminalOpacity: 0.4 });
  });

  it("设置面板：移除播放列表里的曲目会删掉不再引用的媒体文件", async () => {
    const fake = createFakeHost({ settings: VIDEO_SETTINGS });
    await activate(fake.host);
    await settle();
    const Panel = fake.panel()!;
    render(<Panel />);
    await settle();
    fireEvent.click(screen.getAllByRole("button", { name: "移除" })[0]);
    await settle();
    expect(fake.data.get("settings")).toMatchObject({ music: { tracks: ["b.mp3"] } });
    expect(fake.host.media.remove).toHaveBeenCalledWith("a.mp3");
  });
});
