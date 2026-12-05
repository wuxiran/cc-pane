// 官方插件 canvas-effects：设置默认值、容错与实际动画强度。
import { describe, expect, it } from "vitest";
import { DEFAULT_SETTINGS, effectiveIntensity, normalizeSettings } from "../../../plugins/canvas-effects/src/settings";

describe("canvas-effects settings", () => {
  it("defaults to everything on at full intensity", () => {
    expect(DEFAULT_SETTINGS).toEqual({
      enabled: true,
      intensity: "full",
      showPipes: true,
      ambientFlow: true,
      showLabels: true,
      paneOutline: true,
      connectPreview: true,
      statusbarToggle: true,
    });
    expect(Object.isFrozen(DEFAULT_SETTINGS)).toBe(true);
    expect(normalizeSettings(undefined)).toEqual(DEFAULT_SETTINGS);
    expect(normalizeSettings("garbage")).toEqual(DEFAULT_SETTINGS);
  });

  it("keeps valid stored values and replaces invalid ones", () => {
    const settings = normalizeSettings({ enabled: false, intensity: "turbo", ambientFlow: "no", showLabels: false, extra: 1 });
    expect(settings).toEqual({ ...DEFAULT_SETTINGS, enabled: false, showLabels: false });
    expect(normalizeSettings({ intensity: "reduced" }).intensity).toBe("reduced");
  });

  it("takes the lower of plugin and host intensity, capped by reduced motion", () => {
    expect(effectiveIntensity("full", { reducedMotion: false, animationIntensity: "full" })).toBe("full");
    expect(effectiveIntensity("full", { reducedMotion: true, animationIntensity: "full" })).toBe("reduced");
    expect(effectiveIntensity("full", { reducedMotion: false, animationIntensity: "off" })).toBe("off");
    expect(effectiveIntensity("reduced", { reducedMotion: false })).toBe("reduced");
    expect(effectiveIntensity("off", { reducedMotion: true, animationIntensity: "full" })).toBe("off");
  });
});
