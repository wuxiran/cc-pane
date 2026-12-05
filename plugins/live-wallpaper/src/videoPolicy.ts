// 视频壁纸播放策略，移植自内置版 web/utils/wallpaperVideoPolicy.ts + MainWallpaperLayer 的起停条件。
// 两层：
// 1. decideVideoPolicy：要不要放视频（否则只留压暗层，"poster"）。判定顺序先硬后软：
//    用户强制 → 系统减少动态效果 → 低端设备 → 电池低 → 解码失败 → 默认放。
// 2. shouldPlayVideo：放视频时此刻该播还是暂停——窗口隐藏、看不见分屏、被浅色终端垫层挡住、
//    （按设置）窗口失焦时暂停。
// 环境全部可注入，便于单测。
import type { PowerSaver } from "./settings";

export interface VideoPolicy {
  mode: "video" | "poster";
  reason: string;
}

export interface VideoPolicyEnvironment {
  prefersReducedMotion?: boolean;
  hardwareConcurrency?: number;
  /** navigator.deviceMemory（GB；部分平台没有，不作为降级依据） */
  deviceMemory?: number;
  battery?: { discharging: boolean; level: number } | null;
  /** 视频 onerror / 编码不支持 */
  decodeFailed?: boolean;
}

export function decideVideoPolicy(powerSaver: PowerSaver, env: VideoPolicyEnvironment = {}): VideoPolicy {
  if (powerSaver === "never") return { mode: "video", reason: "user-force-video" };
  if (powerSaver === "always") return { mode: "poster", reason: "user-power-saver" };
  if (env.prefersReducedMotion) return { mode: "poster", reason: "reduced-motion" };
  if (
    (env.hardwareConcurrency !== undefined && env.hardwareConcurrency < 4) ||
    (env.deviceMemory !== undefined && env.deviceMemory < 4)
  ) {
    return { mode: "poster", reason: "low-end-device" };
  }
  if (env.battery && env.battery.discharging && env.battery.level < 0.3) {
    return { mode: "poster", reason: "battery-saver" };
  }
  if (env.decodeFailed) return { mode: "poster", reason: "decode-failed" };
  return { mode: "video", reason: "auto-video" };
}

export interface PlaybackInput {
  autoplay: boolean;
  pauseWhenUnfocused: boolean;
  /** host.app.useViewMode() */
  viewMode: string;
  /** document.visibilityState === "hidden"（最小化、切到别的桌面） */
  documentHidden: boolean;
  /** host.app.useWindowFocused() */
  windowFocused: boolean;
  /** host.backdrop.useCovered()：浅色终端垫层把背景完全挡住 */
  covered: boolean;
}

/** 分屏区（背景层所在）是否在显示。orchestration 是分屏的兼容态，背景照样可见。 */
export function panesVisible(viewMode: string): boolean {
  return viewMode === "panes" || viewMode === "orchestration";
}

export function shouldPlayVideo(input: PlaybackInput): boolean {
  return (
    input.autoplay &&
    panesVisible(input.viewMode) &&
    !input.documentHidden &&
    !input.covered &&
    (!input.pauseWhenUnfocused || input.windowFocused)
  );
}

interface BatteryManagerLike extends EventTarget {
  charging: boolean;
  level: number;
}

type NavigatorLike = Navigator & {
  deviceMemory?: number;
  getBattery?: () => Promise<BatteryManagerLike>;
};

/** 硬件信息（同步部分）。 */
export function collectDeviceEnvironment(nav: NavigatorLike | undefined = globalThis.navigator as NavigatorLike | undefined): VideoPolicyEnvironment {
  if (!nav) return {};
  return { hardwareConcurrency: nav.hardwareConcurrency, deviceMemory: nav.deviceMemory };
}

/**
 * 盯电池状态：先报一次，充放电 / 电量变化时再报。getBattery 不可用或失败时报 null。
 * 返回取消函数。
 */
export function watchBattery(
  onChange: (battery: VideoPolicyEnvironment["battery"]) => void,
  nav: NavigatorLike | undefined = globalThis.navigator as NavigatorLike | undefined,
): () => void {
  let cancelled = false;
  let manager: BatteryManagerLike | null = null;
  const report = () => {
    if (!cancelled && manager) onChange({ discharging: !manager.charging, level: manager.level });
  };
  if (typeof nav?.getBattery !== "function") {
    onChange(null);
    return () => {};
  }
  nav.getBattery.call(nav).then(
    (battery) => {
      if (cancelled) return;
      manager = battery;
      report();
      battery.addEventListener?.("chargingchange", report);
      battery.addEventListener?.("levelchange", report);
    },
    () => {
      if (!cancelled) onChange(null);
    },
  );
  return () => {
    cancelled = true;
    manager?.removeEventListener?.("chargingchange", report);
    manager?.removeEventListener?.("levelchange", report);
  };
}
