import { useMemo } from "react";
import type { PluginHost } from "../../types/host";
import { DEFAULT_SETTINGS, normalizeSettings, SETTINGS_KEY, type CanvasEffectsSettings } from "./settings";

export type UseSettings = () => CanvasEffectsSettings;

export interface SettingsApi {
  use: UseSettings;
  get(): CanvasEffectsSettings;
  update(patch: Partial<CanvasEffectsSettings>): void;
}

export function createSettingsApi(host: PluginHost): SettingsApi {
  const get = () => normalizeSettings(host.storage.get(SETTINGS_KEY, DEFAULT_SETTINGS));
  return {
    // fallback 用模块级常量：storage.use 走 useSyncExternalStore，快照要稳定
    use: () => {
      const raw = host.storage.use<unknown>(SETTINGS_KEY, DEFAULT_SETTINGS);
      return useMemo(() => normalizeSettings(raw), [raw]);
    },
    get,
    update(patch) {
      host.storage.set(SETTINGS_KEY, { ...get(), ...patch });
    },
  };
}
