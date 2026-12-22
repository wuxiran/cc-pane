import type { CCChanSettings } from "@/ccchan/types";
import { DEFAULT_CCCHAN_SETTINGS } from "@/stores/useCCChanStore";
import {
  DEFAULT_EXPERIMENTAL_SETTINGS,
  DEFAULT_PERFORMANCE_SETTINGS,
  DEFAULT_PRIVACY_SETTINGS,
} from "@/stores/useSettingsStore";
import type { AppSettings } from "@/types";
import type { SettingsPaneId } from "./settingsRegistry";

export type SettingsDraft = AppSettings & { ccchan: CCChanSettings };

/** 分区整体拥有的存储对象：「恢复本页默认」把这些对象整个重置（借给别的分区的字段除外）。 */
export const SECTION_DRAFT_KEYS: Partial<
  Record<SettingsPaneId, (keyof SettingsDraft)[]>
> = {
  theme: ["theme"],
  general: ["general", "localHistory", "update", "tips"],
  notification: ["notification"],
  "im-bridge": ["im"],
  "web-access": ["webAccess"],
  "background-services": ["orchestrator"],
  "cli-launchers": ["cliLaunchers", "accountDirs"],
  proxy: ["proxy"],
  terminal: ["terminal"],
  performance: ["performance"],
  "quick-terminal": ["quickTerminal"],
  voice: ["voice"],
  ccchan: ["ccchan"],
  shortcuts: ["shortcuts"],
  screenshot: ["screenshot"],
  wallpaper: ["wallpaper"],
  experimental: ["experimental"],
  "agent-chat": ["agentChat"],
  privacy: ["privacy"],
};

type BorrowedFields = Partial<Record<keyof SettingsDraft, readonly string[]>>;

/**
 * 存储位置在别的对象里、UI 却归属本分区的字段（为兼容旧配置不搬存储）。
 * 重置按 UI 归属来：本分区重置这些字段；存储对象的原主分区重置时保留它们。
 */
export const SECTION_BORROWED_FIELDS: Partial<Record<SettingsPaneId, BorrowedFields>> = {
  performance: { terminal: ["lowerSessionPriority", "keepAwakeWhileWorking", "sessionCpuWeight"] },
  terminal: { general: ["showSystemResources"] },
  "terminal-daemon": { terminal: ["daemonEnabled", "daemonOrphanReaperDisabled", "daemonOrphanTtlMinutes"] },
  "ai-defaults": { general: ["defaultCliTool", "agentBrowser"] },
  "advanced-options": { general: ["memoryDbPath", "disableWslUsageScan"] },
};

export function isResettableSettingsPane(paneId: SettingsPaneId): boolean {
  return SECTION_DRAFT_KEYS[paneId] !== undefined || SECTION_BORROWED_FIELDS[paneId] !== undefined;
}

export function createSettingsDraft(value: AppSettings): SettingsDraft {
  const maybeWithCCChan = value as Partial<SettingsDraft>;
  return {
    ...value,
    // Keep even the first edit to legacy settings at the individual switch path.
    orchestrator: {
      ...value.orchestrator,
      background: value.orchestrator?.background ?? {},
    },
    localHistory: {
      enabled: true,
      ...maybeWithCCChan.localHistory,
    },
    update: {
      notifyEnabled: true,
      skippedVersion: null,
      lastNotifiedAt: null,
      ...maybeWithCCChan.update,
    },
    tips: {
      enabled: true,
      lastShownAt: null,
      dismissRun: 0,
      sessionCount: 0,
      ...maybeWithCCChan.tips,
      seen: maybeWithCCChan.tips?.seen ?? [],
      tried: maybeWithCCChan.tips?.tried ?? [],
    },
    experimental: {
      ...DEFAULT_EXPERIMENTAL_SETTINGS,
      ...maybeWithCCChan.experimental,
    },
    performance: {
      ...DEFAULT_PERFORMANCE_SETTINGS,
      ...maybeWithCCChan.performance,
    },
    accountDirs: { clis: { ...maybeWithCCChan.accountDirs?.clis } },
    agentChat: {
      codexForceAcp: false,
      ...maybeWithCCChan.agentChat,
    },
    privacy: {
      ...DEFAULT_PRIVACY_SETTINGS,
      ...maybeWithCCChan.privacy,
    },
    ccchan: {
      ...DEFAULT_CCCHAN_SETTINGS,
      ...maybeWithCCChan.ccchan,
    },
  };
}

function pickFields(source: unknown, fields: readonly string[]): Record<string, unknown> {
  const record = (source ?? {}) as Record<string, unknown>;
  return Object.fromEntries(fields.map((field) => [field, record[field]]));
}

export function resetSettingsSection(
  draft: SettingsDraft,
  defaults: SettingsDraft,
  paneId: SettingsPaneId,
): SettingsDraft {
  const next = { ...draft } as Record<string, unknown>;
  for (const key of SECTION_DRAFT_KEYS[paneId] ?? []) {
    // 借给其他分区的字段保持当前值
    const kept = Object.entries(SECTION_BORROWED_FIELDS)
      .filter(([owner]) => owner !== paneId)
      .flatMap(([, borrowed]) => borrowed?.[key] ?? []);
    next[key] = kept.length > 0
      ? { ...(defaults[key] as object), ...pickFields(draft[key], kept) }
      : defaults[key];
  }
  const borrowed = SECTION_BORROWED_FIELDS[paneId] ?? {};
  for (const [key, fields] of Object.entries(borrowed) as [keyof SettingsDraft, readonly string[]][]) {
    next[key] = { ...(next[key] as object), ...pickFields(defaults[key], fields) };
  }
  return next as unknown as SettingsDraft;
}
