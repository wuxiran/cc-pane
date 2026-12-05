// 主区壁纸层：只画静态图片（视频 / 音乐已移到 live-wallpaper 插件，行为测试在
// web/test/plugins/liveWallpaper*.test.ts）。
import { render } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import MainWallpaperLayer from "./MainWallpaperLayer";
import type { WallpaperSettings } from "@/types";

const wallpaperState = vi.hoisted(() => ({
  resolved: null as WallpaperSettings | null,
  assetUrl: null as string | null,
}));

vi.mock("@/stores/useWallpaperStore", () => ({
  useWallpaperStore: (selector: (s: typeof wallpaperState) => unknown) =>
    selector(wallpaperState),
}));
vi.mock("@/services/runtime", () => ({ isTauriRuntime: () => true }));

const IMAGE: WallpaperSettings = {
  enabled: true,
  kind: "image",
  file: "wallpaper.png",
  fit: "cover",
  opacity: 0.8,
  blur: 0,
  dim: 0.3,
  terminalOpacity: 1,
  glassBlur: 0,
};

describe("MainWallpaperLayer", () => {
  beforeEach(() => {
    wallpaperState.resolved = IMAGE;
    wallpaperState.assetUrl = "asset://wallpaper.png";
  });

  it("图片壁纸：画背景图和压暗层，不渲染 video", () => {
    const { container } = render(<MainWallpaperLayer />);
    const layer = container.querySelector("[data-wallpaper-layer]");
    expect(layer).not.toBeNull();
    expect(container.innerHTML).toContain("asset://wallpaper.png");
    expect(container.querySelector("video")).toBeNull();
  });

  it("未激活（没解析出地址）时不渲染", () => {
    wallpaperState.assetUrl = null;
    const { container } = render(<MainWallpaperLayer />);
    expect(container.querySelector("[data-wallpaper-layer]")).toBeNull();
  });

  it("老配置的 kind=video 不画任何媒体", () => {
    wallpaperState.resolved = { ...IMAGE, kind: "none" };
    const { container } = render(<MainWallpaperLayer />);
    expect(container.querySelector("video")).toBeNull();
    expect(container.innerHTML).not.toContain("background-image");
  });
});
