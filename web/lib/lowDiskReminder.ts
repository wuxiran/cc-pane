// 「磁盘快满了」提醒的判定与用户选择。存 localStorage：主窗口弹卡片、设置窗口放开关，两边同源共用。
import type { DiskVolume } from "@/types/diskCleanup";

const KEY = "cc-panes.low-disk-reminder";
const GB = 1024 ** 3;
export const LOW_DISK_SNOOZE_MS = 3 * 24 * 60 * 60 * 1000;

interface ReminderChoice {
  enabled: boolean;
  snoozedUntil: number;
}

function read(): ReminderChoice {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<ReminderChoice> | null;
    return { enabled: value?.enabled !== false, snoozedUntil: Number(value?.snoozedUntil) || 0 };
  } catch {
    return { enabled: true, snoozedUntil: 0 };
  }
}

const write = (choice: ReminderChoice) => localStorage.setItem(KEY, JSON.stringify(choice));

export const isLowDiskReminderEnabled = () => read().enabled;
/** 重新打开时清掉暂停期，马上恢复提醒。 */
export const setLowDiskReminderEnabled = (enabled: boolean) => write({ enabled, snoozedUntil: 0 });
export const snoozeLowDiskReminder = (now = Date.now()) => write({ ...read(), snoozedUntil: now + LOW_DISK_SNOOZE_MS });

export function isLowDiskReminderDue(now = Date.now()): boolean {
  const { enabled, snoozedUntil } = read();
  return enabled && now >= snoozedUntil;
}

/** 剩余不足 20 GB 才算快满；小盘按 10% 算，免得一直提醒。返回最紧张的那块。 */
export function findLowDisk(volumes: readonly DiskVolume[]): DiskVolume | null {
  return volumes
    .filter(({ totalBytes, availableBytes }) => totalBytes > 0 && availableBytes < Math.min(20 * GB, totalBytes * 0.1))
    .sort((a, b) => a.availableBytes - b.availableBytes)[0] ?? null;
}
