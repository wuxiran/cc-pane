// 设置页「实验性功能」里展示的实验项。为空时该页从侧栏和搜索中隐藏
// （settingsRegistry 的 availability: "experimental"），旧深链落到「性能」页。
// 新增实验项：在这里登记 id，并在 ExperimentalSection 里加对应的 SettingsSwitchRow。
import type { ExperimentalFeatureId } from "@/types";

export const SETTINGS_EXPERIMENTAL_FEATURES: readonly ExperimentalFeatureId[] = [];

export function hasSettingsExperimentalFeatures(): boolean {
  return SETTINGS_EXPERIMENTAL_FEATURES.length > 0;
}
