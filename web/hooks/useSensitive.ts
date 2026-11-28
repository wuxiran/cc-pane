// 截图隐藏账号：所有「能认出我是谁」的显示点都经这里打码（规则见 @/lib/sensitiveText）。
// 设置没加载 / 开关关着时原样返回。
import { useCallback } from "react";
// 经 @/stores 入口取 store：显示组件可能是第一个碰到设置 store 的模块，直接引
// useSettingsStore 会先于 stores/index 初始化，触发 useWallpaperStore 的循环依赖。
import { useSettingsStore } from "@/stores";
import { maskSensitive, type SensitiveKind } from "@/lib/sensitiveText";

export type SensitiveMasker = (value: string | null | undefined, kind?: SensitiveKind, ordinal?: number) => string;

/** 「截图隐藏账号」是否开着。 */
export function useHideAccounts(): boolean {
  return useSettingsStore((state) => state.settings?.privacy?.hideAccounts === true);
}

/** 给字符串场景（title、aria-label、i18n 插值）用的打码函数。 */
export function useSensitive(): SensitiveMasker {
  const hidden = useHideAccounts();
  return useCallback<SensitiveMasker>(
    (value, kind = "text", ordinal) => (hidden ? maskSensitive(value, kind, ordinal) : value ?? ""),
    [hidden],
  );
}
