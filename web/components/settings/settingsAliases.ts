// 设置深链兼容：旧版本、窗口 URL（?pane=&section=）和外部调用里可能残留的旧 pane id /
// 已搬家的 section id，在这里映射到新位置。navigateToSettings 的所有入口最终都经
// SettingsPanel 的导航监听调用 resolveSettingsTarget。
import type { SettingsPaneId } from "./settingsPaneIds";

export interface SettingsTargetInput {
  paneId: string;
  targetSectionId?: string;
}

export interface ResolvedSettingsTarget {
  paneId: SettingsPaneId;
  targetSectionId?: string;
}

/**
 * 已下线或拆分的 pane id → 新落点。值为 null 表示该页已移出设置（如使用统计改到
 * 状态栏弹窗），导航时什么都不做。
 */
export const SETTINGS_PANE_ALIASES: Readonly<Record<string, ResolvedSettingsTarget | null>> = {
  // 使用统计整页移出设置：状态栏「更多」改开 UsageStatsDialog。
  "usage-stats": null,
  // 实验性功能页没有实验项时隐藏，原来同页的「性能记录」搬到 性能 页。
  experimental: { paneId: "performance-records" },
  // 旧「系统」页 / 「设备与访问」页的页级 id（曾被当成 pane id 使用）。
  system: { paneId: "proxy" },
  devices: { paneId: "web-access" },
};

/**
 * 从原 pane 搬到别的 pane 的 section id。section id 本身保持不变（搜索锚点、高亮都靠它），
 * 只需要把 pane 改成它现在所在的分区。
 */
export const SETTINGS_SECTION_HOMES: Readonly<Record<string, SettingsPaneId>> = {
  // 设备与访问 → 后台服务
  "web-access-mcp": "background-services",
  "web-access-orchestrator": "background-services",
  "web-access-background": "background-services",
  "web-access-background-controls": "background-services",
  // 常规页尾的「高级设置」段 → 性能 页「其他高级选项」
  "general-advanced": "advanced-options",
};

/** 旧 section id 改名的情况（pane 根锚点跟着 pane id 走）。 */
const SECTION_RENAMES: Readonly<Record<string, string>> = {
  "general-advanced": "advanced-options-root",
};

export function resolveSettingsTarget(
  target: SettingsTargetInput,
  isKnownPane: (paneId: string) => boolean,
): ResolvedSettingsTarget | null {
  const section = target.targetSectionId;
  const sectionHome = section ? SETTINGS_SECTION_HOMES[section] : undefined;
  if (sectionHome && isKnownPane(sectionHome)) {
    return { paneId: sectionHome, targetSectionId: SECTION_RENAMES[section!] ?? section };
  }
  if (isKnownPane(target.paneId)) {
    return { paneId: target.paneId as SettingsPaneId, targetSectionId: section };
  }
  if (!(target.paneId in SETTINGS_PANE_ALIASES)) return null;
  const alias = SETTINGS_PANE_ALIASES[target.paneId];
  if (!alias || !isKnownPane(alias.paneId)) return null;
  // 旧 pane 的根锚点（`${old}-root`）在新 pane 里不存在，换成新 pane 的根锚点。
  const staleRoot = !section || section === `${target.paneId}-root`;
  return {
    paneId: alias.paneId,
    targetSectionId: staleRoot ? alias.targetSectionId : section,
  };
}
