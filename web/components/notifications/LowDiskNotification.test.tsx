import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { TooltipProvider } from "@/components/ui/tooltip";
import { checkInterruptGateLive } from "@/lib/interruptGate";
import { findLowDisk, isLowDiskReminderEnabled, LOW_DISK_SNOOZE_MS, setLowDiskReminderEnabled } from "@/lib/lowDiskReminder";
import { diskCleanupService } from "@/services/diskCleanupService";
import LowDiskNotification from "./LowDiskNotification";

vi.mock("@/services/runtime", async (load) => ({ ...(await load<object>()), isTauriRuntime: () => true }));
vi.mock("@/services/diskCleanupService", () => ({ diskCleanupService: { projectVolumes: vi.fn() } }));
vi.mock("@/components/settings/settingsNavigation", () => ({ navigateToSettings: vi.fn() }));
vi.mock("@/lib/interruptGate", () => ({ checkInterruptGateLive: vi.fn() }));

const GB = 1024 ** 3;
const disk = (name: string, freeGb: number, totalGb: number) =>
  ({ mount: `/${name}`, name, totalBytes: totalGb * GB, availableBytes: freeGb * GB });
const tr = (key: "open" | "later" | "never") => String(i18n.t(`settings:diskCleanup.lowDisk.${key}`));
const card = () => screen.queryByTestId("low-disk-notification");
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const mount = () => render(<TooltipProvider><LowDiskNotification /></TooltipProvider>);

describe("LowDiskNotification", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    localStorage.clear();
    vi.mocked(checkInterruptGateLive).mockReturnValue(null);
    vi.mocked(diskCleanupService.projectVolumes).mockResolvedValue([disk("Mac", 6, 926)]);
  });
  afterEach(() => vi.useRealTimers());

  it("打开：进入磁盘清理页，几天内不再弹", async () => {
    mount();
    await wait(31_000);
    expect(card()).toHaveTextContent("6.00 GB");
    fireEvent.click(screen.getByText(tr("open")));
    expect(navigateToSettings).toHaveBeenCalledWith({ paneId: "disk-cleanup" });
    await wait(60 * 60_000);
    expect(card()).toBeNull();
  });

  it("过几天再说：不打开设置，到期后再提醒", async () => {
    mount();
    await wait(31_000);
    fireEvent.click(screen.getByText(tr("later")));
    expect(card()).toBeNull();
    expect(navigateToSettings).not.toHaveBeenCalled();
    await wait(LOW_DISK_SNOOZE_MS - 60_000);
    expect(card()).toBeNull();
    await wait(2 * 60_000);
    expect(card()).not.toBeNull();
  });

  it("不再提醒：不再查磁盘，直到用户重新打开", async () => {
    mount();
    await wait(31_000);
    fireEvent.click(screen.getByText(tr("never")));
    expect(isLowDiskReminderEnabled()).toBe(false);
    vi.mocked(diskCleanupService.projectVolumes).mockClear();
    await wait(LOW_DISK_SNOOZE_MS * 2);
    expect(diskCleanupService.projectVolumes).not.toHaveBeenCalled();
    setLowDiskReminderEnabled(true);
    await wait(31_000);
    expect(card()).not.toBeNull();
  });

  it("时机不合适时等一等，空间恢复后自己消失", async () => {
    vi.mocked(checkInterruptGateLive).mockReturnValue("dialogOpen");
    mount();
    await wait(5 * 60_000);
    expect(card()).toBeNull();
    vi.mocked(checkInterruptGateLive).mockReturnValue(null);
    await wait(31_000);
    expect(card()).not.toBeNull();
    vi.mocked(diskCleanupService.projectVolumes).mockResolvedValue([disk("Mac", 200, 926)]);
    await wait(11 * 60_000);
    expect(card()).toBeNull();
  });

  it("不足 20 GB 才提醒，小盘按 10% 算，多块时选最紧张的", () => {
    expect(findLowDisk([disk("a", 21, 926), disk("b", 1100, 1900)])).toBeNull();
    expect(findLowDisk([disk("small", 12, 100)])).toBeNull();
    expect(findLowDisk([disk("small", 9, 100)])?.name).toBe("small");
    expect(findLowDisk([disk("a", 15, 926), disk("b", 3, 926)])?.name).toBe("b");
    expect(findLowDisk([disk("empty", 0, 0)])).toBeNull();
  });
});
