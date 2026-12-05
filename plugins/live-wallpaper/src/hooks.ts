import { useEffect, useState, useSyncExternalStore } from "react";
import type { MusicState } from "./musicController";
import type { Runtime } from "./runtime";
import type { LiveWallpaperSettings } from "./settings";
import { watchBattery, type VideoPolicyEnvironment } from "./videoPolicy";

export function useSettings(runtime: Runtime): LiveWallpaperSettings {
  return useSyncExternalStore(runtime.settings.subscribe, runtime.settings.get);
}

export function useMusicState(runtime: Runtime): MusicState {
  return useSyncExternalStore(runtime.music.subscribe, runtime.music.getState);
}

/** 媒体名 → 地址（解析中 / 失败为 null）。 */
export function useMediaUrl(runtime: Runtime, name: string | null): string | null {
  const url = useSyncExternalStore(runtime.urls.subscribe, () => runtime.urls.get(name));
  useEffect(() => {
    if (name) void runtime.urls.resolve(name);
  }, [runtime, name]);
  return url;
}

function subscribeVisibility(fn: () => void): () => void {
  document.addEventListener("visibilitychange", fn);
  return () => document.removeEventListener("visibilitychange", fn);
}

export function useDocumentHidden(): boolean {
  return useSyncExternalStore(subscribeVisibility, () => document.visibilityState === "hidden");
}

/** 只在需要时（省电策略为 auto）盯电池。 */
export function useBattery(enabled: boolean): VideoPolicyEnvironment["battery"] {
  const [battery, setBattery] = useState<VideoPolicyEnvironment["battery"]>(null);
  useEffect(() => {
    if (!enabled) {
      setBattery(null);
      return;
    }
    return watchBattery(setBattery);
  }, [enabled]);
  return battery;
}
