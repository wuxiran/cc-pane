// 磁盘快满时的右下角卡片：只问要不要打开「磁盘清理」，自己不扫描也不删除。
import { useEffect, useRef, useState } from "react";
import { HardDrive, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { Button } from "@/components/ui/button";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { checkInterruptGateLive } from "@/lib/interruptGate";
import {
  findLowDisk, isLowDiskReminderDue, setLowDiskReminderEnabled, snoozeLowDiskReminder,
} from "@/lib/lowDiskReminder";
import { diskCleanupService } from "@/services/diskCleanupService";
import { isTauriRuntime } from "@/services/runtime";
import type { DiskVolume } from "@/types/diskCleanup";
import { handleErrorSilent } from "@/utils";
import { formatSize } from "@/utils/format";
import { startVisibleInterval } from "@/utils/visibleInterval";

/** 被闸门挡住（刚启动、弹窗打开、全屏、更新卡在场）时多久再试。 */
const TICK_MS = 30_000;
/** 查一次磁盘后隔多久再查。 */
const CHECK_INTERVAL_MS = 10 * 60_000;

export default function LowDiskNotification() {
  const { t } = useTranslation("settings");
  const [disk, setDisk] = useState<DiskVolume | null>(null);
  const checkedAtRef = useRef(0);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let stopped = false;
    const check = async () => {
      if (!isLowDiskReminderDue()) {
        setDisk(null);
        return;
      }
      // 与更新卡同一套规则：会话在忙也放行（卡片不打断操作），其余时机不合适就等下一轮。
      if (Date.now() - checkedAtRef.current < CHECK_INTERVAL_MS || checkInterruptGateLive("update") !== null) return;
      checkedAtRef.current = Date.now();
      try {
        const volumes = await diskCleanupService.projectVolumes();
        if (!stopped && isLowDiskReminderDue()) setDisk(findLowDisk(volumes));
      } catch (error) {
        handleErrorSilent(error, "check free disk space");
      }
    };
    const stop = startVisibleInterval(() => void check(), TICK_MS);
    return () => {
      stopped = true;
      stop();
    };
  }, []);

  if (!disk) return null;

  const close = (remember: () => void) => {
    remember();
    setDisk(null);
  };
  const title = t("diskCleanup.lowDisk.title", { name: disk.name || disk.mount });
  return (
    <aside
      aria-live="polite"
      aria-label={title}
      data-testid="low-disk-notification"
      className="w-full overflow-hidden rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] shadow-lg motion-safe:animate-in motion-safe:slide-in-from-bottom-2 motion-safe:fade-in"
    >
      <div className="flex items-start gap-3 px-4 pt-4">
        <span className="mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-md bg-[var(--app-active-bg)] text-[var(--app-status-warning)]">
          <HardDrive aria-hidden="true" size={17} />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-[length:var(--text-body)] font-semibold text-[var(--app-text-primary)]">{title}</h2>
          <p className="mt-0.5 text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">
            {t("diskCleanup.lowDisk.body", { free: formatSize(disk.availableBytes) })}
          </p>
        </div>
        <IconTooltipButton label={t("diskCleanup.lowDisk.later")} side="left" onClick={() => close(snoozeLowDiskReminder)}>
          <X aria-hidden="true" size={15} />
        </IconTooltipButton>
      </div>
      <div className="flex flex-wrap items-center gap-2 px-4 pb-4 pt-3">
        <Button
          size="sm"
          onClick={() => {
            close(snoozeLowDiskReminder);
            navigateToSettings({ paneId: "disk-cleanup" });
          }}
        >
          {t("diskCleanup.lowDisk.open")}
        </Button>
        <Button size="sm" variant="secondary" onClick={() => close(snoozeLowDiskReminder)}>{t("diskCleanup.lowDisk.later")}</Button>
        <Button size="sm" variant="ghost" onClick={() => close(() => setLowDiskReminderEnabled(false))}>{t("diskCleanup.lowDisk.never")}</Button>
      </div>
    </aside>
  );
}
