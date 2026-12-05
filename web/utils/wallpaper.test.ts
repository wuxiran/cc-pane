import { describe, it, expect } from "vitest";
import {
  DEFAULT_WALLPAPER,
  clampWallpaper,
  resolveWallpaper,
} from "./wallpaper";
import type { WallpaperSettings } from "@/types";

function enabledGlobal(partial: Partial<WallpaperSettings> = {}): WallpaperSettings {
  return {
    ...DEFAULT_WALLPAPER,
    enabled: true,
    kind: "image",
    file: "global.png",
    ...partial,
  };
}

describe("resolveWallpaper", () => {
  it("off 覆盖：无论全局如何都返回 null", () => {
    expect(resolveWallpaper(enabledGlobal(), { mode: "off" })).toBeNull();
    expect(resolveWallpaper(null, { mode: "off" })).toBeNull();
  });

  it("inherit / 未设 override：全局启用则返回全局，未启用返回 null", () => {
    const global = enabledGlobal();
    expect(resolveWallpaper(global, { mode: "inherit" })?.file).toBe("global.png");
    expect(resolveWallpaper(global, null)?.file).toBe("global.png");
    expect(resolveWallpaper({ ...global, enabled: false }, null)).toBeNull();
    expect(resolveWallpaper(null, null)).toBeNull();
  });

  it("custom：以全局为底逐字段浅覆盖，未设字段回落全局", () => {
    const global = enabledGlobal({ dim: 0.5, blur: 8 });
    const resolved = resolveWallpaper(global, {
      mode: "custom",
      config: { file: "ws.png", dim: 0.2 },
    });
    expect(resolved?.file).toBe("ws.png");
    expect(resolved?.dim).toBe(0.2);
    // 未设字段回落全局
    expect(resolved?.blur).toBe(8);
    expect(resolved?.kind).toBe("image");
  });

  it("custom：老 workspace.json 里的 video/music 覆盖（已移到插件）被丢掉，不影响图片壁纸", () => {
    const legacy = { dim: 0.2, video: { playbackRate: 0.5 }, music: { volume: 0.1 } };
    const resolved = resolveWallpaper(enabledGlobal(), {
      mode: "custom",
      config: legacy as never,
    });
    expect(resolved?.dim).toBe(0.2);
    expect(resolved).not.toHaveProperty("video");
    expect(resolved).not.toHaveProperty("music");
  });

  it("老配置的 kind=video（已移到 live-wallpaper 插件）按没有壁纸处理", () => {
    const resolved = resolveWallpaper(
      enabledGlobal({ kind: "video" as never, file: "clip.mp4" }),
      null,
    );
    expect(resolved?.kind).toBe("none");
  });

  it("custom：滑杆类参数（透明度/模糊/暗化/终端不透明度）可整套覆盖", () => {
    const global = enabledGlobal({
      opacity: 1,
      blur: 0,
      dim: 0.35,
      terminalOpacity: 0.85,
    });
    const resolved = resolveWallpaper(global, {
      mode: "custom",
      config: { opacity: 0.6, blur: 20, dim: 0.7, terminalOpacity: 0.4 },
    });
    expect(resolved?.opacity).toBe(0.6);
    expect(resolved?.blur).toBe(20);
    expect(resolved?.dim).toBe(0.7);
    expect(resolved?.terminalOpacity).toBe(0.4);
  });

  it("glassBlur 默认 0：壁纸之上不叠面板玻璃模糊（否则视频被糊没）", () => {
    expect(DEFAULT_WALLPAPER.glassBlur).toBe(0);
    const resolved = resolveWallpaper(enabledGlobal(), null);
    expect(resolved?.glassBlur).toBe(0);
  });

  it("custom：glassBlur 可按工作空间覆盖", () => {
    const global = enabledGlobal({ glassBlur: 0 });
    const resolved = resolveWallpaper(global, { mode: "custom", config: { glassBlur: 8 } });
    expect(resolved?.glassBlur).toBe(8);
  });

  it("custom：只覆盖部分滑杆时，其余滑杆仍回落全局", () => {
    const global = enabledGlobal({ opacity: 0.9, blur: 6, dim: 0.5, terminalOpacity: 0.7 });
    const resolved = resolveWallpaper(global, { mode: "custom", config: { blur: 30 } });
    expect(resolved?.blur).toBe(30);
    expect(resolved?.opacity).toBe(0.9);
    expect(resolved?.dim).toBe(0.5);
    expect(resolved?.terminalOpacity).toBe(0.7);
  });

  it("custom：覆盖值同样被收敛到合法域", () => {
    const global = enabledGlobal();
    const resolved = resolveWallpaper(global, {
      mode: "custom",
      config: { dim: 5, blur: -10 },
    });
    expect(resolved?.dim).toBe(0.9);
    expect(resolved?.blur).toBe(0);
  });

  it("custom 可以在全局关闭时单独启用壁纸", () => {
    const global = { ...enabledGlobal(), enabled: false };
    const resolved = resolveWallpaper(global, {
      mode: "custom",
      config: { enabled: true, file: "ws.png" },
    });
    expect(resolved?.file).toBe("ws.png");
  });

  it("custom 合并后仍未启用则返回 null", () => {
    const global = { ...enabledGlobal(), enabled: false };
    expect(resolveWallpaper(global, { mode: "custom", config: { dim: 0.1 } })).toBeNull();
  });
});

describe("clampWallpaper", () => {
  it("数值收敛到合法域", () => {
    const clamped = clampWallpaper({
      ...enabledGlobal(),
      opacity: 5,
      blur: -3,
      dim: 2,
      terminalOpacity: -1,
      glassBlur: 999,
    });
    expect(clamped.opacity).toBe(1);
    expect(clamped.blur).toBe(0);
    expect(clamped.dim).toBe(0.9);
    expect(clamped.terminalOpacity).toBe(0);
    expect(clamped.glassBlur).toBe(24);
  });

  it("terminalOpacity=0 是合法的全透明（字直接浮在壁纸上）", () => {
    const clamped = clampWallpaper({ ...enabledGlobal(), terminalOpacity: 0 });
    expect(clamped.terminalOpacity).toBe(0);
  });

  it("非法枚举与非数值回落默认", () => {
    const clamped = clampWallpaper({
      ...enabledGlobal(),
      kind: "gif" as never,
      fit: "stretch" as never,
      opacity: Number.NaN,
    });
    expect(clamped.kind).toBe("none");
    expect(clamped.fit).toBe("cover");
    expect(clamped.opacity).toBe(1);
  });
});
