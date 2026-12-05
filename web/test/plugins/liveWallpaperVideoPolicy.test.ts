// live-wallpaper 插件：视频降级策略与起停条件（移植自内置 wallpaperVideoPolicy 的用例）。
import { describe, expect, it, vi } from "vitest";
import {
  decideVideoPolicy,
  shouldPlayVideo,
  watchBattery,
  type PlaybackInput,
} from "../../../plugins/live-wallpaper/src/videoPolicy";

describe("decideVideoPolicy", () => {
  it("用户强制优先于一切环境信号", () => {
    const harsh = { prefersReducedMotion: true, hardwareConcurrency: 2, battery: { discharging: true, level: 0.1 }, decodeFailed: true };
    expect(decideVideoPolicy("never", harsh)).toEqual({ mode: "video", reason: "user-force-video" });
    expect(decideVideoPolicy("always", {})).toEqual({ mode: "poster", reason: "user-power-saver" });
  });

  it("auto：按 减少动态效果 → 低端设备 → 电池 → 解码失败 的顺序降级", () => {
    expect(decideVideoPolicy("auto", { prefersReducedMotion: true, hardwareConcurrency: 2 }).reason).toBe("reduced-motion");
    expect(decideVideoPolicy("auto", { hardwareConcurrency: 2 }).reason).toBe("low-end-device");
    expect(decideVideoPolicy("auto", { hardwareConcurrency: 8, deviceMemory: 2 }).reason).toBe("low-end-device");
    expect(decideVideoPolicy("auto", { battery: { discharging: true, level: 0.2 } }).reason).toBe("battery-saver");
    expect(decideVideoPolicy("auto", { decodeFailed: true }).reason).toBe("decode-failed");
  });

  it("auto：充电中或电量够、设备内存未知时照常放", () => {
    expect(decideVideoPolicy("auto", { battery: { discharging: false, level: 0.05 } })).toEqual({ mode: "video", reason: "auto-video" });
    expect(decideVideoPolicy("auto", { battery: { discharging: true, level: 0.5 } }).mode).toBe("video");
    expect(decideVideoPolicy("auto", { hardwareConcurrency: 8, deviceMemory: undefined }).mode).toBe("video");
    expect(decideVideoPolicy("auto").mode).toBe("video");
  });
});

describe("shouldPlayVideo", () => {
  const visible: PlaybackInput = {
    autoplay: true,
    pauseWhenUnfocused: true,
    viewMode: "panes",
    documentHidden: false,
    windowFocused: true,
    covered: false,
  };

  it("可见、有焦点、没被挡住时播", () => {
    expect(shouldPlayVideo(visible)).toBe(true);
    // orchestration 是分屏的兼容态，背景照样可见
    expect(shouldPlayVideo({ ...visible, viewMode: "orchestration" })).toBe(true);
  });

  it.each([
    ["关了自动播放", { autoplay: false }],
    ["切到别的全屏视图", { viewMode: "home" }],
    ["切到插件全屏视图", { viewMode: "plugin:live-wallpaper:main" }],
    ["窗口隐藏", { documentHidden: true }],
    ["浅色终端垫层完全挡住", { covered: true }],
    ["失焦且设置了失焦暂停", { windowFocused: false }],
  ] as const)("%s → 暂停", (_label, patch) => {
    expect(shouldPlayVideo({ ...visible, ...patch })).toBe(false);
  });

  it("失焦但没开失焦暂停：继续播；窗口隐藏仍一律暂停", () => {
    expect(shouldPlayVideo({ ...visible, pauseWhenUnfocused: false, windowFocused: false })).toBe(true);
    expect(shouldPlayVideo({ ...visible, pauseWhenUnfocused: false, documentHidden: true })).toBe(false);
  });
});

describe("watchBattery", () => {
  it("没有 getBattery 时报 null", () => {
    const onChange = vi.fn();
    watchBattery(onChange, {} as Navigator);
    expect(onChange).toHaveBeenCalledWith(null);
  });

  it("报当前电池状态，充放电变化时再报，取消后不再报", async () => {
    const battery = Object.assign(new EventTarget(), { charging: false, level: 0.2 });
    const onChange = vi.fn();
    const stop = watchBattery(onChange, { getBattery: () => Promise.resolve(battery) } as unknown as Navigator);
    await Promise.resolve();
    await Promise.resolve();
    expect(onChange).toHaveBeenLastCalledWith({ discharging: true, level: 0.2 });
    battery.charging = true;
    battery.dispatchEvent(new Event("chargingchange"));
    expect(onChange).toHaveBeenLastCalledWith({ discharging: false, level: 0.2 });
    stop();
    battery.level = 0.9;
    battery.dispatchEvent(new Event("levelchange"));
    expect(onChange).toHaveBeenCalledTimes(2);
  });
});
